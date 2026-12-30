// SPDX-License-Identifier: MIT OR Apache-2.0

//! 실행 중인 세션입니다. 화면은 이벤트를 넘기고 상태를 읽어 그리기만 합니다.

use std::path::Path;
use std::time::Instant;

use encoding_rs::{Decoder, Encoding, UTF_8};
use tokio::sync::mpsc::UnboundedSender;
use topos_terminal::Terminal;
use topos_terminal::input::{Key, Modifiers, MouseAction};

use crate::connection::{ConnectRequest, ConnectionEvent, ConnectionInput, RemoteInput, SerialLine};
use crate::display::RemoteDisplayState;
use crate::input::{current_keyboard_indicators, remote_secure_attention_inputs, unicode_inputs_for_text};
use crate::logging::rdp_trace_enabled;
use crate::record::Recorder;
use crate::typing::{self, encode};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteDisplayProtocol {
    Rdp,
    Vnc,
}

// 세션마다 하나뿐이라 크기 차이가 문제되지 않습니다.
#[allow(clippy::large_enum_variant)]
pub enum Screen {
    Terminal(Terminal),
    Remote { display: RemoteDisplayState, protocol: RemoteDisplayProtocol },
}

pub struct Session {
    id: u64,
    title: String,
    screen: Screen,
    sender: Option<UnboundedSender<ConnectionInput>>,
    /// 원격 화면을 이 픽셀 크기에 맞춥니다. 서버에서 정한 크기로 두면 없습니다.
    viewport: Option<(u16, u16)>,
    /// UTF-8이 아닌 서버의 문자 인코딩입니다. 받은 데이터가 글자 중간에서 끊길 수 있어 decoder를 이어서 씁니다.
    encoding: Option<(&'static Encoding, Decoder)>,
    recorder: Option<Recorder>,
}

impl Session {
    pub fn new(id: u64, request: &ConnectRequest) -> Self {
        let remote = |width, height, protocol| Screen::Remote {
            display: RemoteDisplayState::new(width, height),
            protocol,
        };
        let mut screen = match request {
            ConnectRequest::Rdp { width, height, .. } => remote(*width, *height, RemoteDisplayProtocol::Rdp),
            ConnectRequest::Vnc { .. } => remote(1280, 720, RemoteDisplayProtocol::Vnc),
            _ => Screen::Terminal(Terminal::new(24, 80)),
        };
        if let Screen::Remote { display, protocol: RemoteDisplayProtocol::Vnc } = &mut screen {
            display.status_message = Some("Connecting to VNC server...".to_string());
        }
        Self { id, title: request.title(), screen, sender: None, viewport: None, encoding: None, recorder: None }
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn screen(&self) -> &Screen {
        &self.screen
    }

    pub fn terminal(&self) -> Option<&Terminal> {
        match &self.screen {
            Screen::Terminal(terminal) => Some(terminal),
            Screen::Remote { .. } => None,
        }
    }

    pub fn terminal_mut(&mut self) -> Option<&mut Terminal> {
        match &mut self.screen {
            Screen::Terminal(terminal) => Some(terminal),
            Screen::Remote { .. } => None,
        }
    }

    /// 서버의 문자 인코딩입니다. 모르는 이름이면 UTF-8로 봅니다.
    pub fn set_encoding(&mut self, name: &str) {
        let encoding = Some(typing::encoding(name)).filter(|e| *e != UTF_8);
        self.encoding = encoding.map(|e| (e, e.new_decoder_without_bom_handling()));
    }

    // ── 출력 기록 ───────────────────────────────────────────────────────

    /// 지금까지의 출력부터 파일로 기록합니다.
    pub fn record(&mut self, folder: &Path, name: &str) -> Result<(), String> {
        if let Screen::Terminal(terminal) = &self.screen {
            self.recorder = Some(Recorder::start(folder, name, terminal)?);
        }
        Ok(())
    }

    pub fn stop_recording(&mut self) {
        self.recorder = None;
    }

    pub fn recorder(&self) -> Option<&Recorder> {
        self.recorder.as_ref()
    }

    /// 터미널에 출력하고 프로그램에 보낼 답을 반환합니다.
    fn output(&mut self, bytes: &[u8]) -> Vec<u8> {
        let Screen::Terminal(terminal) = &mut self.screen else { return Vec::new() };
        if let Some(recorder) = &self.recorder {
            recorder.output(bytes);
        }
        terminal.advance(bytes)
    }

    pub fn is_rdp(&self) -> bool {
        matches!(self.screen, Screen::Remote { protocol: RemoteDisplayProtocol::Rdp, .. })
    }

    pub fn is_connected(&self) -> bool {
        self.sender.is_some()
    }

    fn send(&self, input: ConnectionInput) {
        if let Some(sender) = &self.sender {
            let _ = sender.send(input);
        }
    }

    fn send_bytes(&self, bytes: Vec<u8>) {
        if !bytes.is_empty() {
            self.send(ConnectionInput::Data(bytes));
        }
    }

    // ── 연결 이벤트 ─────────────────────────────────────────────────────

    pub fn handle_event(&mut self, event: ConnectionEvent) {
        match event {
            ConnectionEvent::Connected(sender) => {
                self.sender = Some(sender);
                if let Some((encoding, decoder)) = &mut self.encoding {
                    *decoder = encoding.new_decoder_without_bom_handling();
                }
                self.send_size();
                if let Screen::Remote { .. } = self.screen {
                    self.send(ConnectionInput::SyncKeyboardIndicators(current_keyboard_indicators()));
                }
            }
            ConnectionEvent::Data(data) => match &self.screen {
                Screen::Terminal(_) => {
                    let response = match &mut self.encoding {
                        Some((_, decoder)) => {
                            let mut text = String::with_capacity(decoder.max_utf8_buffer_length(data.len()).unwrap_or(0));
                            let _ = decoder.decode_to_string(&data, &mut text, false);
                            self.output(text.as_bytes())
                        }
                        None => self.output(&data),
                    };
                    self.send_bytes(response);
                }
                Screen::Remote { .. } => {
                    let text = String::from_utf8_lossy(&data);
                    if !text.trim().is_empty() {
                        log::info!("[REMOTE] {}", text.trim());
                    }
                }
            },
            ConnectionEvent::Frames(frames, _) => {
                let Screen::Remote { display, .. } = &mut self.screen else { return };
                let count = frames.len();
                display.status_message = None;
                let stats = display.apply_batch(frames);
                if rdp_trace_enabled() {
                    let id = self.id;
                    let (full, rect) = (stats.full_count, stats.rect_count);
                    log::info!("[RDP-UI] session_id={id} frames={count} full={full} rect={rect}");
                    if let Some(reason) = stats.forced_full_upload_reason {
                        let reason = reason.as_str();
                        log::info!("[RDP-UI] force_full_upload session_id={id} reason={reason} rects={rect}");
                    }
                }
            }
            // 이 컴퓨터의 클립보드에 넣을지는 화면이 정합니다.
            ConnectionEvent::Clipboard(_) => {}
            ConnectionEvent::Signals(_) => {}
            ConnectionEvent::Reconnecting(text) => {
                self.sender = None;
                match &mut self.screen {
                    Screen::Terminal(_) => {
                        let _ = self.output(format!("\r\n[{text}]\r\n").as_bytes());
                    }
                    Screen::Remote { display, .. } => display.status_message = Some(text),
                }
            }
            ConnectionEvent::Disconnected => self.end("Disconnected".to_string()),
            ConnectionEvent::Error(error) => {
                log::error!("[Connection Error] {error}");
                self.end(format!("Error: {error}"));
            }
        }
    }

    fn end(&mut self, message: String) {
        self.sender = None;
        match &mut self.screen {
            Screen::Terminal(_) => {
                // 전체 화면 프로그램 실행 중에 끊겨도 원래 화면과 커서로 돌아와 안내를 표시합니다.
                let text = format!("\x1b[?1049l\x1b[?25h\x1b[0m\r\n\x1b[31m[{message}]\x1b[0m\r\n");
                let _ = self.output(text.as_bytes());
            }
            Screen::Remote { display, .. } => display.status_message = Some(message),
        }
    }

    /// 묶음 갱신을 화면에 반영할 시각입니다. 그 시각에 [`Self::flush_expired_sync`]를 호출합니다.
    pub fn sync_deadline(&self) -> Option<Instant> {
        self.terminal()?.sync_deadline()
    }

    pub fn flush_expired_sync(&mut self) {
        if let Some(terminal) = self.terminal_mut() {
            let response = terminal.flush_expired_sync();
            self.send_bytes(response);
        }
    }

    /// 연결을 끝냅니다. 마지막 화면은 그대로 남습니다.
    pub fn shutdown(&mut self) {
        self.send(ConnectionInput::Shutdown);
        self.sender = None;
    }

    // ── 크기와 포커스 ───────────────────────────────────────────────────

    pub fn resize_terminal(&mut self, rows: usize, cols: usize) {
        if self.terminal_mut().is_some_and(|terminal| terminal.resize(rows, cols)) {
            if let (Some(recorder), Some(terminal)) = (&self.recorder, self.terminal()) {
                recorder.resize(terminal.rows(), terminal.cols());
            }
            self.send_size();
        }
    }

    /// 원격 화면의 크기를 바꾸도록 요청합니다. 다시 연결해도 유지합니다.
    pub fn resize_viewport(&mut self, width: u16, height: u16) {
        if matches!(self.screen, Screen::Remote { .. }) && self.viewport != Some((width, height)) {
            self.viewport = Some((width, height));
            self.send_size();
        }
    }

    fn send_size(&self) {
        let (cols, rows) = match &self.screen {
            Screen::Terminal(terminal) => (terminal.cols() as u16, terminal.rows() as u16),
            Screen::Remote { .. } => match self.viewport {
                Some(size) => size,
                None => return,
            },
        };
        self.send(ConnectionInput::Resize { cols, rows });
    }

    pub fn set_focus(&mut self, focused: bool) {
        match &self.screen {
            Screen::Terminal(terminal) => self.send_bytes(terminal.encode_focus(focused).unwrap_or_default()),
            Screen::Remote { .. } if focused => self.sync_keyboard_indicators(),
            Screen::Remote { .. } => self.send(ConnectionInput::ReleaseAllModifiers),
        }
    }

    // ── 입력 ────────────────────────────────────────────────────────────

    /// 터미널에 직접 입력한 바이트를 보냅니다. 이전 출력을 보고 있었으면 맨 아래로 돌아옵니다.
    fn type_bytes(&mut self, bytes: Vec<u8>) {
        if bytes.is_empty() || !self.is_connected() {
            return;
        }
        if let Some(terminal) = self.terminal_mut() {
            terminal.scroll_to(0);
            terminal.clear_selection();
        }
        self.send_bytes(match (&self.encoding, std::str::from_utf8(&bytes)) {
            (Some((encoding, _)), Ok(text)) => encode(text, encoding),
            _ => bytes,
        });
    }

    pub fn key(&mut self, key: &Key, mods: Modifiers) {
        if let Some(terminal) = self.terminal() {
            self.type_bytes(terminal.encode_key(key, mods));
        }
    }

    /// IME가 완성한 글자입니다.
    pub fn text(&mut self, text: &str) {
        match &self.screen {
            Screen::Terminal(_) => self.type_bytes(text.as_bytes().to_vec()),
            Screen::Remote { .. } => {
                for input in unicode_inputs_for_text(text) {
                    self.remote_input(input);
                }
            }
        }
    }

    pub fn paste(&mut self, text: &str) {
        if let Some(terminal) = self.terminal() {
            self.type_bytes(terminal.encode_paste(text));
        }
    }

    /// 통신선을 잠시 끊긴 상태로 두는 신호(Break)입니다. 장비의 복구 모드로 들어갈 때 씁니다.
    pub fn send_break(&self) {
        self.send(ConnectionInput::Break);
    }

    /// Serial의 DTR이나 RTS를 켜거나 끕니다.
    pub fn set_line(&self, line: SerialLine, on: bool) {
        self.send(ConnectionInput::SetLine(line, on));
    }

    pub fn mouse(&mut self, action: MouseAction, row: usize, col: usize, mods: Modifiers) {
        if let Some(terminal) = self.terminal() {
            self.send_bytes(terminal.encode_mouse(action, row, col, mods).unwrap_or_default());
        }
    }

    pub fn wheel(&mut self, up: bool, row: usize, col: usize, mods: Modifiers) {
        if let Some(terminal) = self.terminal_mut() {
            let bytes = terminal.wheel(up, row, col, mods).unwrap_or_default();
            self.send_bytes(bytes);
        }
    }

    pub fn remote_input(&self, input: RemoteInput) {
        if let Screen::Remote { .. } = self.screen {
            self.send(ConnectionInput::RemoteInput(input));
        }
    }

    /// 이 컴퓨터의 클립보드에 있는 글을 서버에 알립니다.
    pub fn send_clipboard(&self, text: String) {
        if let Screen::Remote { .. } = self.screen {
            self.send(ConnectionInput::Clipboard(text));
        }
    }

    pub fn sync_keyboard_indicators(&self) {
        if let Screen::Remote { .. } = self.screen {
            self.send(ConnectionInput::SyncKeyboardIndicators(current_keyboard_indicators()));
        }
    }

    pub fn secure_attention(&self, down: bool) {
        if self.is_rdp() {
            for input in remote_secure_attention_inputs(down) {
                self.remote_input(input);
            }
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connection::Turn;
    use crate::display::FrameUpdate;
    use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

    fn connected(request: ConnectRequest) -> (Session, UnboundedReceiver<ConnectionInput>) {
        let mut session = Session::new(7, &request);
        let (tx, rx) = unbounded_channel();
        session.handle_event(ConnectionEvent::Connected(tx));
        (session, rx)
    }

    fn telnet() -> ConnectRequest {
        ConnectRequest::Telnet { host: "host".into(), port: 23 }
    }

    /// 보낸 입력을 한 줄로 나타냅니다.
    fn sent(rx: &mut UnboundedReceiver<ConnectionInput>) -> String {
        let mut out = Vec::new();
        while let Ok(input) = rx.try_recv() {
            out.push(match input {
                ConnectionInput::Data(bytes) => format!("{:?}", String::from_utf8_lossy(&bytes)),
                ConnectionInput::Resize { cols, rows } => format!("{cols}x{rows}"),
                ConnectionInput::SyncKeyboardIndicators(_) => "sync".into(),
                ConnectionInput::ReleaseAllModifiers => "release".into(),
                ConnectionInput::Shutdown => "shutdown".into(),
                ConnectionInput::RemoteInput(RemoteInput::KeyboardUnicode { codepoint, down }) => {
                    format!("{codepoint:x}{}", if down { "+" } else { "-" })
                }
                ConnectionInput::RemoteInput(_) => "remote".into(),
                ConnectionInput::Clipboard(text) => format!("clipboard {text}"),
                ConnectionInput::Break => "break".into(),
                ConnectionInput::SetLine(line, on) => format!("{line:?} {on}"),
            });
        }
        out.join(" ")
    }

    #[test]
    fn terminal_session_routes_output_input_and_shutdown() {
        let (mut session, mut rx) = connected(telnet());
        assert_eq!(sent(&mut rx), "80x24");
        session.resize_terminal(10, 40);
        session.resize_terminal(10, 40);
        assert_eq!(sent(&mut rx), "40x10");
        session.handle_event(ConnectionEvent::Data(b"hi\x1b[6n\x1b[?1h\x1b[?2004h".to_vec()));
        assert_eq!(sent(&mut rx), r#""\u{1b}[1;3R""#);
        session.key(&Key::Up, Modifiers::default());
        session.text("한");
        session.paste("a\nb");
        assert_eq!(sent(&mut rx), r#""\u{1b}OA" "한" "\u{1b}[200~a\rb\u{1b}[201~""#);
        drop(session);
        assert_eq!(sent(&mut rx), "shutdown");
    }

    #[test]
    fn other_encodings_are_converted_both_ways() {
        let (mut session, mut rx) = connected(telnet());
        let _ = sent(&mut rx);
        session.set_encoding("EUC-KR");
        // 글자 중간에서 끊겨 와도 이어 붙입니다.
        for part in [&b"\xb0"[..], b"\xa1\x1b[31m\xb3", b"\xaa\r\n"] {
            session.handle_event(ConnectionEvent::Data(part.to_vec()));
        }
        assert!(session.terminal().unwrap().screen_text().starts_with("가나"));
        session.text("똠A");
        session.paste("가😀");
        let mut bytes = Vec::new();
        while let Ok(ConnectionInput::Data(data)) = rx.try_recv() {
            bytes.push(data);
        }
        assert_eq!(bytes, [b"\x8c\x63A".to_vec(), b"\xb0\xa1?".to_vec()]);
        // 앱이 넣는 안내는 바꾸지 않습니다.
        session.handle_event(ConnectionEvent::Reconnecting("다시".into()));
        assert!(session.terminal().unwrap().screen_text().contains("[다시]"));
        for name in ["UTF-8", "없는 이름", "UTF-16LE"] {
            session.set_encoding(name);
            assert!(session.encoding.is_none(), "{name}");
        }
    }

    #[test]
    fn typing_returns_to_the_bottom_and_clears_selection() {
        let (mut session, _rx) = connected(telnet());
        session.resize_terminal(2, 10);
        session.handle_event(ConnectionEvent::Data(b"1\r\n2\r\n3\r\n4".to_vec()));
        session.wheel(true, 0, 0, Modifiers::default());
        let terminal = session.terminal_mut().unwrap();
        terminal.select_start(0, 0, false);
        terminal.select_update(0, 0, true);
        assert!(terminal.scroll_offset() > 0 && terminal.selected_text().is_some());
        session.key(&Key::Enter, Modifiers::default());
        let terminal = session.terminal().unwrap();
        assert_eq!((terminal.scroll_offset(), terminal.selected_text()), (0, None));
    }

    #[test]
    fn disconnect_leaves_the_message_on_the_primary_screen() {
        let (mut session, _rx) = connected(telnet());
        session.handle_event(ConnectionEvent::Data(b"shell\x1b[?1049h\x1b[?25lfull screen".to_vec()));
        session.handle_event(ConnectionEvent::Disconnected);
        assert!(!session.is_connected());
        let terminal = session.terminal().unwrap();
        let text = terminal.screen_text();
        assert!(text.starts_with("shell\n[Disconnected]"), "{text:?}");
        assert_ne!(terminal.cursor().unwrap().shape, topos_terminal::CursorShape::Hidden);
    }

    #[test]
    fn remote_session_uses_viewport_and_remote_input() {
        let (mut session, mut rx) =
            connected(ConnectRequest::Vnc { host: "host".into(), port: 5900, password: None });
        // 크기를 맞추지 않는 세션은 서버의 크기를 바꾸지 않습니다.
        assert_eq!(sent(&mut rx), "sync");
        session.resize_viewport(800, 600);
        session.resize_viewport(800, 600);
        assert_eq!(sent(&mut rx), "800x600");
        let Screen::Remote { display, .. } = session.screen() else { panic!() };
        assert!(display.status_message.is_some());
        session.handle_event(ConnectionEvent::Frames(vec![FrameUpdate::Full { width: 1, height: 1, rgba: vec![0; 4] }], Turn::default()));
        let Screen::Remote { display, .. } = session.screen() else { panic!() };
        assert!(display.status_message.is_none() && display.width == 1);
        // 다시 연결하는 동안에는 입력을 보내지 않고, 연결되면 새 통로로 보냅니다.
        session.handle_event(ConnectionEvent::Reconnecting("again".into()));
        session.text("나");
        assert!(!session.is_connected() && sent(&mut rx).is_empty());
        let (tx, mut rx) = unbounded_channel();
        session.handle_event(ConnectionEvent::Connected(tx));
        assert_eq!(sent(&mut rx), "800x600 sync");
        session.text("가");
        session.set_focus(false);
        session.key(&Key::Enter, Modifiers::default());
        session.secure_attention(true);
        assert_eq!(sent(&mut rx), "ac00+ ac00- release");
    }
}
