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

/// 이번 실행의 로그 파일입니다.
pub fn log_path() -> &'static Path {
    SESSION_LOG_PATH
        .get_or_init(|| {
            let timestamp = chrono::Local::now().format("%Y%m%d_%H%M%S").to_string();
            Path::new("logs").join(format!("topos_weaver_{}.log", timestamp))
        })
        .as_path()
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

fn init_session_log_file() -> Result<(), String> {
    let path = log_path().to_path_buf();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("cannot create log dir: {}", e))?;
    }

    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| format!("cannot open runtime log: {}", e))?;

    writeln!(
        file,
        "\n=== ToposWeaver run start {} ===",
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f")
    )
    .map_err(|e| format!("cannot write runtime log header: {}", e))?;

    let _ = SESSION_LOG_FILE.set(Arc::new(Mutex::new(file)));
    Ok(())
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

/// 로그 파일을 만들고 전역 logger를 설정합니다. 프로그램 시작 때 한 번 호출합니다.
pub fn init() {
    let _ = CONSOLE_LOG_ENABLED.set(attach_parent_console_if_available());
    let _ = init_session_log_file();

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
}
