// SPDX-License-Identifier: MIT OR Apache-2.0

//! SFTP로 서버의 파일을 보고 옮깁니다. SFTP가 없는 서버에서는 [`Scp`]를 씁니다. 이름이 UTF-8이 아닌
//! 파일도 다룰 수 있도록 경로는 바이트로 갖고, 화면에 보일 이름만 글자로 바꿉니다.

use std::collections::{HashMap, HashSet};
use std::io::{ErrorKind, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

use russh::ChannelMsg;
use russh_sftp::client::{Config, SftpSession};
use russh_sftp::protocol::{FileAttributes, OpenFlags};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncSeek, AsyncSeekExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio_util::sync::CancellationToken;

use crate::scp::Scp;
use crate::ssh::Client;

/// 서버의 경로입니다.
pub type RemotePath = russh_sftp::protocol::SftpString;

const CHUNK: usize = 256 * 1024;
/// 받는 중인 파일의 이름 끝에 붙입니다. 모두 받은 뒤 원래 이름으로 바꿉니다.
const PARTIAL: &str = "topos-part";
/// 이어서 전송하기 전에 양쪽이 같은지 비교하는 끝부분의 크기입니다.
const TAIL: u64 = 64 * 1024;
/// 끊긴 순간 서버가 순서대로 저장하지 않았을 수 있는 크기입니다. 보내기는 이만큼 앞에서 이어 갑니다.
/// 응답을 기다리지 않고 보내는 양(32 KB씩 16개)보다 커야 합니다.
const REWIND: u64 = 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub name: String,
    pub path: RemotePath,
    /// 폴더를 가리키는 심볼릭 링크도 포함합니다.
    pub dir: bool,
    pub link: bool,
    pub size: u64,
    /// Unix 초입니다.
    pub modified: Option<u64>,
    pub mode: Option<u32>,
}

/// 파일이나 폴더 하나의 값입니다.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Meta {
    pub dir: bool,
    pub size: u64,
    pub modified: Option<u64>,
    pub mode: Option<u32>,
}

/// 원본이 그대로인지 확인하는 값입니다. 수정 시각을 모르면 확인할 수 없습니다.
#[derive(Clone, Copy, PartialEq)]
struct Stamp {
    size: u64,
    modified: Option<u128>,
}

/// 멈춘 전송을 이어 갈 때 필요한 기록입니다.
#[derive(Clone, Default)]
struct Ledger {
    /// 끝까지 옮긴 항목 수와 그때까지의 크기, 건너뛴 이름입니다.
    items: usize,
    bytes: u64,
    skipped: Vec<String>,
    /// 옮기던 항목 안에서 마친 파일입니다.
    finished: HashMap<Vec<u8>, Stamp>,
    /// 서버에 쓰기 시작한 파일입니다.
    writing: Option<(Vec<u8>, Stamp)>,
    /// 받는 중인 임시 파일입니다.
    partial: Option<PathBuf>,
}

/// 전송 상황입니다. 화면이 수시로 읽습니다.
#[derive(Default)]
pub struct Progress {
    pub total: AtomicU64,
    /// 이어서 전송할 때는 전에 옮긴 크기도 포함합니다.
    pub done: AtomicU64,
    /// 이번에 실제로 주고받은 크기입니다.
    pub moved: AtomicU64,
    /// 옮길 파일을 모두 세었으면 참입니다.
    pub counted: AtomicBool,
    current: Mutex<String>,
    /// 옮기지 않은 항목입니다.
    skipped: Mutex<Vec<String>>,
    ledger: Mutex<Ledger>,
    cancel: CancellationToken,
}

pub const CANCELLED: &str = "취소했습니다.";
pub(crate) const MISSING: &str = "파일이나 폴더가 없습니다.";
const UNSUPPORTED: &str = "서버가 SFTP를 지원하지 않습니다.";

impl Progress {
    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    pub fn current(&self) -> String {
        self.current.lock().unwrap().clone()
    }

    pub fn skipped(&self) -> Vec<String> {
        self.skipped.lock().unwrap().clone()
    }

    fn skip(&self, name: String) {
        self.skipped.lock().unwrap().push(name);
    }

    /// 멈춘 전송을 이어 갈 때 쓸 새 상황을 만듭니다.
    pub fn again(&self) -> Self {
        let ledger = self.ledger.lock().unwrap().clone();
        Self {
            total: ledger.bytes.into(),
            done: ledger.bytes.into(),
            skipped: Mutex::new(ledger.skipped.clone()),
            ledger: Mutex::new(ledger),
            ..Default::default()
        }
    }

