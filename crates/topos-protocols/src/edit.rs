// SPDX-License-Identifier: MIT OR Apache-2.0

//! 서버의 파일을 이 컴퓨터에서 고칠 때 쓰는 읽기와 저장입니다. 저장하다가 실패해도 서버의 원본이 남게 합니다.

use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use russh_sftp::client::SftpSession;
use russh_sftp::protocol::{FileAttributes, OpenFlags};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use crate::sftp::{MISSING, Progress, RemotePath, Sftp, Via, hash, io_error, join, parent, sftp_error};

/// 고칠 수 있는 파일의 크기입니다. 저장할 때마다 서버의 내용을 다시 읽어 비교하므로 제한합니다.
pub const LIMIT: u64 = 20 << 20;
const TOO_BIG: &str = "20 MB보다 큰 파일은 편집할 수 없습니다. 내려받아 고친 뒤 다시 보내십시오.";

/// 저장한 결과입니다.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Saved {
    Done,
    /// 그사이 서버의 파일이 바뀌어 저장하지 않았습니다.
    Changed,
    /// 그사이 서버의 파일이 없어져 저장하지 않았습니다.
    Missing,
}

impl Sftp {
    /// 파일의 내용을 읽습니다.
    pub async fn read(&self, path: &RemotePath) -> Result<Vec<u8>, String> {
        let meta = self.stat(path).await?;
        if meta.dir {
            return Err("폴더는 편집할 수 없습니다.".into());
        }
        // 장치나 파이프를 읽으면 끝나지 않을 수 있습니다.
        if meta.mode.is_some_and(|mode| !matches!(mode & 0o170_000, 0 | 0o100_000)) {
            return Err("보통 파일이 아니어서 편집할 수 없습니다.".into());
        }
        if meta.size > LIMIT {
            return Err(TOO_BIG.into());
        }
        let mut data = Vec::new();
        match &self.via {
            Via::Sftp(session) => {
                let mut file = session.open(path.clone()).await.map_err(sftp_error)?;
                (&mut file).take(LIMIT + 1).read_to_end(&mut data).await.map_err(io_error)?;
                let _ = file.close().await;
            }
            Via::Scp(scp) => scp.receive(path, &mut data, &Progress::default()).await?,
        }
        if data.len() as u64 > LIMIT { Err(TOO_BIG.into()) } else { Ok(data) }
    }

    /// `new`를 저장합니다. `base`는 서버에 있어야 하는 내용이며, 다르면 저장하지 않습니다. `None`이면 비교하지 않고
    /// 저장합니다.
    pub async fn save(&self, path: &RemotePath, base: Option<&[u8]>, new: &[u8]) -> Result<Saved, String> {
        if let Some(base) = base {
            match self.read(path).await {
                Ok(now) if now == new => return Ok(Saved::Done),
                Ok(now) if now == base => {}
                Ok(_) => return Ok(Saved::Changed),
                Err(e) if e == TOO_BIG => return Ok(Saved::Changed),
                Err(e) if e == MISSING => return Ok(Saved::Missing),
                Err(e) => return Err(e),
            }
        }
        match &self.via {
            Via::Sftp(session) => replace(session, path, new).await?,
            Via::Scp(scp) => scp.replace(path, new).await?,
        }
        Ok(Saved::Done)
    }
}

async fn replace(session: &SftpSession, path: &RemotePath, data: &[u8]) -> Result<(), String> {
    // 링크이면 가리키는 파일을 바꿉니다.
    let target = session.canonicalize(path.clone()).await.unwrap_or_else(|_| path.clone());
    if let Ok(old) = session.metadata(target.clone()).await
        && swap(session, &target, &old, data).await?
    {
        return Ok(());
    }
    // 원본에 바로 씁니다.
    let flags = OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::TRUNCATE;
    let file = session.open_with_flags(target.clone(), flags).await.map_err(sftp_error)?;
    let written = write(session, file, &target, data).await;
    written.map_err(|e| format!("{e} 저장하다가 멈춰 서버의 파일이 온전하지 않을 수 있습니다."))
}

/// 다 쓰고 크기를 확인합니다.
async fn write(
    session: &SftpSession,
    mut file: russh_sftp::client::fs::File,
    path: &RemotePath,
    data: &[u8],
) -> Result<(), String> {
    file.write_all(data).await.map_err(io_error)?;
    file.close().await.map_err(io_error)?;
    let stored = session.metadata(path.clone()).await.map_err(sftp_error)?.len();
    if stored == data.len() as u64 {
        Ok(())
    } else {
        Err(format!("{}바이트 중 {stored}바이트만 저장됐습니다.", data.len()))
    }
}

/// 같은 폴더의 임시 파일에 다 쓴 뒤 원본과 바꿉니다. 소유자나 권한을 똑같이 만들 수 없는 등 이 방법을 쓸 수 없으면
/// 거짓을 반환합니다. 거짓이거나 오류이면 원본은 그대로입니다.
async fn swap(session: &SftpSession, target: &RemotePath, old: &FileAttributes, data: &[u8]) -> Result<bool, String> {
    let Some(dir) = parent(target) else { return Ok(false) };
    let temp = join(&dir, format!(".topos-{:016x}.tmp", hash(instance().chain(target.as_bytes().iter().copied()))));
    // 저장하다가 연결이 끊기면 임시 파일이 남습니다. 다시 저장할 때 지웁니다.
    let _ = session.remove_file(temp.clone()).await;
    let flags = OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUDE;
    let private = FileAttributes { permissions: Some(0o600), ..FileAttributes::empty() };
    let Ok(file) = session.open_with_flags_and_attributes(temp.clone(), flags, private).await else { return Ok(false) };
    let swapped = async {
        write(session, file, &temp, data).await?;
        Ok(alike(session, &temp, old).await && matches!(session.posix_rename(temp.clone(), target.clone()).await, Ok(true)))
    };
    let swapped = swapped.await;
    if swapped != Ok(true) {
        let _ = session.remove_file(temp).await;
    }
    swapped
}

/// 임시 파일의 소유자와 권한을 원본과 같게 만듭니다.
async fn alike(session: &SftpSession, temp: &RemotePath, old: &FileAttributes) -> bool {
    let look = |a: &FileAttributes| (a.uid, a.gid, a.permissions.map(|mode| mode & 0o7777));
    let Ok(now) = session.metadata(temp.clone()).await else { return false };
    if (now.uid, now.gid) != (old.uid, old.gid) {
        let owner = FileAttributes { uid: old.uid, gid: old.gid, ..FileAttributes::empty() };
        if session.set_metadata(temp.clone(), owner).await.is_err() {
            return false;
        }
    }
    if let Some(mode) = old.permissions {
        let mode = FileAttributes { permissions: Some(mode & 0o7777), ..FileAttributes::empty() };
        if session.set_metadata(temp.clone(), mode).await.is_err() {
            return false;
        }
    }
    session.metadata(temp.clone()).await.is_ok_and(|now| look(&now) == look(old))
}

/// 이번 실행을 가리키는 값입니다. 다른 컴퓨터에서 같은 파일을 저장해도 임시 파일이 겹치지 않습니다.
fn instance() -> impl Iterator<Item = u8> {
    static INSTANCE: OnceLock<[u8; 16]> = OnceLock::new();
    let new = || {
        let time = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        (time ^ u128::from(std::process::id()) << 96).to_le_bytes()
    };
    INSTANCE.get_or_init(new).iter().copied()
}
