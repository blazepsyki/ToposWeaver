// SPDX-License-Identifier: MIT OR Apache-2.0

use iced::widget::operation::focus;
use iced::{window, Task};

use topos_core::connection::{self, ConnectRequest, Secrets};
use topos_core::display::RemoteDisplayState;
use topos_core::local_shell::LocalShellOption;
use topos_core::session::{Screen, Session};
use topos_core::settings::save_settings;
use topos_terminal::input::Key;

use crate::app::{Message, State, TabKind};
use crate::terminal::{TerminalAction, TerminalUi};

pub fn update(state: &mut State, message: Message) -> Task<Message> {
    match message {
        Message::TabSelected(index) => {
            if index < state.tabs.len() {
                state.active_index = index;
            }
            Task::none()
        }
        Message::CloseTab(index) => {
            if state.tabs.len() <= 1 || index >= state.tabs.len() {
                return Task::none();
            }
            // 세션이 사라지면서 연결에 종료를 알립니다.
            let tab = state.tabs.remove(index);
            topos_protocols::clipboard::remove_clipboard_for_session(tab.id);
            // 앞쪽 탭을 닫아도 보고 있던 탭을 유지합니다.
            if index < state.active_index || state.active_index == state.tabs.len() {
                state.active_index -= 1;
            }
            Task::none()
        }
        Message::NewSshTab => {
            state.open_tab(TabKind::Welcome);
            Task::none()
        }
        Message::TerminalKey(key, mods) => {
            let Some(session) = state.active_session_mut() else { return Task::none() };
            if mods.ctrl && !mods.alt {
                match key {
                    Key::Char { key: 'c' | 'C', .. } => {
                        if let Some(text) = session.terminal().and_then(|t| t.selected_text()) {
                            return iced::clipboard::write(text);
                        }
                    }
                    Key::Char { key: 'v' | 'V', .. } => {
                        return iced::clipboard::read().map(Message::PasteData);
                    }
                    _ => {}
                }
            }
            if key == Key::Escape {
                if let Some(terminal) = session.terminal_mut().filter(|t| t.selected_text().is_some()) {
                    terminal.clear_selection();
                    return Task::none();
                }
            }
            session.key(&key, mods);
            Task::none()
        }
        Message::PasteData(text) => {
            if let (Some(session), Some(text)) = (state.active_session_mut(), text) {
                session.paste(&text);
            }
            Task::none()
        }
        Message::ImePreedit(preedit) => {
            if let Some(TabKind::Session { ui, .. }) = state.active_kind_mut() {
                ui.set_preedit(preedit);
            }
            Task::none()
        }
        Message::ImeCommit(text) => {
            if let Some(TabKind::Session { session, ui }) = state.active_kind_mut() {
                session.text(&text);
                ui.set_preedit(String::new());
            }
            Task::none()
        }
        Message::FontLoaded(_) => Task::none(),
        Message::ConnectionMessage(id, event) => {
            let Some(session) = state.session_mut(id) else { return Task::none() };
            let has_frames = matches!(event, connection::ConnectionEvent::Frames(_));
            session.handle_event(event);
            if has_frames {
                return Task::perform(
                    tokio::time::sleep(std::time::Duration::from_millis(25)),
                    |_| Message::RemoteDisplayRedrawPulse,
                );
            }
            match session.sync_deadline() {
                Some(at) => Task::perform(tokio::time::sleep_until(at.into()), move |_| {
                    Message::TerminalSyncTimeout(id)
                }),
                None => Task::none(),
            }
        }
        Message::TerminalSyncTimeout(id) => {
            if let Some(session) = state.session_mut(id) {
                session.flush_expired_sync();
            }
            Task::none()
        }
        Message::RemoteDisplayRedrawPulse => Task::none(),
        Message::Terminal(action) => {
            let Some(session) = state.active_session_mut() else { return Task::none() };
            match action {
                TerminalAction::Resize { rows, cols } => session.resize_terminal(rows, cols),
                TerminalAction::Wheel { up, row, col, mods } => session.wheel(up, row, col, mods),
                TerminalAction::Mouse { action, row, col, mods } => session.mouse(action, row, col, mods),
                TerminalAction::SelectStart { row, col, right_half } => {
                    if let Some(terminal) = session.terminal_mut() {
                        terminal.select_start(row, col, right_half);
                    }
                }
                TerminalAction::SelectUpdate { row, col, right_half } => {
                    if let Some(terminal) = session.terminal_mut() {
                        terminal.select_update(row, col, right_half);
                    }
                }
                TerminalAction::CopySelection => {
                    if let Some(text) = session.terminal().and_then(|t| t.selected_text()) {
                        return iced::clipboard::write(text);
                    }
                }
            }
            Task::none()
        }
        Message::TerminalScrollTo(offset) => {
            if let Some(terminal) = state.active_session_mut().and_then(|s| s.terminal_mut()) {
                terminal.scroll_to(offset);
            }
            Task::none()
        }
        Message::HostChanged(s) => {
            state.ssh_host = s;
            Task::none()
        }
        Message::PortChanged(s) => {
            state.ssh_port = s;
            Task::none()
        }
        Message::UserChanged(s) => {
            state.ssh_user = s;
            Task::none()
        }
        Message::PassChanged(s) => {
            state.ssh_pass = s;
            Task::none()
        }
        Message::SerialPortChanged(s) => {
            state.serial_port = s;
            Task::none()
        }
        Message::SerialBaudChanged(s) => {
            state.serial_baud = s;
            Task::none()
        }
        Message::RdpHostChanged(s) => {
            state.rdp_host = s;
            Task::none()
        }
        Message::RdpPortChanged(s) => {
            state.rdp_port = s;
            Task::none()
        }
        Message::RdpUserChanged(s) => {
            state.rdp_user = s;
            Task::none()
        }
        Message::RdpPassChanged(s) => {
            state.rdp_pass = s;
            Task::none()
        }
        Message::RdpResolutionSelected(index) => {
            state.selected_rdp_resolution_index = index;
            Task::none()
        }
        Message::VncHostChanged(s) => {
            state.vnc_host = s;
            Task::none()
        }
        Message::VncPortChanged(s) => {
            state.vnc_port = s;
            Task::none()
        }
        Message::VncPassChanged(s) => {
            state.vnc_pass = s;
            Task::none()
        }
        Message::SelectProtocol(mode) => {
            state.welcome_protocol = mode;
            state.focused_field = 0;
            let fields = state.current_field_ids();
            if let Some(first) = fields.first() {
                focus(first.clone())
            } else {
                Task::none()
            }
        }
        Message::SelectLocalShell(index) => {
            if index < state.local_shells.len() {
                state.selected_local_shell = index;
            }
            Task::none()
        }
        Message::ConnectSsh => {
            let request = ConnectRequest::Ssh {
                host: state.ssh_host.clone(),
                port: state.ssh_port.parse().unwrap_or(22),
                user: state.ssh_user.clone(),
                secrets: Secrets::password(state.ssh_pass.clone()),
            };
            start_connection(state, request)
        }
        Message::ConnectTelnet => {
            let request = ConnectRequest::Telnet {
                host: state.ssh_host.clone(),
                port: state.ssh_port.parse().unwrap_or(23), // Telnet default
            };
            start_connection(state, request)
        }
        Message::ConnectSerial => {
            let request = ConnectRequest::Serial {
                port_name: state.serial_port.clone(),
                baud: state.serial_baud.parse().unwrap_or(115200),
            };
            start_connection(state, request)
        }
        Message::ConnectLocal => {
            let shell = state
                .local_shells
                .get(state.selected_local_shell)
                .cloned()
                .unwrap_or(LocalShellOption {
                    name: "Windows PowerShell".to_string(),
                    program: "powershell.exe".to_string(),
                    args: vec!["-NoLogo".to_string(), "-NoExit".to_string()],
                });
            start_connection(state, ConnectRequest::Local(shell))
        }
        Message::ConnectRdp => {
            let (width, height) = crate::RDP_RESOLUTION_PRESETS
                .get(state.selected_rdp_resolution_index)
                .copied()
                .unwrap_or((1280, 720));
            let request = ConnectRequest::Rdp {
                host: state.rdp_host.clone(),
                port: state.rdp_port.parse().unwrap_or(3389),
                user: state.rdp_user.clone(),
                password: state.rdp_pass.clone(),
                width,
                height,
            };
            start_connection(state, request)
        }
        Message::ConnectVnc => {
            let request = ConnectRequest::Vnc {
                host: state.vnc_host.clone(),
                port: state.vnc_port.parse().unwrap_or(5900),
                password: Some(state.vnc_pass.clone()).filter(|p| !p.is_empty()),
            };
            start_connection(state, request)
        }

        Message::RemoteDisplayInput(input) => {
            let window_size = state.window_size;
            if let Some(session) = state.active_session() {
                if let Screen::Remote { display, .. } = session.screen() {
                    session.remote_input(transform_remote_mouse(input, window_size, display));
                }
            }
            Task::none()
        }
        Message::RemoteSecureAttention(active) => {
            if let Some(session) = state.active_session() {
                session.secure_attention(active);
            }
            Task::none()
        }
        Message::SyncRemoteKeyboardIndicators => {
            if let Some(session) = state.active_session() {
                session.sync_keyboard_indicators();
            }
            Task::none()
        }
        Message::WindowFocused(focused) => {
            if let Some(session) = state.active_session_mut() {
                session.set_focus(focused);
            }
            Task::none()
        }
        Message::WindowSizeChanged(w, h) => {
            state.window_size = (w, h);
            let (width, height) = remote_viewport(state.window_size);
            if let Some(session) = state.active_session_mut() {
                session.resize_viewport(width, height);
            }
            Task::none()
        }
        Message::TabPressed(shift) => {
            let fields = state.current_field_ids();
            if fields.is_empty() {
                return Task::none();
            }
            let count = fields.len();
            if shift {
                state.focused_field = if state.focused_field == 0 {
                    count - 1
                } else {
                    state.focused_field - 1
                };
            } else {
                state.focused_field = (state.focused_field + 1) % count;
            }
            focus(fields[state.focused_field].clone())
        }
        Message::WindowIdCaptured(id) => {
            if state.window_id.is_none() {
                state.window_id = Some(id);
            }
            Task::none()
        }
        Message::WindowDrag => {
            if let Some(id) = state.window_id {
                window::drag(id)
            } else {
                Task::none()
            }
        }
        Message::WindowResize(direction) => {
            state.resizing_direction = Some(direction);
            if let Some(id) = state.window_id {
                window::drag_resize(id, direction)
            } else {
                Task::none()
            }
        }
        Message::ResizeFinished => {
            state.resizing_direction = None;
            Task::none()
        }
        Message::MinimizeWindow => {
            if let Some(id) = state.window_id {
                window::minimize(id, true)
            } else {
                Task::none()
            }
        }
        Message::MaximizeWindow => {
            if let Some(id) = state.window_id {
                window::toggle_maximize(id)
            } else {
                Task::none()
            }
        }
        Message::CloseWindow => {
            if let Some(id) = state.window_id {
                window::close(id)
            } else {
                Task::none()
            }
        }
        Message::ToggleMenu(menu) => {
            if menu.is_empty() {
                state.dummy_menu_open = None;
            } else if state.dummy_menu_open == Some(menu) {
                state.dummy_menu_open = None;
            } else {
                state.dummy_menu_open = Some(menu);
            }
            Task::none()
        }
        Message::CloseMenuDeferred => Task::perform(async {}, |_| Message::CloseMenu),
        Message::CloseMenu => {
            state.dummy_menu_open = None;
            Task::none()
        }
        Message::OpenProtocolTab(mode) => {
            state.open_tab(TabKind::Welcome);
            state.welcome_protocol = mode;
            state.dummy_menu_open = None;
            Task::none()
        }
        Message::OpenSettingsTab(tab_kind) => {
            state.settings_selected_category = 0;
            state.open_tab(TabKind::Settings(tab_kind));
            state.dummy_menu_open = None;
            Task::none()
        }
        Message::SettingsCategorySelected(index) => {
            state.settings_selected_category = index;
            Task::none()
        }
        Message::ToggleSettingsCheckbox(key) => {
            state.settings.toggle(key);
            store_settings(&state.settings);
            Task::none()
        }
        Message::SettingsTextChanged(key, value) => {
            state.settings.set_text(key, value);
            store_settings(&state.settings);
            Task::none()
        }
    }
}