    /// 끝까지 옮긴 항목 수입니다. 이어서 전송할 때 건너뜁니다.
    pub fn items_done(&self) -> usize {
        self.ledger.lock().unwrap().items
    }

    /// 항목 하나를 끝까지 옮겼을 때 부릅니다.
    pub fn item_done(&self) {
        let mut ledger = self.ledger.lock().unwrap();
        let (items, bytes) = (ledger.items + 1, self.done.load(Relaxed));
        *ledger = Ledger { items, bytes, skipped: self.skipped(), ..Default::default() };
    }

    /// 이어받지 않기로 했을 때 받다가 만 임시 파일을 지웁니다.
    pub fn discard(&self) {
        if let Some(path) = self.ledger.lock().unwrap().partial.take() {
            let _ = std::fs::remove_file(path);
        }
    }

    fn is_finished(&self, key: &[u8], stamp: Stamp) -> bool {
        stamp.modified.is_some() && self.ledger.lock().unwrap().finished.get(key) == Some(&stamp)
    }

    fn finish(&self, key: Vec<u8>, stamp: Stamp) {
        let mut ledger = self.ledger.lock().unwrap();
        (ledger.writing, ledger.partial) = (None, None);
        ledger.finished.insert(key, stamp);
    }

    /// 취소하면 `work`를 버리고 오류를 반환합니다.
    pub async fn run<T>(&self, work: impl Future<Output = Result<T, String>>) -> Result<T, String> {
        tokio::select! {
            biased;
            _ = self.cancel.cancelled() => Err(CANCELLED.into()),
            result = work => result,
        }
    }

    /// 실제로 주고받은 크기를 더합니다.
    pub(crate) fn advance(&self, bytes: u64) {
        self.done.fetch_add(bytes, Relaxed);
        self.moved.fetch_add(bytes, Relaxed);
    }

    pub(crate) async fn copy(&self, from: &mut (impl AsyncRead + Unpin), to: &mut (impl AsyncWrite + Unpin)) -> Result<(), String> {
        let mut buffer = vec![0; CHUNK];
        loop {
            let n = from.read(&mut buffer).await.map_err(io_error)?;
            if n == 0 {
                return to.flush().await.map_err(io_error);
            }
            to.write_all(&buffer[..n]).await.map_err(io_error)?;
            self.advance(n as u64);
        }
    }
}

/// 양쪽의 앞 `at`바이트가 같은지 끝부분으로 확인하고 둘 다 이어 갈 자리로 옮깁니다. 다르면 처음부터이므로
/// 0을 반환합니다.
async fn align<A, B>(a: &mut A, b: &mut B, at: u64) -> Result<u64, String>
where
    A: AsyncRead + AsyncSeek + Unpin,
    B: AsyncRead + AsyncSeek + Unpin,
{
    async fn tail(file: &mut (impl AsyncRead + AsyncSeek + Unpin), at: u64) -> Result<Option<Vec<u8>>, String> {
        let mut tail = vec![0; at.min(TAIL) as usize];
        file.seek(SeekFrom::Start(at - tail.len() as u64)).await.map_err(io_error)?;
        match file.read_exact(&mut tail).await {
            Ok(_) => Ok(Some(tail)),
            Err(e) if e.kind() == ErrorKind::UnexpectedEof => Ok(None),
            Err(e) => Err(io_error(e)),
        }
    }
    let (x, y) = (tail(a, at).await?, tail(b, at).await?);
    let at = if x.is_some() && x == y { at } else { 0 };
    a.seek(SeekFrom::Start(at)).await.map_err(io_error)?;
    b.seek(SeekFrom::Start(at)).await.map_err(io_error)?;
    Ok(at)
}

/// FNV-1a입니다. 앱을 다시 켜도 같은 값이어야 합니다.
pub(crate) fn hash(bytes: impl Iterator<Item = u8>) -> u64 {
    bytes.fold(0xcbf2_9ce4_8422_2325, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3))
}

/// 원본과 받는 쪽을 함께 가리키는 이름입니다.
fn key(from: &[u8], to: &[u8]) -> Vec<u8> {
    [from, b"\0", to].concat()
}

