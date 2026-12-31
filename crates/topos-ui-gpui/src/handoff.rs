// SPDX-License-Identifier: MIT OR Apache-2.0

//! 탐색기에서 연 `.rdp` 파일을 이미 실행 중인 앱에 넘깁니다. 같은 자료 폴더를 쓰는 앱끼리만 이어지며, 파일의
//! 경로만 넘깁니다.

use std::ffi::OsString;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::io::Write as _;
use std::os::windows::ffi::{OsStrExt as _, OsStringExt as _};
use std::os::windows::fs::OpenOptionsExt as _;
use std::os::windows::io::AsRawHandle as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::App;
use tokio::io::AsyncReadExt as _;
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use tokio::sync::mpsc::unbounded_channel;
use topos_core::files::data_dir;
use windows_sys::Win32::Foundation::ERROR_PIPE_BUSY;
use windows_sys::Win32::Storage::FileSystem::SECURITY_IDENTIFICATION;
use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;
use windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

use crate::store::store;
use crate::web_login;

/// Windows 경로의 최대 길이(32,767자)입니다.
const LIMIT: u64 = 65_536;

fn pipe() -> String {
    let mut hash = DefaultHasher::new();
    data_dir().to_string_lossy().to_lowercase().hash(&mut hash);
    format!(r"\\.\pipe\ToposWeaver-{:016x}", hash.finish())
}

/// 실행 중인 앱에 넘겼으면 참입니다.
pub fn send(file: &Path) -> bool {
    let open = || std::fs::OpenOptions::new().write(true).security_qos_flags(SECURITY_IDENTIFICATION).open(pipe());
    for _ in 0..20 {
        match open() {
            Ok(mut pipe) => {
                // 파일을 연 이 프로그램만 다른 앱의 창을 앞으로 나오게 할 수 있습니다.
                let mut server = 0;
                // SAFETY: 열려 있는 pipe의 핸들이고, `server`는 호출하는 동안 유효합니다.
                unsafe {
                    if GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut server) != 0 {
                        AllowSetForegroundWindow(server);
                    }
                }
                let path: Vec<u8> = file.as_os_str().encode_wide().flat_map(u16::to_le_bytes).collect();
                return pipe.write_all(&path).is_ok();
            }
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => std::thread::sleep(Duration::from_millis(50)),
            Err(_) => return false,
        }
    }
    false
}

async fn receive(pipe: NamedPipeServer) -> Option<PathBuf> {
    let mut bytes = Vec::new();
    let mut pipe = pipe.take(LIMIT);
    let read = tokio::time::timeout(Duration::from_secs(5), pipe.read_to_end(&mut bytes)).await;
    read.ok()?.ok()?;
    let wide: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes(*b)).collect();
    Some(OsString::from_wide(&wide).into()).filter(|path: &PathBuf| path.is_absolute())
}

/// 다른 실행에서 넘긴 파일을 엽니다. 같은 자료 폴더의 앱이 이미 받고 있으면 아무 일도 하지 않습니다.
pub fn listen(cx: &mut App) {
    let (tx, mut rx) = unbounded_channel();
    store(cx).rt.spawn(async move {
        let name = pipe();
        // 다른 컴퓨터의 접속은 기본으로 거절합니다.
        let Ok(mut server) = ServerOptions::new().first_pipe_instance(true).create(&name) else { return };
        while server.connect().await.is_ok() {
            let Ok(next) = ServerOptions::new().create(&name) else { return };
            if let Some(path) = receive(std::mem::replace(&mut server, next)).await
                && tx.send(path).is_err()
            {
                return;
            }
        }
    });
    cx.spawn(async move |cx| {
        while let Some(path) = rx.recv().await {
            cx.update(|cx| web_login::open_file(&path, cx));
        }
    })
    .detach();
}
