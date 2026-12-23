// SPDX-License-Identifier: MIT OR Apache-2.0

//! SFTP로 서버의 파일을 보고 옮깁니다. 이름이 UTF-8이 아닌 파일도 다룰 수 있도록 경로는 바이트로
//! 갖고, 화면에 보일 이름만 글자로 바꿉니다.

use std::collections::HashSet;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

use russh_sftp::client::{Config, SftpSession};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio_util::sync::CancellationToken;

use crate::ssh::Client;

/// 서버의 경로입니다.
pub type RemotePath = russh_sftp::protocol::SftpString;

const CHUNK: usize = 256 * 1024;
/// 받는 중인 파일의 이름 끝에 붙입니다. 모두 받은 뒤 원래 이름으로 바꿉니다.
const PARTIAL: &str = ".topos-part";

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

/// 전송 상황입니다. 화면이 수시로 읽습니다.
#[derive(Default)]
pub struct Progress {
    pub total: AtomicU64,
    pub done: AtomicU64,
    /// 옮길 파일을 모두 세었으면 참입니다.
    pub counted: AtomicBool,
    current: Mutex<String>,
    /// 옮기지 않은 항목입니다.
    skipped: Mutex<Vec<String>>,
    cancel: CancellationToken,
}

pub const CANCELLED: &str = "취소했습니다.";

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

    /// 취소하면 `work`를 버리고 오류를 반환합니다.
    async fn run<T>(&self, work: impl Future<Output = Result<T, String>>) -> Result<T, String> {
        tokio::select! {
            biased;
            _ = self.cancel.cancelled() => Err(CANCELLED.into()),
            result = work => result,
        }
    }

    async fn copy(&self, from: &mut (impl AsyncRead + Unpin), to: &mut (impl AsyncWrite + Unpin)) -> Result<(), String> {
        let mut buffer = vec![0; CHUNK];
        loop {
            let n = from.read(&mut buffer).await.map_err(text)?;
            if n == 0 {
                return to.flush().await.map_err(text);
            }
            to.write_all(&buffer[..n]).await.map_err(text)?;
            self.done.fetch_add(n as u64, Relaxed);
        }
    }
}