/// 받는 중인 파일을 엽니다. Windows에서는 두 전송이 같은 파일에 쓰지 못합니다.
async fn open_partial(path: &Path, create: bool) -> std::io::Result<tokio::fs::File> {
    #[cfg(windows)]
    const SHARING_VIOLATION: i32 = 32;
    let mut options = tokio::fs::OpenOptions::new();
    options.read(true).write(true).create(create).truncate(false);
    #[cfg(windows)]
    options.share_mode(0);
    let mut tries = 0;
    loop {
        match options.open(path).await {
            // 방금 취소한 전송이 마지막 쓰기를 마칠 때까지는 파일이 잠겨 있습니다.
            #[cfg(windows)]
            Err(e) if e.raw_os_error() == Some(SHARING_VIOLATION) && tries < 10 => {
                tries += 1;
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
            result => return result,
        }
    }
}

fn text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// 파일을 읽고 쓸 때의 오류입니다. 서버 파일이면 안에 든 SFTP 오류로 설명합니다.
pub(crate) fn io_error(e: std::io::Error) -> String {
    use russh_sftp::client::error::Error;
    match e.get_ref().and_then(|inner| inner.downcast_ref::<Error>()) {
        Some(inner) => sftp_error(inner.clone()),
        None => e.to_string(),
    }
}

pub(crate) fn sftp_error(e: russh_sftp::client::error::Error) -> String {
    use russh_sftp::client::error::Error;
    use russh_sftp::protocol::StatusCode;
    match e {
        Error::Status(status) => match status.status_code {
            StatusCode::NoSuchFile => MISSING.into(),
            StatusCode::PermissionDenied => "권한이 없습니다.".into(),
            _ if status.error_message.is_empty() => status.status_code.to_string(),
            _ => status.error_message,
        },
        Error::Timeout => "서버가 응답하지 않습니다.".into(),
        // russh-sftp는 연결이 끊긴 것을 따로 구분하지 않습니다.
        Error::UnexpectedBehavior(e) if ["session closed", "sender dropped", "SendError", "RecvError"].iter().any(|p| e.starts_with(p)) => {
            "서버와 연결이 끊겼습니다.".into()
        }
        e => e.to_string(),
    }
}

pub fn join(parent: &RemotePath, name: impl AsRef<[u8]>) -> RemotePath {
    let mut path = parent.as_bytes().to_vec();
    if !path.ends_with(b"/") {
        path.push(b'/');
    }
    path.extend_from_slice(name.as_ref());
    path.into()
}

/// 위 폴더입니다. 가장 위면 `None`입니다.
pub fn parent(path: &RemotePath) -> Option<RemotePath> {
    let bytes = path.as_bytes();
    let bytes = bytes.strip_suffix(b"/").unwrap_or(bytes);
    let slash = bytes.iter().rposition(|b| *b == b'/')?;
    Some(bytes[..slash.max(1)].to_vec().into())
}

/// 서버가 준 이름을 Windows에서 쓸 수 있는 이름으로 바꿉니다. 폴더를 벗어나는 이름도 막습니다.
pub fn local_name(name: &str) -> String {
    let safe = |c: char| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c };
    let name: String = name.chars().map(safe).collect();
    let name = name.trim_end_matches([' ', '.']);
    if name.is_empty() {
        return "_".into();
    }
    let stem = name.split('.').next().unwrap_or(name).trim_end().to_ascii_uppercase();
    let numbered = |prefix| stem.strip_prefix(prefix).is_some_and(|n| n.chars().count() == 1 && n != "0");
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL") || numbered("COM") || numbered("LPT") {
        return format!("_{name}");
    }
    name.into()
}

/// 대소문자만 다른 파일이 서로 덮어쓰지 않게, 이미 쓴 이름이면 번호를 붙입니다.
fn unused(path: PathBuf, used: &mut HashSet<String>) -> PathBuf {
    let mut candidate = path.clone();
    let mut n = 2;
    while !used.insert(candidate.to_string_lossy().to_lowercase()) {
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        let ext = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
        candidate = path.with_file_name(format!("{stem} ({n}){ext}"));
        n += 1;
    }
    candidate
}

/// `rwxr-xr-x`처럼 적은 권한입니다.
pub fn mode_text(mode: u32) -> String {
    let mut text: Vec<char> = "rwxrwxrwx".chars().collect();
    for (i, c) in text.iter_mut().enumerate() {
        if mode & (0o400 >> i) == 0 {
            *c = '-';
        }
    }
    for (bit, at, letter) in [(0o4000, 2, 's'), (0o2000, 5, 's'), (0o1000, 8, 't')] {
        if mode & bit != 0 {
            text[at] = if text[at] == 'x' { letter } else { letter.to_ascii_uppercase() };
        }
    }
    text.into_iter().collect()
}

