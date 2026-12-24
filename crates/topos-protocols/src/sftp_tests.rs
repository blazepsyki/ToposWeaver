// SPDX-License-Identifier: MIT OR Apache-2.0

//! 전송 도중 연결이 끊긴 뒤 이어서 옮기는지를 이 시험 안에서 띄운 SFTP 서버로 확인합니다.

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh_sftp::protocol::{
    Attrs, Data, File, FileAttributes, Handle, Name, OpenFlags, SftpHandle, SftpString, Status, StatusCode,
};
use russh_sftp::server;
use tokio::io::{AsyncReadExt as _, DuplexStream, copy, duplex, split};

use crate::sftp::{CANCELLED, Entry, Progress, RemotePath, Sftp};

const DIR: u32 = 0o040_000;
const FILE: u32 = 0o100_000;
/// 끊기지 않는 연결입니다.
const WHOLE: u64 = u64::MAX;

#[derive(Clone, Default)]
struct Node {
    mode: u32,
    mtime: u32,
    data: Vec<u8>,
}

/// 서버의 파일입니다. 연결을 끊었다 다시 이어도 남습니다.
#[derive(Default)]
struct Disk {
    nodes: BTreeMap<String, Node>,
    /// 주고받은 파일 내용의 크기입니다.
    read: u64,
    written: u64,
}

#[derive(Clone, Default)]
struct Server {
    disk: Arc<Mutex<Disk>>,
    listed: HashSet<Vec<u8>>,
}

fn ok(id: u32) -> Result<Status, StatusCode> {
    Ok(Status { id, status_code: StatusCode::Ok, error_message: String::new(), language_tag: String::new() })
}

fn attrs(node: &Node) -> FileAttributes {
    FileAttributes {
        size: Some(node.data.len() as u64),
        permissions: Some(node.mode),
        mtime: Some(node.mtime),
        ..FileAttributes::empty()
    }
}

impl Server {
    fn with(files: &[(&str, u32, Vec<u8>)]) -> Self {
        let server = Self::default();
        server.put("/", DIR | 0o755, Vec::new());
        for (path, mode, data) in files {
            server.put(path, *mode, data.clone());
        }
        server
    }

    fn put(&self, path: &str, mode: u32, data: Vec<u8>) {
        self.disk.lock().unwrap().nodes.insert(path.into(), Node { mode, mtime: 1_000, data });
    }

    fn data(&self, path: &str) -> Vec<u8> {
        self.disk.lock().unwrap().nodes[path].data.clone()
    }

    fn mode(&self, path: &str) -> u32 {
        self.disk.lock().unwrap().nodes[path].mode & 0o7777
    }

    /// 지금까지 주고받은 (읽은 크기, 쓴 크기)를 반환하고 0으로 되돌립니다.
    fn traffic(&self) -> (u64, u64) {
        let mut disk = self.disk.lock().unwrap();
        (std::mem::take(&mut disk.read), std::mem::take(&mut disk.written))
    }

    /// 한쪽 방향으로 `limit`바이트가 지나가면 끊기는 연결입니다.
    async fn connect(&self, limit: u64) -> Sftp {
        self.connect_as("시험", limit).await
    }

    async fn connect_as(&self, origin: &str, limit: u64) -> Sftp {
        let (here, near) = duplex(1 << 20);
        let (far, there) = duplex(1 << 20);
        tokio::spawn(relay(near, far, limit));
        server::run(there, Self { disk: self.disk.clone(), listed: HashSet::new() }).await;
        Sftp::over(here, origin.into()).await.unwrap()
    }

    fn node(&self, path: &[u8]) -> Result<Node, StatusCode> {
        let path = std::str::from_utf8(path).unwrap();
        self.disk.lock().unwrap().nodes.get(path).cloned().ok_or(StatusCode::NoSuchFile)
    }
}

async fn relay(a: DuplexStream, b: DuplexStream, limit: u64) {
    let ((a_read, mut a_write), (b_read, mut b_write)) = (split(a), split(b));
    let (mut a_read, mut b_read) = (a_read.take(limit), b_read.take(limit));
    tokio::select! {
        _ = copy(&mut a_read, &mut b_write) => {}
        _ = copy(&mut b_read, &mut a_write) => {}
    }
}

impl server::Handler for Server {
    type Error = StatusCode;

    fn unimplemented(&self) -> StatusCode {
        StatusCode::OpUnsupported
    }

