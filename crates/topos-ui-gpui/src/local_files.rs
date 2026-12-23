// SPDX-License-Identifier: MIT OR Apache-2.0

//! 이 컴퓨터의 파일 목록과 바꾸기입니다.

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::pane::{At, Row};

pub fn list(dir: &Path) -> Result<Vec<Row>, String> {
    if dir.as_os_str().is_empty() {
        return Ok(drives());
    }
    if !dir.is_absolute() {
        return Err("전체 경로를 입력하십시오.".into());
    }
    let entries = std::fs::read_dir(dir).map_err(|e| e.to_string())?;
    let rows = entries.flatten().map(|e| {
        let path = e.path();
        let link = e.file_type().is_ok_and(|t| t.is_symlink());
        // 끊어진 링크는 링크 자체의 정보를 씁니다.
        let meta = std::fs::metadata(&path).or_else(|_| e.metadata()).ok();
        Row {
            name: e.file_name().to_string_lossy().into_owned(),
            dir: meta.as_ref().is_some_and(|m| m.is_dir()),
            link,
            size: meta.as_ref().map_or(0, |m| m.len()),
            modified: meta.and_then(|m| Some(m.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs())),
            mode: None,
            at: At::Local(path),
        }
    });
    Ok(rows.collect())
}

#[cfg(windows)]
fn drives() -> Vec<Row> {
    // SAFETY: 인자가 없는 조회 함수입니다.
    let mask = unsafe { windows_sys::Win32::Storage::FileSystem::GetLogicalDrives() };
    (0..26u8)
        .filter(|i| mask & (1 << i) != 0)
        .map(|i| {
            let name = format!("{}:\\", char::from(b'A' + i));
            Row { at: At::Local(PathBuf::from(&name)), name, dir: true, link: false, size: 0, modified: None, mode: None }
        })
        .collect()
}

#[cfg(not(windows))]
fn drives() -> Vec<Row> {
    vec![Row { name: "/".into(), dir: true, link: false, size: 0, modified: None, mode: None, at: At::Local("/".into()) }]
}

/// 같은 이름이 있으면 덮어쓰지 않습니다. 대소문자만 바꾸는 것은 허용합니다.
pub fn rename(from: &Path, to: &Path) -> Result<(), String> {
    let lower = |p: &Path| p.to_string_lossy().to_lowercase();
    if to.symlink_metadata().is_ok() && lower(from) != lower(to) {
        return Err("같은 이름이 이미 있습니다.".into());
    }
    std::fs::rename(from, to).map_err(|e| e.to_string())
}

/// 휴지통으로 보냅니다. 휴지통이 없는 드라이브이면 Windows가 영구 삭제할지 묻습니다.
#[cfg(windows)]
pub fn recycle(paths: Vec<PathBuf>) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt as _;
    use windows_sys::Win32::UI::Shell::{
        FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOF_WANTNUKEWARNING, SHFILEOPSTRUCTW,
        SHFileOperationW,
    };
    if paths.is_empty() || paths.iter().any(|p| !p.is_absolute() || p.parent().is_none()) {
        return Err("지울 수 없는 항목입니다.".into());
    }
    // 경로마다 NUL로 끝내고 마지막에 NUL을 하나 더 둡니다.
    let mut names: Vec<u16> = paths.iter().flat_map(|p| p.as_os_str().encode_wide().chain([0])).collect();
    names.push(0);
    let flags = FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT | FOF_WANTNUKEWARNING;
    // SAFETY: 모든 값이 0인 구조체는 유효하며, `names`는 호출이 끝날 때까지 살아 있습니다.
    let (code, aborted) = unsafe {
        let mut op: SHFILEOPSTRUCTW = std::mem::zeroed();
        op.wFunc = FO_DELETE;
        op.pFrom = names.as_ptr();
        op.fFlags = flags as u16;
        (SHFileOperationW(&mut op), op.fAnyOperationsAborted != 0)
    };
    match (code, aborted) {
        (0, false) => Ok(()),
        (0, true) => Err("취소했습니다.".into()),
        (code, _) => Err(format!("휴지통으로 보내지 못했습니다. (오류 {code:#x})")),
    }
}

#[cfg(not(windows))]
pub fn recycle(_: Vec<PathBuf>) -> Result<(), String> {
    Err("Windows에서만 쓸 수 있습니다.".into())
}