#[derive(Clone)]
pub(crate) enum Via {
    Sftp(Arc<SftpSession>),
    Scp(Scp),
}

/// 서버의 파일입니다. 복제해도 같은 연결을 씁니다.
#[derive(Clone)]
pub struct Sftp {
    pub(crate) via: Via,
    /// 접속한 계정과 서버입니다. 다른 서버에서 받던 파일을 이어받지 않게 합니다.
    origin: Arc<str>,
}

impl Sftp {
    /// SFTP를 쓰고, 서버에 없으면 SCP를 씁니다.
    pub async fn open(client: &Client) -> Result<Self, String> {
        match Self::open_sftp(client).await {
            Err(e) if !client.is_closed() => {
                log::info!("[SFTP] 쓸 수 없어 SCP로 바꿉니다: {e}");
                Ok(Self { via: Via::Scp(Scp::open(client).await?), origin: client.origin() })
            }
            result => result,
        }
    }

    async fn open_sftp(client: &Client) -> Result<Self, String> {
        const LIMIT: std::time::Duration = std::time::Duration::from_secs(30);
        let mut channel = client.channel().await?;
        channel.request_subsystem(true, "sftp").await.map_err(text)?;
        let answer = async {
            loop {
                match channel.wait().await {
                    Some(ChannelMsg::Success) => return Ok(()),
                    Some(ChannelMsg::Failure) | None => return Err(UNSUPPORTED),
                    Some(_) => {}
                }
            }
        };
        tokio::time::timeout(LIMIT, answer).await.map_err(|_| "서버가 응답하지 않습니다.")??;
        Self::over(channel.into_stream(), client.origin()).await
    }

    /// SFTP가 없어 SCP로 연결했습니다. 멈춘 파일을 이어서 전송할 수 없습니다.
    pub fn is_scp(&self) -> bool {
        matches!(self.via, Via::Scp(_))
    }

    pub(crate) async fn over(
        stream: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
        origin: Arc<str>,
    ) -> Result<Self, String> {
        let config = Config { request_timeout_secs: 30, ..Default::default() };
        let session = SftpSession::new_with_config(stream, config).await;
        let session = session.map_err(|_| UNSUPPORTED)?;
        Ok(Self { via: Via::Sftp(Arc::new(session)), origin })
    }

    /// 서버가 곧바로 응답하는지 확인합니다.
    pub async fn is_alive(&self) -> bool {
        const LIMIT: std::time::Duration = std::time::Duration::from_secs(5);
        tokio::time::timeout(LIMIT, self.canonicalize(".".to_owned())).await.is_ok_and(|r| r.is_ok())
    }

    /// `.`과 `..`이 없는 전체 경로로 바꿉니다. `"."`은 로그인한 사용자의 폴더입니다.
    pub async fn canonicalize(&self, path: impl Into<RemotePath>) -> Result<RemotePath, String> {
        match &self.via {
            Via::Sftp(session) => session.canonicalize(path).await.map_err(sftp_error),
            Via::Scp(scp) => scp.canonicalize(&path.into()).await,
        }
    }

    /// 링크는 가리키는 것의 값을 씁니다.
    pub(crate) async fn stat(&self, path: &RemotePath) -> Result<Meta, String> {
        match &self.via {
            Via::Sftp(session) => session.metadata(path.clone()).await.map(|m| meta(&m)).map_err(sftp_error),
            Via::Scp(scp) => scp.stat(path).await,
        }
    }

    /// 폴더를 앞에 두고 이름 순으로 반환합니다.
    pub async fn list(&self, dir: &RemotePath) -> Result<Vec<Entry>, String> {
        let mut entries = match &self.via {
            Via::Sftp(session) => list(session, dir).await?,
            Via::Scp(scp) => scp.list(dir).await?,
        };
        entries.sort_by_cached_key(|e| (!e.dir, e.name.to_lowercase()));
        Ok(entries)
    }

    pub async fn create_dir(&self, path: &RemotePath) -> Result<(), String> {
        match &self.via {
            Via::Sftp(session) => session.create_dir(path.clone()).await.map_err(sftp_error),
            Via::Scp(scp) => scp.create_dir(path).await,
        }
    }