fn text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn sftp_error(e: russh_sftp::client::error::Error) -> String {
    use russh_sftp::client::error::Error;
    use russh_sftp::protocol::StatusCode;
    match e {
        Error::Status(status) => match status.status_code {
            StatusCode::NoSuchFile => "파일이나 폴더가 없습니다.".into(),
            StatusCode::PermissionDenied => "권한이 없습니다.".into(),
            _ if status.error_message.is_empty() => status.status_code.to_string(),
            _ => status.error_message,
        },
        Error::Timeout => "서버가 응답하지 않습니다.".into(),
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

#[derive(Clone)]
pub struct Sftp(Arc<SftpSession>);

impl Sftp {
    pub async fn open(client: &Client) -> Result<Self, String> {
        let channel = client.channel().await?;
        channel.request_subsystem(true, "sftp").await.map_err(text)?;
        let config = Config { request_timeout_secs: 30, ..Default::default() };
        let session = SftpSession::new_with_config(channel.into_stream(), config).await;
        session.map(|s| Self(Arc::new(s))).map_err(|_| "서버가 SFTP를 지원하지 않습니다.".into())
    }

    /// `.`과 `..`이 없는 전체 경로로 바꿉니다. `"."`은 로그인한 사용자의 폴더입니다.
    pub async fn canonicalize(&self, path: impl Into<RemotePath>) -> Result<RemotePath, String> {
        self.0.canonicalize(path).await.map_err(sftp_error)
    }

    /// 폴더를 앞에 두고 이름 순으로 반환합니다.
    pub async fn list(&self, dir: &RemotePath) -> Result<Vec<Entry>, String> {
        let found = self.0.read_dir(dir.clone()).await.map_err(sftp_error)?;
        let mut entries: Vec<Entry> = found.map(|e| {
            let name = e.file_name();
            entry(name.to_string_lossy().into_owned(), join(dir, &name), &e.metadata())
        }).collect();
        // 링크가 가리키는 것이 폴더인지는 따로 물어야 합니다. 끊어진 링크는 파일로 둡니다.
        let links = entries.iter_mut().filter(|e| e.link).map(|e| async {
            if let Ok(target) = self.0.metadata(e.path.clone()).await {
                e.dir = target.is_dir();
                e.size = target.len();
            }
        });
        futures::future::join_all(links).await;
        entries.sort_by_cached_key(|e| (!e.dir, e.name.to_lowercase()));
        Ok(entries)
    }

    pub async fn create_dir(&self, path: &RemotePath) -> Result<(), String> {
        self.0.create_dir(path.clone()).await.map_err(sftp_error)
    }

    /// 같은 이름이 이미 있으면 덮어쓰지 않고 오류를 반환합니다.
    pub async fn rename(&self, from: &RemotePath, to: &RemotePath) -> Result<(), String> {
        if self.0.symlink_metadata(to.clone()).await.is_ok() {
            return Err("같은 이름이 이미 있습니다.".into());
        }
        self.0.rename(from.clone(), to.clone()).await.map_err(sftp_error)
    }

    /// 폴더는 안에 든 것까지 지웁니다. 링크는 링크만 지우고 가리키는 것은 그대로 둡니다.
    pub async fn remove(&self, entry: &Entry) -> Result<(), String> {
        let failed = |path: &RemotePath, e| format!("{}: {}", path.to_string_lossy(), sftp_error(e));
        if !entry.dir || entry.link {
            return self.0.remove_file(entry.path.clone()).await.map_err(|e| failed(&entry.path, e));
        }
        let (mut dirs, mut at) = (vec![entry.path.clone()], 0);
        while at < dirs.len() {
            let dir = dirs[at].clone();
            for e in self.0.read_dir(dir.clone()).await.map_err(|e| failed(&dir, e))? {
                let path = join(&dir, e.file_name());
                // 여기서 얻는 속성은 링크를 따라가지 않으므로 링크는 폴더로 보이지 않습니다.
                if e.metadata().is_dir() {
                    dirs.push(path);
                } else {
                    self.0.remove_file(path.clone()).await.map_err(|e| failed(&path, e))?;
                }
            }
            at += 1;
        }
        for dir in dirs.into_iter().rev() {
            self.0.remove_dir(dir.clone()).await.map_err(|e| failed(&dir, e))?;
        }
        Ok(())
    }

    /// 파일이나 폴더를 `dir` 안으로 보냅니다. 폴더가 이미 있으면 합치고, 파일은 덮어씁니다.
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
                files.push((from, to, meta.len()));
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
                && !self.0.metadata(dir.clone()).await.is_ok_and(|m| m.is_dir())
            {
                return Err(format!("{}: {e}", dir.to_string_lossy()));
            }
        }
        for (from, to, size) in files {
            *progress.current.lock().unwrap() = from.display().to_string();
            let failed = |e: String| format!("{}: {e}", to.to_string_lossy());
            let mut source = tokio::fs::File::open(&from).await.map_err(|e| format!("{}: {e}", from.display()))?;
            let mut target = self.0.create(to.clone()).await.map_err(|e| failed(sftp_error(e)))?;
            progress.copy(&mut source, &mut target).await.map_err(failed)?;
            target.close().await.map_err(|e| failed(text(e)))?;
            let sent = self.0.metadata(to.clone()).await.map_err(|e| failed(sftp_error(e)))?.len();
            if sent < size {
                return Err(failed(format!("{size}바이트 중 {sent}바이트만 저장됐습니다.")));
            }
        }
        Ok(())
    }

    /// 파일이나 폴더를 `dir` 안으로 받습니다. 폴더가 이미 있으면 합치고, 파일은 덮어씁니다.
    pub async fn download(&self, entry: &Entry, dir: &Path, progress: &Progress) -> Result<(), String> {
        let mut partial = None;
        let result = progress.run(self.download_all(entry, dir, progress, &mut partial)).await;
        if let Some(path) = partial {
            let _ = tokio::fs::remove_file(path).await;
        }
        result
    }

    async fn download_all(
        &self,
        entry: &Entry,
        dir: &Path,
        progress: &Progress,
        partial: &mut Option<PathBuf>,
    ) -> Result<(), String> {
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
            let mut temp = to.clone().into_os_string();
            temp.push(PARTIAL);
            let temp = PathBuf::from(temp);
            let mut source = self.0.open(from.path.clone()).await.map_err(|e| failed(sftp_error(e)))?;
            // 이름이 같은 파일이 있으면 지우지 않고 오류로 끝냅니다.
            let create = tokio::fs::OpenOptions::new().write(true).create_new(true).open(&temp).await;
            let mut target = create.map_err(|e| match e.kind() {
                ErrorKind::AlreadyExists => format!("{}: 받다가 만 파일이 남아 있습니다.", temp.display()),
                _ => format!("{}: {e}", temp.display()),
            })?;
            *partial = Some(temp.clone());
            progress.copy(&mut source, &mut target).await.map_err(failed)?;
            drop(target);
            let _ = source.close().await;
            tokio::fs::rename(&temp, &to).await.map_err(|e| format!("{}: {e}", to.display()))?;
            *partial = None;
        }
        Ok(())
    }
}

fn entry(name: String, path: RemotePath, meta: &russh_sftp::client::fs::Metadata) -> Entry {
    Entry {
        name,
        path,
        dir: meta.is_dir(),
        link: meta.is_symlink(),
        size: meta.len(),
        modified: meta.mtime.map(u64::from),
        mode: meta.permissions,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
