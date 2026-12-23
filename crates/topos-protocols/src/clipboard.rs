// SPDX-License-Identifier: MIT OR Apache-2.0

//! RDP 클립보드입니다. 글과 파일을 양방향으로 복사합니다. Windows 메시지를 처리하는 화면 스레드에서
//! 호출해야 합니다.

use tokio::sync::mpsc;

#[cfg(windows)]
use ironrdp_cliprdr::backend::{ClipboardMessage, ClipboardMessageProxy, CliprdrBackendFactory};
#[cfg(windows)]
use ironrdp_cliprdr_native::WinClipboard;

#[cfg(windows)]
#[derive(Debug)]
struct ChannelProxy {
    tx: mpsc::UnboundedSender<ClipboardMessage>,
    offered: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

#[cfg(windows)]
impl ClipboardMessageProxy for ChannelProxy {
    fn send_clipboard_message(&self, message: ClipboardMessage) {
        let files = match &message {
            ClipboardMessage::SendInitiateFileCopy(files) => Some(files.len()),
            ClipboardMessage::SendInitiateCopy(_) => Some(0),
            _ => None,
        };
        if let Some(files) = files {
            self.offered.store(files, std::sync::atomic::Ordering::Relaxed);
        }
        let _ = self.tx.send(message);
    }
}

#[cfg(windows)]
type Entry = (WinClipboard, std::sync::Arc<std::sync::atomic::AtomicUsize>);

#[cfg(windows)]
thread_local! {
    static WIN_CLIPBOARDS: std::cell::RefCell<std::collections::HashMap<u64, Entry>>
        = std::cell::RefCell::new(std::collections::HashMap::new());
}

/// 지금 클립보드에 있는 파일 중 이 세션의 서버에 붙여넣을 수 있다고 알린 개수입니다. 폴더 안의 파일도
/// 셉니다. 서버가 파일 복사를 지원하지 않으면 0입니다.
#[cfg(windows)]
pub fn offered_files(session_id: u64) -> usize {
    WIN_CLIPBOARDS.with(|m| {
        m.borrow().get(&session_id).map_or(0, |(_, offered)| offered.load(std::sync::atomic::Ordering::Relaxed))
    })
}

#[cfg(not(windows))]
pub fn offered_files(_session_id: u64) -> usize {
    0
}

/// 탐색기에서 복사한 것처럼 파일과 폴더를 클립보드에 넣습니다. `owner`는 이 프로그램의 창 핸들입니다.
#[cfg(windows)]
pub fn copy_files(paths: &[std::path::PathBuf], owner: isize) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt as _;
    use windows_sys::Win32::Foundation::{GlobalFree, POINT};
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
    use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
    use windows_sys::Win32::System::Ole::CF_HDROP;
    use windows_sys::Win32::UI::Shell::DROPFILES;

    // DROPFILES 뒤에 NUL로 끝나는 경로를 잇고, 마지막에 NUL을 하나 더 둡니다.
    let mut names: Vec<u16> = paths.iter().flat_map(|p| p.as_os_str().encode_wide().chain([0])).collect();
    names.push(0);
    let header = size_of::<DROPFILES>();
    let failed = || format!("클립보드를 쓸 수 없습니다: {}", std::io::Error::last_os_error());
    // SAFETY: 할당한 크기 안에만 쓰며, 메모리는 클립보드에 넘기거나 실패하면 직접 해제합니다.
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, header + names.len() * 2);
        if memory.is_null() {
            return Err(failed());
        }
        let at = GlobalLock(memory);
        if at.is_null() {
            let error = failed();
            GlobalFree(memory);
            return Err(error);
        }
        let drop = DROPFILES { pFiles: header as u32, pt: POINT { x: 0, y: 0 }, fNC: 0, fWide: 1 };
        at.cast::<DROPFILES>().write_unaligned(drop);
        std::ptr::copy_nonoverlapping(names.as_ptr().cast::<u8>(), at.cast::<u8>().add(header), names.len() * 2);
        GlobalUnlock(memory);
        if OpenClipboard(owner as _) == 0 {
            let error = failed();
            GlobalFree(memory);
            return Err(error);
        }
        let done = EmptyClipboard() != 0 && !SetClipboardData(CF_HDROP.into(), memory).is_null();
        let error = failed();
        CloseClipboard();
        if !done {
            GlobalFree(memory);
            return Err(error);
        }
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn copy_files(_paths: &[std::path::PathBuf], _owner: isize) -> Result<(), String> {
    Err("Windows에서만 쓸 수 있습니다.".into())
}

#[cfg(windows)]
pub fn create_cliprdr_backend(
    session_id: u64,
) -> (
    Option<Box<dyn CliprdrBackendFactory + Send>>,
    Option<mpsc::UnboundedReceiver<ClipboardMessage>>,
) {
    let (cb_tx, cb_rx) = mpsc::unbounded_channel::<ClipboardMessage>();
    let offered = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let proxy = ChannelProxy { tx: cb_tx, offered: offered.clone() };

    match WinClipboard::with_file_transfer(proxy, true) {
        Ok(win_clipboard) => {
            let factory = win_clipboard.backend_factory();
            WIN_CLIPBOARDS.with(|m| m.borrow_mut().insert(session_id, (win_clipboard, offered)));
            (Some(factory), Some(cb_rx))
        }
        Err(e) => {
            log::info!("[CLIPRDR] WinClipboard creation failed: {}", e);
            (None, None)
        }
    }
}

#[cfg(not(windows))]
pub fn create_cliprdr_backend(
    _session_id: u64,
) -> (
    Option<Box<dyn ironrdp_cliprdr::backend::CliprdrBackendFactory + Send>>,
    Option<mpsc::UnboundedReceiver<ironrdp_cliprdr::backend::ClipboardMessage>>,
) {
    (None, None)
}

#[cfg(windows)]
pub fn remove_clipboard_for_session(session_id: u64) {
    WIN_CLIPBOARDS.with(|m| {
        m.borrow_mut().remove(&session_id);
    });
}

#[cfg(not(windows))]
pub fn remove_clipboard_for_session(_session_id: u64) {}