    /// 같은 이름이 이미 있으면 덮어쓰지 않고 오류를 반환합니다.
    pub async fn rename(&self, from: &RemotePath, to: &RemotePath) -> Result<(), String> {
        let session = match &self.via {
            Via::Sftp(session) => session,
            Via::Scp(scp) => return scp.rename(from, to).await,
        };
        if session.symlink_metadata(to.clone()).await.is_ok() {
            return Err("같은 이름이 이미 있습니다.".into());
        }
        session.rename(from.clone(), to.clone()).await.map_err(sftp_error)
    }

    /// 폴더는 안에 든 것까지 지웁니다. 링크는 링크만 지우고 가리키는 것은 그대로 둡니다.
    pub async fn remove(&self, entry: &Entry) -> Result<(), String> {
        let session = match &self.via {
            Via::Sftp(session) => session,
            Via::Scp(scp) => return scp.remove(&entry.path).await,
        };
        let failed = |path: &RemotePath, e| format!("{}: {}", path.to_string_lossy(), sftp_error(e));
        if !entry.dir || entry.link {
            return session.remove_file(entry.path.clone()).await.map_err(|e| failed(&entry.path, e));
        }
        let (mut dirs, mut at) = (vec![entry.path.clone()], 0);
        while at < dirs.len() {
            let dir = dirs[at].clone();
            for e in session.read_dir(dir.clone()).await.map_err(|e| failed(&dir, e))? {
                let path = join(&dir, e.file_name());
                // 여기서 얻는 속성은 링크를 따라가지 않으므로 링크는 폴더로 보이지 않습니다.
                if e.metadata().is_dir() {
                    dirs.push(path);
                } else {
                    session.remove_file(path.clone()).await.map_err(|e| failed(&path, e))?;
                }
            }
            at += 1;
        }
        for dir in dirs.into_iter().rev() {
            session.remove_dir(dir.clone()).await.map_err(|e| failed(&dir, e))?;
        }
        Ok(())
    }

    /// 읽기·쓰기·실행 권한을 바꿉니다. 링크는 가리키는 것의 권한을 바꿉니다. `inside`이면 폴더 안까지 바꾸되
    /// 링크는 건너뛰고, 실행할 수 없던 파일에는 실행 권한을 주지 않습니다.
    pub async fn set_mode(&self, entry: &Entry, mode: u32, inside: bool) -> Result<(), String> {
        let mode = mode & 0o777;
        let session = match &self.via {
            Via::Sftp(session) => session,
            Via::Scp(scp) => return scp.set_mode(entry, mode, inside).await,
        };
        // 폴더를 열 수 없게 되는 권한이면 안쪽을 모두 바꾼 뒤에 적용합니다.
        let opens = mode & 0o500 == 0o500;
        let mut later = Vec::new();
        let mut pending = vec![(entry.path.clone(), entry.dir, entry.mode.unwrap_or(0))];
        while let Some((path, dir, old)) = pending.pop() {
            let failed = |e| format!("{}: {}", path.to_string_lossy(), sftp_error(e));
            let runs = dir || path == entry.path || old & 0o111 != 0;
            // setuid, setgid, sticky는 그대로 둡니다.
            let new = (old & 0o7000) | if runs { mode } else { mode & !0o111 };
            let attrs = FileAttributes { permissions: Some(new), ..FileAttributes::empty() };
            if !dir || opens || !inside {
                session.set_metadata(path.clone(), attrs).await.map_err(failed)?;
            } else {
                later.push((path.clone(), attrs));
            }
            if dir && inside {
                for e in session.read_dir(path.clone()).await.map_err(failed)? {
                    let meta = e.metadata();
                    if !meta.is_symlink() {
                        pending.push((join(&path, e.file_name()), meta.is_dir(), meta.permissions.unwrap_or(0)));
                    }
                }
            }
        }
        for (path, attrs) in later.into_iter().rev() {
            let result = session.set_metadata(path.clone(), attrs).await;
            result.map_err(|e| format!("{}: {}", path.to_string_lossy(), sftp_error(e)))?;
        }
        Ok(())
    }