    async fn open(&mut self, id: u32, name: SftpString, flags: OpenFlags, _: FileAttributes) -> Result<Handle, StatusCode> {
        let path = name.to_string_lossy().into_owned();
        if flags.contains(OpenFlags::CREATE) {
            self.disk.lock().unwrap().nodes.entry(path.clone()).or_insert(Node { mode: FILE | 0o644, ..Default::default() });
        }
        if flags.contains(OpenFlags::TRUNCATE) {
            self.disk.lock().unwrap().nodes.get_mut(&path).unwrap().data.clear();
        }
        self.node(name.as_bytes())?;
        Ok(Handle { id, handle: name.into() })
    }

    async fn close(&mut self, id: u32, _: SftpHandle) -> Result<Status, StatusCode> {
        ok(id)
    }

    async fn read(&mut self, id: u32, handle: SftpHandle, offset: u64, len: u32) -> Result<Data, StatusCode> {
        let data = self.node(handle.as_bytes())?.data;
        let start = (offset as usize).min(data.len());
        let part = &data[start..(start + len as usize).min(data.len())];
        if part.is_empty() {
            return Err(StatusCode::Eof);
        }
        self.disk.lock().unwrap().read += part.len() as u64;
        Ok(Data { id, data: part.to_vec() })
    }

    async fn write(&mut self, id: u32, handle: SftpHandle, offset: u64, data: Vec<u8>) -> Result<Status, StatusCode> {
        let mut disk = self.disk.lock().unwrap();
        disk.written += data.len() as u64;
        let path = std::str::from_utf8(handle.as_bytes()).unwrap();
        let (file, end) = (&mut disk.nodes.get_mut(path).unwrap().data, offset as usize + data.len());
        if file.len() < end {
            file.resize(end, 0);
        }
        file[offset as usize..end].copy_from_slice(&data);
        ok(id)
    }

    async fn lstat(&mut self, id: u32, path: SftpString) -> Result<Attrs, StatusCode> {
        Ok(Attrs { id, attrs: attrs(&self.node(path.as_bytes())?) })
    }

    async fn stat(&mut self, id: u32, path: SftpString) -> Result<Attrs, StatusCode> {
        self.lstat(id, path).await
    }

    async fn fstat(&mut self, id: u32, handle: SftpHandle) -> Result<Attrs, StatusCode> {
        Ok(Attrs { id, attrs: attrs(&self.node(handle.as_bytes())?) })
    }

    async fn setstat(&mut self, id: u32, path: SftpString, new: FileAttributes) -> Result<Status, StatusCode> {
        assert!(new.size.is_none() && new.uid.is_none() && new.mtime.is_none(), "권한이 아닌 것도 바꿈: {new:?}");
        self.node(path.as_bytes())?;
        let mut disk = self.disk.lock().unwrap();
        let node = disk.nodes.get_mut(&*path.to_string_lossy()).unwrap();
        node.mode = (node.mode & !0o7777) | (new.permissions.unwrap() & 0o7777);
        ok(id)
    }

    async fn mkdir(&mut self, id: u32, path: SftpString, _: FileAttributes) -> Result<Status, StatusCode> {
        if self.node(path.as_bytes()).is_ok() {
            return Err(StatusCode::Failure);
        }
        self.put(&path.to_string_lossy(), DIR | 0o755, Vec::new());
        ok(id)
    }

    async fn opendir(&mut self, id: u32, path: SftpString) -> Result<Handle, StatusCode> {
        if self.node(path.as_bytes())?.mode & 0o500 != 0o500 {
            return Err(StatusCode::PermissionDenied);
        }
        self.listed.remove(path.as_bytes());
        Ok(Handle { id, handle: path.into() })
    }

    async fn readdir(&mut self, id: u32, handle: SftpHandle) -> Result<Name, StatusCode> {
        if !self.listed.insert(handle.as_bytes().to_vec()) {
            return Err(StatusCode::Eof);
        }
        let dir = std::str::from_utf8(handle.as_bytes()).unwrap().trim_end_matches('/');
        let disk = self.disk.lock().unwrap();
        let inside = disk.nodes.iter().filter_map(|(path, node)| {
            let name = path.strip_prefix(dir)?.strip_prefix('/')?;
            (!name.is_empty() && !name.contains('/')).then(|| File::new(name.to_owned(), attrs(node)))
        });
        Ok(Name { id, files: inside.collect() })
    }

