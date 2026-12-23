// SPDX-License-Identifier: MIT OR Apache-2.0

//! RDP 클립보드입니다. Windows 메시지를 처리하는 화면 스레드에서 호출해야 합니다.

use tokio::sync::mpsc;

#[cfg(windows)]
use ironrdp_cliprdr::backend::{ClipboardMessage, ClipboardMessageProxy, CliprdrBackendFactory};
#[cfg(windows)]
use ironrdp_cliprdr_native::WinClipboard;

#[cfg(windows)]
#[derive(Debug)]
struct ChannelProxy {
    tx: mpsc::UnboundedSender<ClipboardMessage>,
}

#[cfg(windows)]
impl ClipboardMessageProxy for ChannelProxy {
    fn send_clipboard_message(&self, message: ClipboardMessage) {
        let _ = self.tx.send(message);
    }
}

#[cfg(windows)]
thread_local! {
    static WIN_CLIPBOARDS: std::cell::RefCell<std::collections::HashMap<u64, WinClipboard>>
        = std::cell::RefCell::new(std::collections::HashMap::new());
}

#[cfg(windows)]
pub fn create_cliprdr_backend(
    session_id: u64,
) -> (
    Option<Box<dyn CliprdrBackendFactory + Send>>,
    Option<mpsc::UnboundedReceiver<ClipboardMessage>>,
) {
    let (cb_tx, cb_rx) = mpsc::unbounded_channel::<ClipboardMessage>();
    let proxy = Box::new(ChannelProxy { tx: cb_tx });

    match WinClipboard::new(*proxy) {
        Ok(win_clipboard) => {
            let factory = win_clipboard.backend_factory();
            WIN_CLIPBOARDS.with(|m| m.borrow_mut().insert(session_id, win_clipboard));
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