    /// 파일이나 폴더를 `dir` 안으로 보냅니다. 폴더가 이미 있으면 합치고, 파일은 덮어씁니다. `progress`가
    /// [`Progress::again`]으로 만든 것이면 멈춘 곳부터 이어서 보냅니다.
    pub async fn upload(&self, local: &Path, dir: &RemotePath, progress: &Progress) -> Result<(), String> {
        progress.run(self.upload_all(local, dir, progress)).await
    }

    async fn upload_all(&self, local: &Path, dir: &RemotePath, progress: &Progress) -> Result<(), String> {
        let name = |path: &Path| path.file_name().map(|n| n.to_string_lossy().into_owned()).ok_or("이름이 없는 경로입니다.");
        let (mut dirs, mut files) = (Vec::new(), Vec::new());
        let mut pending = vec![(local.to_owned(), join(dir, name(local)?))];
        while let Some((from, to)) = pending.pop() {
            let failed = |e| format!("{}: {e}", from.display());
            let meta = tokio::fs::metadata(&from).await.map_err(failed)?;
            if !meta.is_dir() {
                progress.total.fetch_add(meta.len(), Relaxed);
                let since = |t: std::time::SystemTime| t.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_nanos());
                let modified = meta.modified().ok().and_then(since);
                files.push((from, to, Stamp { size: meta.len(), modified }));
                continue;
            }
            let mut entries = tokio::fs::read_dir(&from).await.map_err(failed)?;
            while let Some(e) = entries.next_entry().await.map_err(failed)? {
                let path = e.path();
                // 폴더를 가리키는 링크를 따라가면 끝나지 않을 수 있습니다.
                if e.file_type().await.map_err(failed)?.is_symlink() && !path.is_file() {
                    progress.skip(path.display().to_string());
                } else {
                    let to = join(&to, name(&path)?);
                    pending.push((path, to));
                }
            }
            dirs.push(to);
        }
        progress.counted.store(true, Relaxed);
        for dir in dirs {
            if let Err(e) = self.create_dir(&dir).await
                && !self.stat(&dir).await.is_ok_and(|m| m.dir)
            {
                return Err(format!("{}: {e}", dir.to_string_lossy()));
            }
        }
        for (from, to, stamp) in files {
            let size = stamp.size;
            *progress.current.lock().unwrap() = from.display().to_string();
            let failed = |e: String| format!("{}: {e}", to.to_string_lossy());
            let stored = || async { self.stat(&to).await.map(|m| m.size) };
            let key = key(from.to_string_lossy().as_bytes(), to.as_bytes());
            if progress.is_finished(&key, stamp) && stored().await.is_ok_and(|n| n == size) {
                progress.done.fetch_add(size, Relaxed);
                continue;
            }
            let mut source = tokio::fs::File::open(&from).await.map_err(|e| format!("{}: {e}", from.display()))?;
            let session = match &self.via {
                Via::Sftp(session) => session,
                Via::Scp(scp) => {
                    scp.send(&mut source, size, &to, progress).await.map_err(failed)?;
                    progress.finish(key, stamp);
                    continue;
                }
            };
            let started = progress.ledger.lock().unwrap().writing.as_ref() == Some(&(key.clone(), stamp));
            let resumed = match started && stamp.modified.is_some() {
                true => reopen(session, &to, &mut source, size).await.map_err(failed)?,
                false => None,
            };
            let mut target = match resumed {
                Some((target, at)) => {
                    progress.done.fetch_add(at, Relaxed);
                    target
                }
                None => {
                    source.seek(SeekFrom::Start(0)).await.map_err(|e| format!("{}: {e}", from.display()))?;
                    session.create(to.clone()).await.map_err(|e| failed(sftp_error(e)))?
                }
            };
            progress.ledger.lock().unwrap().writing = Some((key.clone(), stamp));
            progress.copy(&mut source, &mut target).await.map_err(failed)?;
            target.close().await.map_err(|e| failed(io_error(e)))?;
            let sent = stored().await.map_err(failed)?;
            if sent < size {
                return Err(failed(format!("{size}바이트 중 {sent}바이트만 저장됐습니다.")));
            }
            progress.finish(key, stamp);
        }
        Ok(())
    }

    /// 파일이나 폴더를 `dir` 안으로 받습니다. 폴더가 이미 있으면 합치고, 파일은 덮어씁니다. 중간에 멈추면 받던
    /// 임시 파일을 남기고, 같은 파일을 다시 받을 때 원본이 그대로이면 이어서 받습니다.
    pub async fn download(&self, entry: &Entry, dir: &Path, progress: &Progress) -> Result<(), String> {
        let result = progress.run(self.download_all(entry, dir, progress)).await;
        let partial = progress.ledger.lock().unwrap().partial.clone();
        if let Some(path) = partial.filter(|_| result.is_err()) {
            // 마지막 쓰기가 끝나 파일이 풀려야 이어받거나 지울 수 있습니다.
            let _ = open_partial(&path, false).await;
        }
        result
    }

    /// 받는 중에 쓰는 이름입니다. 원본이 바뀌면 이름도 달라지므로 다른 내용을 이어 붙이지 않습니다.
    fn partial(&self, from: &Entry, to: &Path) -> PathBuf {
        let (size, modified) = (from.size.to_le_bytes(), from.modified.unwrap_or(0).to_le_bytes());
        let bytes = self.origin.bytes().chain([0]).chain(from.path.as_bytes().iter().copied()).chain([0]);
        let hash = hash(bytes.chain(size).chain(modified));
        let mut name = to.as_os_str().to_owned();
        name.push(format!(".{hash:016x}.{PARTIAL}"));
        name.into()
    }

    async fn download_all(&self, entry: &Entry, dir: &Path, progress: &Progress) -> Result<(), String> {
        let mut entry = entry.clone();
        if !entry.dir {
            // 목록을 읽은 뒤에 바뀌었을 수 있습니다.
            let now = self.stat(&entry.path).await.map_err(|e| format!("{}: {e}", entry.path.to_string_lossy()))?;
            (entry.size, entry.modified) = (now.size, now.modified);
        }
        let mut used = HashSet::new();
        let (mut dirs, mut files) = (Vec::new(), Vec::new());
        let mut pending = vec![(entry.clone(), dir.join(local_name(&entry.name)))];
        while let Some((from, to)) = pending.pop() {
            let to = unused(to, &mut used);
            if !from.dir {
                progress.total.fetch_add(from.size, Relaxed);
                files.push((from, to));
                continue;
            }
            let entries = self.list(&from.path).await.map_err(|e| format!("{}: {e}", from.path.to_string_lossy()))?;
            for e in entries {
                // 폴더를 가리키는 링크를 따라가면 끝나지 않을 수 있습니다.
                if e.dir && e.link {
                    progress.skip(e.path.to_string_lossy().into_owned());
                } else {
                    let to = to.join(local_name(&e.name));
                    pending.push((e, to));
                }
            }
            dirs.push(to);
        }
        progress.counted.store(true, Relaxed);
        for dir in dirs {
            tokio::fs::create_dir_all(&dir).await.map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        for (from, to) in files {
            let path = from.path.to_string_lossy().into_owned();
            *progress.current.lock().unwrap() = path.clone();
            let failed = |e: String| format!("{path}: {e}");
            let stamp = Stamp { size: from.size, modified: from.modified.map(u128::from) };
            let key = key(from.path.as_bytes(), to.to_string_lossy().as_bytes());
            if progress.is_finished(&key, stamp) && tokio::fs::metadata(&to).await.is_ok_and(|m| m.len() == from.size) {
                progress.done.fetch_add(from.size, Relaxed);
                continue;
            }
            let temp = self.partial(&from, &to);
            let local = |e: std::io::Error| format!("{}: {e}", temp.display());
            let mut target = open_partial(&temp, true).await.map_err(local)?;
            let old = progress.ledger.lock().unwrap().partial.replace(temp.clone());
            if let Some(old) = old.filter(|old| *old != temp) {
                let _ = tokio::fs::remove_file(old).await;
            }
            let session = match &self.via {
                Via::Sftp(session) => session,
                Via::Scp(scp) => {
                    target.set_len(0).await.map_err(local)?;
                    scp.receive(&from.path, &mut target, progress).await.map_err(failed)?;
                    drop(target);
                    tokio::fs::rename(&temp, &to).await.map_err(|e| format!("{}: {e}", to.display()))?;
                    progress.finish(key, stamp);
                    continue;
                }
            };
            let mut source = session.open(from.path.clone()).await.map_err(|e| failed(sftp_error(e)))?;
            let stored = target.metadata().await.map_err(local)?.len();
            let at = if stamp.modified.is_none() || stored > from.size { 0 } else { stored };
            let at = align(&mut target, &mut source, at).await.map_err(failed)?;
            target.set_len(at).await.map_err(local)?;
            progress.done.fetch_add(at, Relaxed);
            progress.copy(&mut source, &mut target).await.map_err(failed)?;
            drop(target);
            let _ = source.close().await;
            tokio::fs::rename(&temp, &to).await.map_err(|e| format!("{}: {e}", to.display()))?;
            progress.finish(key, stamp);
        }
        Ok(())
    }
}

