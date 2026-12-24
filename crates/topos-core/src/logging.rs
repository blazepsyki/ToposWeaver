// SPDX-License-Identifier: MIT OR Apache-2.0

use env_logger::Env;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

static RDP_TRACE_ENABLED: OnceLock<bool> = OnceLock::new();
static SESSION_LOG_PATH: OnceLock<PathBuf> = OnceLock::new();
static SESSION_LOG_FILE: OnceLock<Arc<Mutex<File>>> = OnceLock::new();
static CONSOLE_LOG_ENABLED: OnceLock<bool> = OnceLock::new();

struct TeeLoggerWriter {
    file: Arc<Mutex<File>>,
    mirror_to_stderr: bool,
}

impl Write for TeeLoggerWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.mirror_to_stderr {
            let _ = io::stderr().write_all(buf);
        }
        if let Ok(mut f) = self.file.lock() {
            f.write_all(buf)?;
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if let Ok(mut f) = self.file.lock() {
            f.flush()?;
        }
        Ok(())
    }
}

/// 이번 실행의 로그 파일입니다. 자료 폴더의 `logs`에 두고, 그곳에 쓸 수 없으면 임시 폴더에 둡니다.
pub fn log_path() -> &'static Path {
    SESSION_LOG_PATH.get_or_init(|| log_path_in(&crate::files::data_dir()))
}

fn log_path_in(dir: &Path) -> PathBuf {
    let timestamp = jiff::ZonedDateTime::now().strftime("%Y%m%d_%H%M%S");
    dir.join("logs").join(format!("topos_weaver_{timestamp}.log"))
}

pub fn rdp_trace_enabled() -> bool {
    *RDP_TRACE_ENABLED.get_or_init(|| {
        std::env::var("TOPOS_WEAVER_RDP_TRACE")
            .or_else(|_| std::env::var("KTERM_RDP_TRACE"))
            .map(|v| {
                let v = v.to_ascii_lowercase();
                v == "1" || v == "true" || v == "yes" || v == "on"
            })
            .unwrap_or(false)
    })
}

fn open_log(path: &Path) -> Result<File, String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }

    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| format!("{}: {e}", path.display()))?;

    writeln!(
        file,
        "\n=== ToposWeaver run start {} ===",
        jiff::ZonedDateTime::now().strftime("%Y-%m-%d %H:%M:%S%.3f")
    )
    .map_err(|e| format!("{}: {e}", path.display()))?;

    Ok(file)
}

#[cfg(target_os = "windows")]
fn attach_parent_console_if_available() -> bool {
    use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};

    // GUI 서브시스템으로 실행되더라도 부모 터미널이 있으면 붙어서 로그를 보여준다.
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) != 0 }
}

#[cfg(not(target_os = "windows"))]
fn attach_parent_console_if_available() -> bool {
    false
}

/// 로그 파일을 만들고 전역 logger를 설정합니다. 자료 폴더를 정한 뒤 프로그램 시작 때 한 번 호출합니다.
/// 자료 폴더에 쓸 수 없으면 그 이유를 반환합니다.
pub fn init() -> Result<(), String> {
    let _ = CONSOLE_LOG_ENABLED.set(attach_parent_console_if_available());
    let path = log_path_in(&crate::files::data_dir());
    let mut result = open_log(&path).map(|file| (path, file));
    let blocked = result.as_ref().err().cloned();
    if blocked.is_some() {
        let path = log_path_in(&std::env::temp_dir().join("ToposWeaver"));
        result = open_log(&path).map(|file| (path, file));
    }
    if let Ok((path, file)) = result {
        let _ = SESSION_LOG_PATH.set(path);
        let _ = SESSION_LOG_FILE.set(Arc::new(Mutex::new(file)));
    }

    let mut logger = env_logger::Builder::from_env(Env::default().default_filter_or("info"));
    logger.format_timestamp_millis();
    if let Some(file) = SESSION_LOG_FILE.get().cloned() {
        logger.target(env_logger::Target::Pipe(Box::new(TeeLoggerWriter {
            file,
            mirror_to_stderr: *CONSOLE_LOG_ENABLED.get().unwrap_or(&false),
        })));
    }
    let _ = logger.try_init();

    log::info!("[LOG] unified session log file: {}", log_path().display());
    match blocked {
        Some(e) => {
            log::warn!("[LOG] 자료 폴더에 쓸 수 없습니다: {e}");
            Err(e)
        }
        None => Ok(()),
    }
}
