// SPDX-License-Identifier: MIT OR Apache-2.0

//! SSH, Telnet, Serial, RDP, VNC, 로컬 셸 연결입니다. UI 라이브러리에 의존하지 않습니다.

pub mod clipboard;
pub mod local;
pub mod monitor;
pub mod rdp;
pub mod route;
pub mod serial;
pub mod sftp;
pub mod ssh;
pub mod ssh_auth;
mod task;
pub mod telnet;
pub mod trust;
pub mod tunnel;
pub mod vnc;
#[cfg(test)]
mod lifecycle_tests;
#[cfg(test)]
mod live_tests;
#[cfg(test)]
mod service_live_tests;
#[cfg(test)]
mod sftp_tests;
#[cfg(all(test, windows))]
mod ssh_auth_tests;
#[cfg(test)]
mod terminal_live_tests;

use std::time::Duration;

use futures::stream::BoxStream;
use topos_core::connection::{ConnectRequest, ConnectionEvent};
use topos_core::settings::SettingsData;

/// 연결하는 동안 화면과 주고받을 것입니다. 기본값은 묻지도 알리지도 않습니다.
#[derive(Clone, Default)]
pub struct Hooks {
    /// 서버까지 가는 길입니다. 기본값은 바로 접속합니다.
    pub route: route::Route,
    pub trust: trust::Trust,
    /// SSH에 로그인할 때 모르는 값을 물어볼 곳입니다.
    pub prompts: ssh_auth::Prompts,
    /// SSH에 로그인하면 파일과 상태 감시가 함께 쓸 연결을 보냅니다.
    pub ssh: Option<tokio::sync::mpsc::UnboundedSender<ssh::Client>>,
}

/// 연결을 시작합니다. 반환한 stream을 읽는 동안 연결이 유지됩니다.
///
/// 연결이 끝나면 `Disconnected`나 `Error`를 보내고 stream도 끝납니다. stream을 버리면 접속 중이어도 연결을 끊습니다.
///
/// RDP는 이 함수 안에서 Windows 클립보드 창을 만들므로 화면 스레드에서 호출해야 합니다.
/// 세션을 닫을 때는 같은 스레드에서 [`clipboard::remove_clipboard_for_session`]을 호출합니다.
pub fn connect(
    session_id: u64,
    request: ConnectRequest,
    settings: &SettingsData,
    hooks: Hooks,
) -> BoxStream<'static, ConnectionEvent> {
    match request {
        ConnectRequest::Ssh { host, port, user, secrets } => ssh::connect_and_subscribe(
            ssh::Login::new(host, port, user, secrets, settings),
            settings.ssh_terminal_type.clone(),
            hooks,
        ),
        ConnectRequest::Telnet { host, port } => telnet::connect_and_subscribe(host, port, hooks),
        ConnectRequest::Serial { port_name, baud } => serial::connect_and_subscribe(
            port_name,
            baud,
            settings.serial_data_bits.clone(),
            settings.serial_stop_bits.clone(),
            settings.serial_parity.clone(),
            settings.serial_hardware_flow_control,
        ),
        ConnectRequest::Local(shell) => local::spawn_local_shell(shell.program, shell.args),
        ConnectRequest::Rdp { host, port, user, password, width, height } => {
            let (cliprdr_factory, clipboard_rx) = clipboard::create_cliprdr_backend(session_id);
            rdp::connect_and_subscribe(
                host,
                port,
                user,
                password,
                width,
                height,
                cliprdr_factory,
                clipboard_rx,
                settings.rdp_nla,
                settings.rdp_enable_audio,
                settings.rdp_color_depth.parse().unwrap_or(32),
                settings.rdp_font_smoothing,
                settings.rdp_desktop_composition,
                settings.rdp_graphics_pipeline,
                hooks,
            )
        }
        ConnectRequest::Vnc { host, port, password } => vnc::connect_and_subscribe(
            host,
            port,
            password,
            settings.vnc_remote_cursor,
            settings.vnc_use_copyrect,
            settings.vnc_shared_session,
            settings.vnc_view_only,
            settings.vnc_timeout.parse().unwrap_or(10),
            vnc_tuning(settings),
            settings.auto_reconnect,
            hooks,
        ),
    }
}

fn vnc_tuning(s: &SettingsData) -> vnc::VncRuntimeTuning {
    let rects = |value: &str, default| parse_in_range(value, 4096, default);
    let events = |value: &str, default| parse_in_range(value, 8192, default);
    let budget = |value: &str| Duration::from_millis(parse_in_range(value, 100, 8) as u64);
    vnc::VncRuntimeTuning {
        rect_collapse_threshold_default: rects(&s.vnc_rect_collapse_threshold_default, 96),
        max_events_per_tick_default: events(&s.vnc_max_events_per_tick_default, 512),
        event_budget_per_tick_default: budget(&s.vnc_event_budget_ms_default),
        rect_collapse_threshold_remote_cursor: rects(&s.vnc_rect_collapse_threshold_remote_cursor, 24),
        max_events_per_tick_remote_cursor: events(&s.vnc_max_events_per_tick_remote_cursor, 384),
        event_budget_per_tick_remote_cursor: budget(&s.vnc_event_budget_ms_remote_cursor),
        rect_collapse_threshold_remote_cursor_copyrect: rects(
            &s.vnc_rect_collapse_threshold_remote_cursor_copyrect,
            24,
        ),
        max_events_per_tick_remote_cursor_copyrect: events(
            &s.vnc_max_events_per_tick_remote_cursor_copyrect,
            256,
        ),
        event_budget_per_tick_remote_cursor_copyrect: budget(
            &s.vnc_event_budget_ms_remote_cursor_copyrect,
        ),
    }
}

/// 1부터 `max`까지의 값만 받고, 그 밖의 값이나 숫자가 아닌 글은 `default`로 바꿉니다.
fn parse_in_range(value: &str, max: usize, default: usize) -> usize {
    value.trim().parse().ok().filter(|v| (1..=max).contains(v)).unwrap_or(default)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_settings_match_default_vnc_tuning() {
        let from_settings = vnc_tuning(&SettingsData::default());
        assert_eq!(format!("{from_settings:?}"), format!("{:?}", vnc::VncRuntimeTuning::default()));
    }

    #[test]
    fn out_of_range_values_fall_back_to_default() {
        assert_eq!(parse_in_range(" 100 ", 100, 8), 100);
        for value in ["", "0", "101", "-1", "abc"] {
            assert_eq!(parse_in_range(value, 100, 8), 8, "{value:?}");
        }
    }
}
