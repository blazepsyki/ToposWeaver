// SPDX-License-Identifier: MIT OR Apache-2.0

//! 설정과 세션 목록을 파일로 읽고 씁니다.

use std::collections::BTreeSet;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};

use serde::Serialize;
use serde::de::DeserializeOwned;

/// 설치 프로그램이 실행 파일 옆에 두는 파일입니다. 있으면 자료를 사용자 폴더에 둡니다.
const INSTALLED: &str = "topos_weaver_installed.txt";

static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();
/// 읽지 못했고 따로 옮기지도 못한 설정 파일입니다. 기본값으로 덮어쓰지 않게 저장을 막습니다.
static UNREAD: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

/// 자료 폴더를 바꿉니다. 파일을 처음 읽기 전에 한 번만 호출합니다.
pub fn set_data_dir(dir: PathBuf) {
    let _ = DATA_DIR.set(std::path::absolute(&dir).unwrap_or(dir));
}

/// 설정과 세션 목록을 두는 폴더입니다. 설치한 앱은 `%LOCALAPPDATA%\ToposWeaver`, 설치하지 않은 앱은 실행 파일이
/// 있는 폴더입니다.
pub fn data_dir() -> PathBuf {
    let default = || {
        let exe_dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
        Some(default_dir(exe_dir, std::env::var_os("LOCALAPPDATA").map(PathBuf::from)))
    };
    DATA_DIR.get_or_init(|| default().unwrap_or_default()).clone()
}

fn default_dir(exe_dir: PathBuf, local_app_data: Option<PathBuf>) -> PathBuf {
    match local_app_data {
        Some(user) if exe_dir.join(INSTALLED).is_file() => user.join("ToposWeaver"),
        _ => exe_dir,
    }
}

enum Unread {
    /// 파일을 열거나 읽지 못했습니다. 내용은 온전할 수 있습니다.
    Closed(String),
    /// 읽었지만 내용을 해석하지 못했습니다.
    Damaged(String),
}

fn read<T: DeserializeOwned + Default>(path: &Path) -> Result<T, Unread> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(T::default()),
        Err(e) => return Err(Unread::Closed(format!("{}: {e}", path.display()))),
    };
    // 메모장 등은 UTF-8 파일 앞에 BOM을 붙일 수 있습니다.
    let json = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    serde_json::from_slice(json).map_err(|e| Unread::Damaged(format!("{}: {e}", path.display())))
}

/// 파일이 없으면 기본값을 반환합니다. 내용을 읽을 수 없으면 오류를 반환하며 파일은 그대로 둡니다.
pub fn load_json<T: DeserializeOwned + Default>(path: &Path) -> Result<T, String> {
    read(path).map_err(|(Unread::Closed(e) | Unread::Damaged(e))| e)
}

/// 없어도 앱을 쓸 수 있는 설정 파일을 읽습니다. 읽지 못하면 기본값과 사용자에게 알릴 글을 반환합니다.
///
/// 내용이 손상됐으면 그 파일을 다른 이름으로 옮기고 새로 시작합니다. 파일을 열지 못했거나 옮기지 못했으면 이번
/// 실행에서는 [`save_config`]가 저장을 거절합니다.
pub fn load_config<T: DeserializeOwned + Default + Serialize>(path: &Path) -> (T, Option<String>) {
    let file = path.file_name().unwrap_or_default().to_string_lossy();
    let error = match read(path) {
        Ok(value) => return (value, None),
        Err(Unread::Damaged(e)) => {
            let name = path.file_stem().unwrap_or_default().to_string_lossy();
            let time = jiff::ZonedDateTime::now().strftime("%Y%m%d_%H%M%S_%3f");
            let kept = path.with_file_name(format!("{name}.damaged-{time}.json"));
            match std::fs::rename(path, &kept) {
                Ok(()) => {
                    // 다음에 시작할 때 이전 이름의 설정 파일을 대신 읽지 않게 합니다.
                    if let Err(e) = save_json(path, &T::default()) {
                        log::warn!("[CONFIG] {e}");
                    }
                    log::error!("[CONFIG] {e}; {}(으)로 옮기고 기본값을 씁니다.", kept.display());
                    let kept = kept.file_name().unwrap_or_default().to_string_lossy();
                    let text = format!("{file}의 내용이 손상되어 기본값으로 시작합니다. 원래 파일은 {kept}(으)로 남겼습니다.");
                    return (T::default(), Some(text));
                }
                Err(moving) => format!("{e} ({moving})"),
            }
        }
        Err(Unread::Closed(e)) => e,
    };
    log::error!("[CONFIG] {error}; 기본값을 쓰고 저장하지 않습니다.");
    UNREAD.lock().unwrap_or_else(PoisonError::into_inner).insert(path.to_owned());
    let text = format!(
        "{file}을 읽지 못해 기본값으로 시작합니다. 원래 파일을 지키기 위해, 다시 시작해 파일을 읽을 때까지 바꾼 값을 \
         저장하지 않습니다."
    );
    (T::default(), Some(text))
}