    async fn realpath(&mut self, id: u32, _: SftpString) -> Result<Name, StatusCode> {
        Ok(Name { id, files: vec![File::dummy("/".to_owned())] })
    }
}

/// 시험이 끝나면 지우는 로컬 폴더입니다.
struct Temp(PathBuf);

impl Temp {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!("topos-sftp-{}-{}", std::process::id(), NEXT.fetch_add(1, Relaxed)));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn names(&self) -> Vec<String> {
        let names = std::fs::read_dir(&self.0).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap());
        let mut names: Vec<_> = names.collect();
        names.sort();
        names
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn bytes(size: u32, seed: u32) -> Vec<u8> {
    (0..size).map(|i| ((i ^ (i >> 9)).wrapping_mul(seed)) as u8).collect()
}

fn root() -> RemotePath {
    "/".to_owned().into()
}

async fn find(sftp: &Sftp, name: &str) -> Entry {
    sftp.list(&root()).await.unwrap().into_iter().find(|e| e.name == name).unwrap()
}

/// 끊긴 것을 요청 시간 제한(30초)까지 기다리지 않고 알아야 합니다.
async fn soon<T>(work: impl Future<Output = Result<T, String>>) -> Result<T, String> {
    tokio::time::timeout(Duration::from_secs(10), work).await.expect("끊긴 것을 알아채지 못함")
}

const MB: u32 = 1 << 20;

