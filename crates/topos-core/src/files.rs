// SPDX-License-Identifier: MIT OR Apache-2.0

//! 설정과 세션 목록을 파일로 읽고 씁니다.

use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde::Serialize;
use serde::de::DeserializeOwned;

static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();

/// 자료 폴더를 바꿉니다. 파일을 처음 읽기 전에 한 번만 호출합니다.
pub fn set_data_dir(dir: PathBuf) {
    let _ = DATA_DIR.set(dir);
}

/// 설정과 세션 목록을 두는 폴더입니다. 기본값은 실행 파일이 있는 폴더입니다.
pub fn data_dir() -> PathBuf {
    let exe_dir = || Some(std::env::current_exe().ok()?.parent()?.to_path_buf());
    DATA_DIR.get().cloned().or_else(exe_dir).unwrap_or_default()
}

/// 파일이 없으면 기본값을 반환합니다. 내용을 읽을 수 없으면 오류를 반환하며 파일은 그대로 둡니다.
pub fn load_json<T: DeserializeOwned + Default>(path: &Path) -> Result<T, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(T::default()),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

/// 임시 파일에 모두 쓴 뒤 이름을 바꿉니다. 쓰는 도중에 실패해도 이전 파일이 남습니다.
pub fn save_json<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let write = || -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let temp = path.with_extension("json.tmp");
        let mut file = std::fs::File::create(&temp)?;
        file.write_all(&serde_json::to_vec_pretty(value)?)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp, path)
    };
    write().map_err(|e| format!("{}: {e}", path.display()))
}