/// 현재 탭을 새 세션으로 바꾸고 연결을 시작합니다.
fn start_connection(state: &mut State, request: ConnectRequest) -> Task<Message> {
    let viewport = remote_viewport(state.window_size);
    let Some(tab) = state.tabs.get_mut(state.active_index) else {
        return Task::none();
    };
    let id = tab.id;
    let session = Session::new(id, &request, viewport);
    tab.kind = TabKind::Session { session, ui: TerminalUi::default() };
    Task::run(topos_protocols::connect(id, request, &state.settings, Default::default()), move |event| {
        Message::ConnectionMessage(id, event)
    })
}

const CONTENT_X: f32 = 181.0; // sidebar(180) + vr(1)
const CONTENT_Y: f32 = 66.0; // title_bar(35) + tab_bar(30) + hr(1)

/// 원격 화면을 표시할 영역의 크기입니다.
fn remote_viewport((w, h): (f32, f32)) -> (u16, u16) {
    ((w - CONTENT_X).max(200.0) as u16, (h - CONTENT_Y).max(200.0) as u16)
}

fn transform_remote_mouse(
    input: connection::RemoteInput,
    window_size: (f32, f32),
    display: &RemoteDisplayState,
) -> connection::RemoteInput {
    match input {
        connection::RemoteInput::MouseMove { x, y } => {
            let (win_w, win_h) = window_size;
            let content_w = (win_w - CONTENT_X).max(1.0);
            let content_h = (win_h - CONTENT_Y).max(1.0);

            let rel_x = (x as f32 - CONTENT_X).max(0.0);
            let rel_y = (y as f32 - CONTENT_Y).max(0.0);

            let desk_w = display.width as f32;
            let desk_h = display.height as f32;

            // Compute contain-fit offset & scale (mirrors the WGSL shader logic)
            let vp_aspect = content_w / content_h;
            let tex_aspect = desk_w / desk_h;
            let (scale_x, scale_y) = if tex_aspect > vp_aspect {
                (1.0, vp_aspect / tex_aspect)
            } else {
                (tex_aspect / vp_aspect, 1.0)
            };
            let rendered_w = content_w * scale_x;
            let rendered_h = content_h * scale_y;
            let offset_x = (content_w - rendered_w) * 0.5;
            let offset_y = (content_h - rendered_h) * 0.5;

            let remote_x = ((rel_x - offset_x) / rendered_w * desk_w).clamp(0.0, desk_w - 1.0) as u16;
            let remote_y = ((rel_y - offset_y) / rendered_h * desk_h).clamp(0.0, desk_h - 1.0) as u16;
            connection::RemoteInput::MouseMove {
                x: remote_x,
                y: remote_y,
            }
        }
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // connect를 호출하려면 runtime이 필요합니다. await가 없어 실제 접속은 하지 않습니다.
    #[tokio::test]
    async fn connecting_replaces_active_tab_and_keeps_its_id() {
        let mut state = State::default();
        state.open_tab(TabKind::Welcome);
        state.rdp_host = "host".to_string();
        state.rdp_user = "user".to_string();

        let _ = update(&mut state, Message::ConnectRdp);
        let session = state.active_session().unwrap();
        assert_eq!((session.id(), session.title()), (1, "RDP: user@host:3389"));
        assert!(session.is_rdp());

        state.open_tab(TabKind::Welcome);
        let _ = update(&mut state, Message::ConnectSerial);
        let session = state.active_session().unwrap();
        assert_eq!((session.id(), session.title()), (2, "Serial: COM1 (115200bps)"));
        assert!(session.terminal().is_some());

        let _ = update(&mut state, Message::CloseTab(1));
        assert_eq!(state.tabs.iter().map(|tab| tab.id).collect::<Vec<_>>(), [0, 2]);
        assert_eq!(state.active_index, 1);
        let _ = update(&mut state, Message::CloseTab(0));
        assert_eq!((state.active_index, state.tabs[0].id), (0, 2));
    }

    /// 화면 이벤트가 활성 세션에 전달되는지, 다른 탭의 출력이 섞이지 않는지 확인합니다.
    #[tokio::test]
    async fn terminal_events_reach_the_right_session() {
        let mut state = State::default();
        let _ = update(&mut state, Message::ConnectTelnet);
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let connected = connection::ConnectionEvent::Connected(tx);
        let _ = update(&mut state, Message::ConnectionMessage(0, connected));
        let _ = update(&mut state, Message::Terminal(TerminalAction::Resize { rows: 5, cols: 20 }));
        state.open_tab(TabKind::Welcome);
        let data = connection::ConnectionEvent::Data("한글 출력".into());
        let _ = update(&mut state, Message::ConnectionMessage(0, data));
        let _ = update(&mut state, Message::TerminalKey(Key::Enter, Default::default()));

        let text = state.tabs[0].session().unwrap().terminal().unwrap().screen_text();
        assert_eq!(text.trim_end(), "한글 출력");
        let _ = update(&mut state, Message::TabSelected(0));
        let _ = update(&mut state, Message::ImeCommit("가".to_string()));
        let mut sent = Vec::new();
        while let Ok(input) = rx.try_recv() {
            sent.push(format!("{input:?}"));
        }
        let korean = format!("Data({:?})", "가".as_bytes());
        assert_eq!(sent, ["Resize { cols: 80, rows: 24 }", "Resize { cols: 20, rows: 5 }", &korean]);
    }
}

fn store_settings(settings: &topos_core::settings::SettingsData) {
    if let Err(e) = save_settings(settings) {
        log::warn!("[SETTINGS] {e}");
    }
}