#[tokio::test(flavor = "multi_thread")]
async fn a_cut_download_continues_where_it_stopped() {
    let big = bytes(8 * MB, 3);
    let files = [("/d", DIR | 0o755, vec![]), ("/d/a", FILE | 0o644, bytes(MB, 5)), ("/d/b", FILE | 0o644, big.clone())];
    let (server, local) = (Server::with(&files), Temp::new());
    // 폴더 안에서는 나중 이름부터 받으므로 큰 파일의 가운데에서 끊깁니다.
    let sftp = server.connect(5 << 20).await;
    let folder = find(&sftp, "d").await;
    let first = Progress::default();
    let e = soon(sftp.download(&folder, &local.0, &first)).await.unwrap_err();
    assert_eq!(e, "/d/b: 서버와 연결이 끊겼습니다.");
    let got = first.done.load(Relaxed);
    assert!((1 << 20..8 << 20).contains(&got), "{got}");
    server.traffic();

    let sftp = server.connect(WHOLE).await;
    let second = first.again();
    sftp.download(&folder, &local.0, &second).await.unwrap();
    assert!(std::fs::read(local.0.join("d/b")).unwrap() == big, "받은 내용이 다름");
    assert_eq!((second.done.load(Relaxed), second.total.load(Relaxed)), (9 << 20, 9 << 20));
    let (moved, again) = (second.moved.load(Relaxed), server.traffic().0);
    assert!(moved < 9 << 20 && again < (9 << 20) - got / 2, "처음부터 다시 받음: {moved} {again}");
    assert_eq!(std::fs::read_dir(local.0.join("d")).unwrap().count(), 2, "임시 파일이 남음");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_partial_file_is_reused_only_for_the_same_source() {
    let big = bytes(6 * MB, 3);
    let (server, local) = (Server::with(&[("/b", FILE | 0o644, big.clone())]), Temp::new());
    let cut = async |origin: &str| {
        let sftp = server.connect_as(origin, 3 << 20).await;
        let progress = Progress::default();
        soon(sftp.download(&find(&sftp, "b").await, &local.0, &progress)).await.unwrap_err();
        assert_eq!(local.names().len(), 1, "{:?}", local.names());
        progress
    };

    // 앱을 다시 켠 것처럼 전송 기록이 없어도 이어받습니다.
    cut("한 서버").await;
    let sftp = server.connect_as("한 서버", WHOLE).await;
    let progress = Progress::default();
    sftp.download(&find(&sftp, "b").await, &local.0, &progress).await.unwrap();
    assert!(progress.moved.load(Relaxed) < 6 << 20);
    assert!(std::fs::read(local.0.join("b")).unwrap() == big);
    std::fs::remove_file(local.0.join("b")).unwrap();

    // 다른 서버의 같은 이름은 이어받지 않습니다.
    let old = cut("한 서버").await;
    let sftp = server.connect_as("다른 서버", WHOLE).await;
    let progress = Progress::default();
    sftp.download(&find(&sftp, "b").await, &local.0, &progress).await.unwrap();
    assert_eq!(progress.moved.load(Relaxed), 6 << 20);
    std::fs::remove_file(local.0.join("b")).unwrap();

    // 원본이 바뀌면 처음부터 받고, 전에 받던 것은 지웁니다.
    let changed = bytes(6 * MB, 7);
    server.disk.lock().unwrap().nodes.insert("/b".into(), Node { mode: FILE | 0o644, mtime: 2_000, data: changed.clone() });
    let sftp = server.connect_as("한 서버", WHOLE).await;
    let progress = old.again();
    sftp.download(&find(&sftp, "b").await, &local.0, &progress).await.unwrap();
    assert_eq!(progress.moved.load(Relaxed), 6 << 20);
    assert!(std::fs::read(local.0.join("b")).unwrap() == changed);
    assert_eq!(local.names(), ["b"]);

    // 이어받지 않기로 하면 임시 파일을 지웁니다.
    std::fs::remove_file(local.0.join("b")).unwrap();
    cut("한 서버").await.discard();
    assert!(local.names().is_empty(), "{:?}", local.names());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_damaged_partial_file_is_not_continued() {
    let big = bytes(6 * MB, 3);
    let (server, local) = (Server::with(&[("/b", FILE | 0o644, big.clone())]), Temp::new());
    let sftp = server.connect(3 << 20).await;
    soon(sftp.download(&find(&sftp, "b").await, &local.0, &Progress::default())).await.unwrap_err();
    let partial = local.0.join(&local.names()[0]);
    let mut data = std::fs::read(&partial).unwrap();
    let end = data.len();
    data[end - 100..].fill(0);
    std::fs::write(&partial, data).unwrap();
    let (sftp, progress) = (server.connect(WHOLE).await, Progress::default());
    sftp.download(&find(&sftp, "b").await, &local.0, &progress).await.unwrap();
    assert_eq!(progress.moved.load(Relaxed), 6 << 20);
    assert!(std::fs::read(local.0.join("b")).unwrap() == big);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cut_upload_continues_where_it_stopped() {
    let (server, local) = (Server::with(&[]), Temp::new());
    let folder = local.0.join("d");
    std::fs::create_dir(&folder).unwrap();
    let files = [("a", bytes(MB, 5)), ("b", bytes(12 * MB, 3)), ("c", bytes(MB, 7))];
    for (name, data) in &files {
        std::fs::write(folder.join(name), data).unwrap();
    }
    let sftp = server.connect(8 << 20).await;
    let first = Progress::default();
    let e = soon(sftp.upload(&folder, &root(), &first)).await.unwrap_err();
    assert_eq!(e, "/d/b: 서버와 연결이 끊겼습니다.");
    // 서버가 남은 요청을 모두 처리하기를 기다립니다.
    tokio::time::sleep(Duration::from_millis(300)).await;
    server.traffic();

    // 끊긴 자리 뒤쪽에 순서대로 저장되지 않은 부분이 있어도 메워야 합니다.
    let stored = server.data("/d/b").len();
    assert!((2 << 20..12 << 20).contains(&stored), "{stored}");
    server.disk.lock().unwrap().nodes.get_mut("/d/b").unwrap().data[stored - 300_000..stored - 200_000].fill(0);

    let sftp = server.connect(WHOLE).await;
    let second = first.again();
    sftp.upload(&folder, &root(), &second).await.unwrap();
    for (name, data) in &files {
        assert!(server.data(&format!("/d/{name}")) == *data, "보낸 내용이 다름: {name}");
    }
    assert_eq!((second.done.load(Relaxed), second.total.load(Relaxed)), (14 << 20, 14 << 20));
    let written = server.traffic().1;
    assert!(written <= (14 << 20) - (stored as u64) + (1 << 20), "처음부터 다시 보냄: {written}");

    // 그 사이에 원본이 바뀌면 처음부터 보냅니다.
    let sftp = server.connect(4 << 20).await;
    std::fs::write(folder.join("b"), bytes(12 * MB, 9)).unwrap();
    let first = Progress::default();
    soon(sftp.upload(&folder.join("b"), &root(), &first)).await.unwrap_err();
    std::fs::write(folder.join("b"), bytes(12 * MB, 11)).unwrap();
    let (sftp, second) = (server.connect(WHOLE).await, first.again());
    sftp.upload(&folder.join("b"), &root(), &second).await.unwrap();
    assert_eq!(second.moved.load(Relaxed), 12 << 20);
    assert!(server.data("/b") == bytes(12 * MB, 11));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_download_can_be_continued_at_once() {
    let big = bytes(16 * MB, 3);
    let (server, local) = (Server::with(&[("/b", FILE | 0o644, big.clone())]), Temp::new());
    let sftp = server.connect(WHOLE).await;
    let entry = find(&sftp, "b").await;
    let first = Arc::new(Progress::default());
    let stop = async {
        while first.moved.load(Relaxed) < 4 << 20 {
            tokio::task::yield_now().await;
        }
        first.cancel();
    };
    let (result, ()) = tokio::join!(sftp.download(&entry, &local.0, &first), stop);
    assert_eq!(result.unwrap_err(), CANCELLED);
    assert_eq!(local.names().len(), 1);
    let second = first.again();
    sftp.download(&entry, &local.0, &second).await.unwrap();
    assert!(second.moved.load(Relaxed) <= 14 << 20, "{}", second.moved.load(Relaxed));
    assert!(std::fs::read(local.0.join("b")).unwrap() == big);
    assert_eq!(local.names(), ["b"]);

    // 취소한 직후에도 임시 파일을 지울 수 있어야 합니다.
    std::fs::remove_file(local.0.join("b")).unwrap();
    for _ in 0..20 {
        let progress = Progress::default();
        let stop = async {
            while progress.moved.load(Relaxed) == 0 {
                tokio::task::yield_now().await;
            }
            progress.cancel();
        };
        let (result, ()) = tokio::join!(sftp.download(&entry, &local.0, &progress), stop);
        assert_eq!(result.unwrap_err(), CANCELLED);
        progress.discard();
        assert!(local.names().is_empty(), "{:?}", local.names());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn finished_items_are_counted_but_not_sent_again() {
    let files = [("/a", FILE | 0o644, bytes(MB, 3)), ("/b", FILE | 0o644, bytes(MB, 5))];
    let (server, local) = (Server::with(&files), Temp::new());
    let sftp = server.connect(WHOLE).await;
    let first = Progress::default();
    sftp.download(&find(&sftp, "a").await, &local.0, &first).await.unwrap();
    first.item_done();
    let second = first.again();
    assert_eq!((second.items_done(), second.done.load(Relaxed), second.total.load(Relaxed)), (1, 1 << 20, 1 << 20));
    sftp.download(&find(&sftp, "b").await, &local.0, &second).await.unwrap();
    assert_eq!((second.moved.load(Relaxed), second.done.load(Relaxed)), (1 << 20, 2 << 20));
}

#[tokio::test(flavor = "multi_thread")]
async fn modes_apply_inside_folders() {
    let file = |path, mode| (path, FILE | mode, vec![]);
    let make = || {
        Server::with(&[
            ("/d", DIR | 0o2750, vec![]),
            ("/d/in", DIR | 0o700, vec![]),
            file("/d/in/text", 0o600),
            file("/d/run", 0o700),
            file("/e", 0o600),
        ])
    };
    let server = make();
    let sftp = server.connect(WHOLE).await;
    sftp.set_mode(&find(&sftp, "e").await, 0o755, false).await.unwrap();
    sftp.set_mode(&find(&sftp, "d").await, 0o755, false).await.unwrap();
    assert_eq!((server.mode("/e"), server.mode("/d"), server.mode("/d/run")), (0o755, 0o2755, 0o700));
    sftp.set_mode(&find(&sftp, "d").await, 0o755, true).await.unwrap();
    let modes = ["/d", "/d/in", "/d/in/text", "/d/run"].map(|p| server.mode(p));
    assert_eq!(modes, [0o2755, 0o755, 0o644, 0o755]);

    // 폴더를 열 수 없게 되는 권한도 안쪽까지 적용됩니다.
    let server = make();
    let sftp = server.connect(WHOLE).await;
    sftp.set_mode(&find(&sftp, "d").await, 0o400, true).await.unwrap();
    let modes = ["/d", "/d/in", "/d/in/text", "/d/run"].map(|p| server.mode(p));
    assert_eq!(modes, [0o2400, 0o400, 0o400, 0o400]);
}