async fn list(session: &SftpSession, dir: &RemotePath) -> Result<Vec<Entry>, String> {
    let found = session.read_dir(dir.clone()).await.map_err(sftp_error)?;
    let mut entries: Vec<Entry> = found.map(|e| {
        let name = e.file_name();
        entry(name.to_string_lossy().into_owned(), join(dir, &name), &e.metadata())
    }).collect();
    // 링크가 가리키는 것이 폴더인지는 따로 물어야 합니다. 끊어진 링크는 파일로 둡니다.
    let links = entries.iter_mut().filter(|e| e.link).map(|e| async {
        if let Ok(target) = session.metadata(e.path.clone()).await {
            e.dir = target.is_dir();
            e.size = target.len();
            e.modified = target.mtime.map(u64::from);
            e.mode = target.permissions;
        }
    });
    futures::future::join_all(links).await;
    Ok(entries)
}

/// 보내다가 만 서버 파일을 열고 이어 쓸 자리로 옮깁니다. 이어 갈 수 없으면 `None`입니다.
async fn reopen(
    session: &SftpSession,
    to: &RemotePath,
    source: &mut tokio::fs::File,
    size: u64,
) -> Result<Option<(russh_sftp::client::fs::File, u64)>, String> {
    let Ok(mut target) = session.open_with_flags(to.clone(), OpenFlags::READ | OpenFlags::WRITE).await else {
        return Ok(None);
    };
    let stored = target.metadata().await.map_err(sftp_error)?.len();
    let at = if stored > size { 0 } else { stored.saturating_sub(REWIND) };
    let at = align(source, &mut target, at).await?;
    Ok((at > 0).then_some((target, at)))
}