/// [`load_config`]로 읽은 설정 파일을 저장합니다.
pub fn save_config<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    if UNREAD.lock().unwrap_or_else(PoisonError::into_inner).contains(path) {
        return Err(format!("시작할 때 읽지 못한 파일이라 덮어쓰지 않았습니다. 앱을 다시 시작하십시오.\n{}", path.display()));
    }
    save_json(path, value)
}

/// 임시 파일에 모두 쓴 뒤 이름을 바꿉니다. 쓰는 도중에 실패해도 이전 파일이 남습니다.
pub fn save_json<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let temp = path.with_extension("json.tmp");
    let write = || -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut file = std::fs::File::create(&temp)?;
        file.write_all(&serde_json::to_vec_pretty(value)?)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp, path)
    };
    write().map_err(|e| {
        let _ = std::fs::remove_file(&temp);
        format!("{}: {e}", path.display())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    type Values = BTreeMap<String, u32>;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("topos_files_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        dir
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> =
            std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    }

    #[test]
    fn installed_app_keeps_data_in_the_user_folder() {
        let dir = folder("installed");
        let user = Some(PathBuf::from("user"));
        assert_eq!(default_dir(dir.clone(), user.clone()), dir);
        std::fs::write(dir.join(INSTALLED), "").unwrap();
        assert_eq!(default_dir(dir.clone(), user), Path::new("user").join("ToposWeaver"));
        assert_eq!(default_dir(dir.clone(), None), dir);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn damaged_config_is_kept_under_another_name() {
        let dir = folder("damaged");
        let path = dir.join("a.json");
        // 중간에 잘린 파일, 빈 파일, UTF-8이 아닌 파일, 형식이 다른 파일입니다.
        for (count, damaged) in [&b"{\"x\": 1"[..], b"", b"\xff\xfe{", b"[1]"].into_iter().enumerate() {
            std::fs::write(&path, damaged).unwrap();
            let (value, notice) = load_config::<Values>(&path);
            assert!(value.is_empty() && notice.is_some());
            let names = names(&dir);
            assert_eq!(names.len(), count + 2, "{names:?}");
            let kept = names.iter().filter(|n| n.starts_with("a.damaged-"));
            assert!(kept.map(|n| std::fs::read(dir.join(n)).unwrap()).any(|bytes| bytes == damaged));
            save_config(&path, &Values::from([("y".into(), 2)])).unwrap();
            assert_eq!(load_config::<Values>(&path), (Values::from([("y".into(), 2)]), None));
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn bom_is_accepted() {
        let dir = folder("bom");
        std::fs::write(dir.join("a.json"), b"\xef\xbb\xbf{\"x\": 1}").unwrap();
        assert_eq!(load_json::<Values>(&dir.join("a.json")).unwrap()["x"], 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// 다른 프로그램이 잠근 파일은 내용이 온전할 수 있으므로 잠금이 풀려도 덮어쓰지 않습니다.
    #[cfg(windows)]
    #[test]
    fn locked_config_is_not_overwritten() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = folder("locked");
        let path = dir.join("a.json");
        std::fs::write(&path, r#"{"x": 1}"#).unwrap();
        let lock = std::fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
        let (value, notice) = load_config::<Values>(&path);
        assert!(value.is_empty() && notice.is_some());
        drop(lock);
        assert!(save_config(&path, &value).is_err());
        assert_eq!((load_json::<Values>(&path).unwrap()["x"], names(&dir)), (1, vec!["a.json".to_owned()]));

        // 저장하는 동안 잠겨 있으면 실패를 알리고 임시 파일을 남기지 않습니다.
        let path = dir.join("b.json");
        save_config(&path, &value).unwrap();
        let _lock = std::fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
        assert!(save_config(&path, &value).is_err());
        assert_eq!(names(&dir), ["a.json", "b.json"]);
        drop(_lock);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