fn meta(meta: &FileAttributes) -> Meta {
    Meta { dir: meta.is_dir(), size: meta.len(), modified: meta.mtime.map(u64::from), mode: meta.permissions }
}

fn entry(name: String, path: RemotePath, attrs: &FileAttributes) -> Entry {
    let Meta { dir, size, modified, mode } = meta(attrs);
    Entry { name, path, dir, link: attrs.is_symlink(), size, modified, mode }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_are_written_like_ls() {
        for (mode, expected) in [
            (0o644, "rw-r--r--"),
            (0o100755, "rwxr-xr-x"),
            (0o41777, "rwxrwxrwt"),
            (0o4711, "rws--x--x"),
            (0o2640, "rw-r-S---"),
        ] {
            assert_eq!(mode_text(mode), expected, "{mode:o}");
        }
    }

    #[test]
    fn remote_paths_keep_bytes() {
        let root = RemotePath::from("/".to_owned());
        let dir = join(&root, b"\xb0\xa1");
        assert_eq!(dir.as_bytes(), b"/\xb0\xa1");
        let file = join(&dir, "a");
        assert_eq!(file.as_bytes(), b"/\xb0\xa1/a");
        assert_eq!(parent(&file), Some(dir.clone()));
        assert_eq!(parent(&dir), Some(root.clone()));
        assert_eq!(parent(&root), None);
    }

    #[test]
    fn names_from_the_server_stay_inside_the_folder() {
        for (name, expected) in [
            ("한글 파일.txt", "한글 파일.txt"),
            ("..\\..\\evil.exe", ".._.._evil.exe"),
            ("../x", ".._x"),
            ("..", "_"),
            ("C:x", "C_x"),
            ("a?b*", "a_b_"),
            ("name. ", "name"),
            ("nul", "_nul"),
            ("com1.txt", "_com1.txt"),
            ("common", "common"),
        ] {
            assert_eq!(local_name(name), expected, "{name:?}");
        }
    }

    #[test]
    fn names_differing_only_in_case_do_not_overwrite() {
        let mut used = HashSet::new();
        let names = ["Makefile", "makefile", "a.txt", "A.TXT", "a.TXT"];
        let got = names.map(|n| unused(Path::new("d").join(n), &mut used).file_name().unwrap().to_owned());
        assert_eq!(got, ["Makefile", "makefile (2)", "a.txt", "A (2).TXT", "a (3).TXT"]);
    }
}
