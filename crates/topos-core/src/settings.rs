// SPDX-License-Identifier: MIT OR Apache-2.0

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use crate::files;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsToggleKey {
    AutoReconnect,
    SshUseAgent,
    UseAgentForwarding,
    RdpNla,
    RdpEnableAudio,
    RdpFontSmoothing,
    RdpDesktopComposition,
    RdpGraphicsPipeline,
    RdpH264,
    VncRemoteCursor,
    VncUseCopyRect,
    VncSharedSession,
    VncViewOnly,
    VncFollowSize,
    VncClipboard,
    RemoteSystemKeys,
    TerminalRecord,
    TerminalCopy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTextKey {
    TerminalEncoding,
    SshKeepAliveInterval,
    SshTerminalType,
    SshKeyFile,
    SerialDataBits,
    SerialStopBits,
    SerialParity,
    SerialFlowControl,
    LineEnd,
    LocalEcho,
    RdpColorDepth,
    VncTimeout,
    VncRectCollapseThresholdDefault,
    VncMaxEventsPerTickDefault,
    VncEventBudgetMsDefault,
    VncRectCollapseThresholdRemoteCursor,
    VncMaxEventsPerTickRemoteCursor,
    VncEventBudgetMsRemoteCursor,
    VncRectCollapseThresholdRemoteCursorCopyRect,
    VncMaxEventsPerTickRemoteCursorCopyRect,
    VncEventBudgetMsRemoteCursorCopyRect,
}

/// Flat struct holding every persistable setting.
/// Uses `skip_serializing_if` so only values that differ from defaults appear in JSON.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SettingsData {
    // ── Bool toggles ────────────────────────────────────────────────────
    #[serde(skip_serializing_if = "is_false")]
    pub auto_reconnect: bool,

    /// Windows 키, Alt+Tab, Ctrl+Esc도 원격 화면에 보냅니다. RDP와 VNC에서 씁니다.
    #[serde(skip_serializing_if = "is_false")]
    pub remote_system_keys: bool,

    #[serde(skip_serializing_if = "is_true")]
    pub ssh_use_agent: bool,

    #[serde(skip_serializing_if = "is_false")]
    pub ssh_use_agent_forwarding: bool,

    #[serde(skip_serializing_if = "is_true")]
    pub rdp_nla: bool,

    #[serde(skip_serializing_if = "is_true")]
    pub rdp_enable_audio: bool,

    #[serde(skip_serializing_if = "is_true")]
    pub rdp_font_smoothing: bool,

    #[serde(skip_serializing_if = "is_true")]
    pub rdp_desktop_composition: bool,

    /// GFX(그래픽 파이프라인)로 화면을 받습니다.
    #[serde(skip_serializing_if = "is_true")]
    pub rdp_graphics_pipeline: bool,

    /// 그래픽 파이프라인에서 H.264로 압축한 화면도 받습니다.
    #[serde(skip_serializing_if = "is_true")]
    pub rdp_h264: bool,

    #[serde(skip_serializing_if = "is_true")]
    pub vnc_remote_cursor: bool,

    #[serde(skip_serializing_if = "is_false")]
    pub vnc_use_copyrect: bool,

    #[serde(skip_serializing_if = "is_true")]
    pub vnc_shared_session: bool,

    #[serde(skip_serializing_if = "is_false")]
    pub vnc_view_only: bool,

    /// 원격 화면의 크기를 탭 크기에 맞춥니다.
    #[serde(skip_serializing_if = "is_false")]
    pub vnc_follow_size: bool,

    /// 원격 화면을 쓰는 동안 이 컴퓨터와 서버의 클립보드 글을 맞춥니다.
    #[serde(skip_serializing_if = "is_true")]
    pub vnc_clipboard: bool,

    /// 연결하면 터미널 출력을 파일로 기록합니다.
    #[serde(skip_serializing_if = "is_false")]
    pub terminal_record: bool,

    /// 프로그램이 이 컴퓨터의 클립보드에 글을 넣을 수 있게 합니다(OSC 52).
    #[serde(skip_serializing_if = "is_false")]
    pub terminal_copy: bool,

    // ── Text settings ───────────────────────────────────────────────────
    #[serde(skip_serializing_if = "is_default_utf8")]
    pub terminal_encoding: String,

    /// 연결 유지 신호를 보내는 간격(초)입니다. 0이면 보내지 않습니다.
    #[serde(skip_serializing_if = "is_default_60")]
    pub ssh_keepalive: String,

    #[serde(skip_serializing_if = "is_default_xterm256color")]
    pub ssh_terminal_type: String,

    /// 개인키 파일의 경로입니다. 비어 있으면 agent의 키를 씁니다.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub ssh_key_file: String,

    #[serde(skip_serializing_if = "is_default_8")]
    pub serial_data_bits: String,

    #[serde(skip_serializing_if = "is_default_1")]
    pub serial_stop_bits: String,

    #[serde(skip_serializing_if = "is_default_none_str")]
    pub serial_parity: String,

    /// `None`, `Hardware`, `Software`입니다. 0.1.2까지는 하드웨어 흐름 제어만 참과 거짓으로 저장했습니다.
    #[serde(
        alias = "serial_hardware_flow_control",
        deserialize_with = "flow_control",
        skip_serializing_if = "is_default_none_str"
    )]
    pub serial_flow_control: String,

    /// Enter가 보내는 줄 끝입니다. `Auto`, `CR`, `LF`, `CRLF`이며 Telnet과 Serial에서 씁니다.
    #[serde(skip_serializing_if = "is_default_auto")]
    pub line_end: String,

    /// 입력한 글자를 이 컴퓨터에서 보여 줄지입니다. `Auto`, `On`, `Off`이며 Telnet과 Serial에서 씁니다.
    #[serde(skip_serializing_if = "is_default_auto")]
    pub local_echo: String,

    #[serde(skip_serializing_if = "is_default_32")]
    pub rdp_color_depth: String,

    #[serde(skip_serializing_if = "is_default_10")]
    pub vnc_timeout: String,

    #[serde(skip_serializing_if = "is_default_96")]
    pub vnc_rect_collapse_threshold_default: String,

    #[serde(skip_serializing_if = "is_default_512")]
    pub vnc_max_events_per_tick_default: String,

    #[serde(skip_serializing_if = "is_default_8")]
    pub vnc_event_budget_ms_default: String,

    #[serde(skip_serializing_if = "is_default_24")]
    pub vnc_rect_collapse_threshold_remote_cursor: String,

    #[serde(skip_serializing_if = "is_default_384")]
    pub vnc_max_events_per_tick_remote_cursor: String,

    #[serde(skip_serializing_if = "is_default_8")]
    pub vnc_event_budget_ms_remote_cursor: String,

    #[serde(skip_serializing_if = "is_default_24")]
    pub vnc_rect_collapse_threshold_remote_cursor_copyrect: String,

    #[serde(skip_serializing_if = "is_default_256")]
    pub vnc_max_events_per_tick_remote_cursor_copyrect: String,

    #[serde(skip_serializing_if = "is_default_8")]
    pub vnc_event_budget_ms_remote_cursor_copyrect: String,
}

// ── skip_serializing_if helpers ──────────────────────────────────────────

fn is_false(v: &bool) -> bool { !v }
fn is_true(v: &bool) -> bool { *v }

fn is_default_utf8(v: &str) -> bool { v == "UTF-8" }
fn is_default_60(v: &str) -> bool { v == "60" }
fn is_default_xterm256color(v: &str) -> bool { v == "xterm-256color" }
fn is_default_8(v: &str) -> bool { v == "8" }
fn is_default_1(v: &str) -> bool { v == "1" }
fn is_default_none_str(v: &str) -> bool { v == "None" }
fn is_default_auto(v: &str) -> bool { v == "Auto" }
fn is_default_32(v: &str) -> bool { v == "32" }
fn is_default_10(v: &str) -> bool { v == "10" }
fn is_default_96(v: &str) -> bool { v == "96" }
fn is_default_512(v: &str) -> bool { v == "512" }
fn is_default_24(v: &str) -> bool { v == "24" }
fn is_default_384(v: &str) -> bool { v == "384" }
fn is_default_256(v: &str) -> bool { v == "256" }

fn flow_control<'de, D: serde::Deserializer<'de>>(value: D) -> Result<String, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Value {
        Old(bool),
        New(String),
    }
    Ok(match Value::deserialize(value)? {
        Value::Old(on) => if on { "Hardware" } else { "None" }.into(),
        Value::New(name) => name,
    })
}

// ── Default ──────────────────────────────────────────────────────────────

impl Default for SettingsData {
    fn default() -> Self {
        Self {
            auto_reconnect: false,
            remote_system_keys: false,
            ssh_use_agent: true,
            ssh_use_agent_forwarding: false,
            rdp_nla: true,
            rdp_enable_audio: true,
            rdp_font_smoothing: true,
            rdp_desktop_composition: true,
            rdp_graphics_pipeline: true,
            rdp_h264: true,
            vnc_remote_cursor: true,
            vnc_use_copyrect: false,
            vnc_shared_session: true,
            vnc_view_only: false,
            vnc_follow_size: false,
            vnc_clipboard: true,
            terminal_record: false,
            terminal_copy: false,
            terminal_encoding: "UTF-8".to_string(),
            ssh_keepalive: "60".to_string(),
            ssh_terminal_type: "xterm-256color".to_string(),
            ssh_key_file: String::new(),
            serial_data_bits: "8".to_string(),
            serial_stop_bits: "1".to_string(),
            serial_parity: "None".to_string(),
            serial_flow_control: "None".to_string(),
            line_end: "Auto".to_string(),
            local_echo: "Auto".to_string(),
            rdp_color_depth: "32".to_string(),
            vnc_timeout: "10".to_string(),
            vnc_rect_collapse_threshold_default: "96".to_string(),
            vnc_max_events_per_tick_default: "512".to_string(),
            vnc_event_budget_ms_default: "8".to_string(),
            vnc_rect_collapse_threshold_remote_cursor: "24".to_string(),
            vnc_max_events_per_tick_remote_cursor: "384".to_string(),
            vnc_event_budget_ms_remote_cursor: "8".to_string(),
            vnc_rect_collapse_threshold_remote_cursor_copyrect: "24".to_string(),
            vnc_max_events_per_tick_remote_cursor_copyrect: "256".to_string(),
            vnc_event_budget_ms_remote_cursor_copyrect: "8".to_string(),
        }
    }
}

// ── Access by key ────────────────────────────────────────────────────────

impl SettingsData {
    pub fn toggle_value(&self, key: SettingsToggleKey) -> bool {
        match key {
            SettingsToggleKey::AutoReconnect => self.auto_reconnect,
            SettingsToggleKey::SshUseAgent => self.ssh_use_agent,
            SettingsToggleKey::UseAgentForwarding => self.ssh_use_agent_forwarding,
            SettingsToggleKey::RdpNla => self.rdp_nla,
            SettingsToggleKey::RdpEnableAudio => self.rdp_enable_audio,
            SettingsToggleKey::RdpFontSmoothing => self.rdp_font_smoothing,
            SettingsToggleKey::RdpDesktopComposition => self.rdp_desktop_composition,
            SettingsToggleKey::RdpGraphicsPipeline => self.rdp_graphics_pipeline,
            SettingsToggleKey::RdpH264 => self.rdp_h264,
            SettingsToggleKey::VncRemoteCursor => self.vnc_remote_cursor,
            SettingsToggleKey::VncUseCopyRect => self.vnc_use_copyrect,
            SettingsToggleKey::VncSharedSession => self.vnc_shared_session,
            SettingsToggleKey::VncViewOnly => self.vnc_view_only,
            SettingsToggleKey::VncFollowSize => self.vnc_follow_size,
            SettingsToggleKey::VncClipboard => self.vnc_clipboard,
            SettingsToggleKey::RemoteSystemKeys => self.remote_system_keys,
            SettingsToggleKey::TerminalRecord => self.terminal_record,
            SettingsToggleKey::TerminalCopy => self.terminal_copy,
        }
    }

    pub fn toggle(&mut self, key: SettingsToggleKey) {
        match key {
            SettingsToggleKey::AutoReconnect => self.auto_reconnect = !self.auto_reconnect,
            SettingsToggleKey::SshUseAgent => self.ssh_use_agent = !self.ssh_use_agent,
            SettingsToggleKey::UseAgentForwarding => self.ssh_use_agent_forwarding = !self.ssh_use_agent_forwarding,
            SettingsToggleKey::RdpNla => self.rdp_nla = !self.rdp_nla,
            SettingsToggleKey::RdpEnableAudio => self.rdp_enable_audio = !self.rdp_enable_audio,
            SettingsToggleKey::RdpFontSmoothing => self.rdp_font_smoothing = !self.rdp_font_smoothing,
            SettingsToggleKey::RdpDesktopComposition => self.rdp_desktop_composition = !self.rdp_desktop_composition,
            SettingsToggleKey::RdpGraphicsPipeline => self.rdp_graphics_pipeline = !self.rdp_graphics_pipeline,
            SettingsToggleKey::RdpH264 => self.rdp_h264 = !self.rdp_h264,
            SettingsToggleKey::VncRemoteCursor => self.vnc_remote_cursor = !self.vnc_remote_cursor,
            SettingsToggleKey::VncUseCopyRect => self.vnc_use_copyrect = !self.vnc_use_copyrect,
            SettingsToggleKey::VncSharedSession => self.vnc_shared_session = !self.vnc_shared_session,
            SettingsToggleKey::VncViewOnly => self.vnc_view_only = !self.vnc_view_only,
            SettingsToggleKey::VncFollowSize => self.vnc_follow_size = !self.vnc_follow_size,
            SettingsToggleKey::VncClipboard => self.vnc_clipboard = !self.vnc_clipboard,
            SettingsToggleKey::RemoteSystemKeys => self.remote_system_keys = !self.remote_system_keys,
            SettingsToggleKey::TerminalRecord => self.terminal_record = !self.terminal_record,
            SettingsToggleKey::TerminalCopy => self.terminal_copy = !self.terminal_copy,
        }
    }

    pub fn text(&self, key: SettingsTextKey) -> &str {
        match key {
            SettingsTextKey::TerminalEncoding => &self.terminal_encoding,
            SettingsTextKey::SshKeepAliveInterval => &self.ssh_keepalive,
            SettingsTextKey::SshTerminalType => &self.ssh_terminal_type,
            SettingsTextKey::SshKeyFile => &self.ssh_key_file,
            SettingsTextKey::SerialDataBits => &self.serial_data_bits,
            SettingsTextKey::SerialStopBits => &self.serial_stop_bits,
            SettingsTextKey::SerialParity => &self.serial_parity,
            SettingsTextKey::SerialFlowControl => &self.serial_flow_control,
            SettingsTextKey::LineEnd => &self.line_end,
            SettingsTextKey::LocalEcho => &self.local_echo,
            SettingsTextKey::RdpColorDepth => &self.rdp_color_depth,
            SettingsTextKey::VncTimeout => &self.vnc_timeout,
            SettingsTextKey::VncRectCollapseThresholdDefault => {
                &self.vnc_rect_collapse_threshold_default
            }
            SettingsTextKey::VncMaxEventsPerTickDefault => &self.vnc_max_events_per_tick_default,
            SettingsTextKey::VncEventBudgetMsDefault => &self.vnc_event_budget_ms_default,
            SettingsTextKey::VncRectCollapseThresholdRemoteCursor => {
                &self.vnc_rect_collapse_threshold_remote_cursor
            }
            SettingsTextKey::VncMaxEventsPerTickRemoteCursor => {
                &self.vnc_max_events_per_tick_remote_cursor
            }
            SettingsTextKey::VncEventBudgetMsRemoteCursor => &self.vnc_event_budget_ms_remote_cursor,
            SettingsTextKey::VncRectCollapseThresholdRemoteCursorCopyRect => {
                &self.vnc_rect_collapse_threshold_remote_cursor_copyrect
            }
            SettingsTextKey::VncMaxEventsPerTickRemoteCursorCopyRect => {
                &self.vnc_max_events_per_tick_remote_cursor_copyrect
            }
            SettingsTextKey::VncEventBudgetMsRemoteCursorCopyRect => {
                &self.vnc_event_budget_ms_remote_cursor_copyrect
            }
        }
    }

    pub fn set_text(&mut self, key: SettingsTextKey, value: String) {
        match key {
            SettingsTextKey::TerminalEncoding => self.terminal_encoding = value,
            SettingsTextKey::SshKeepAliveInterval => self.ssh_keepalive = value,
            SettingsTextKey::SshTerminalType => self.ssh_terminal_type = value,
            SettingsTextKey::SshKeyFile => self.ssh_key_file = value,
            SettingsTextKey::SerialDataBits => self.serial_data_bits = value,
            SettingsTextKey::SerialStopBits => self.serial_stop_bits = value,
            SettingsTextKey::SerialParity => self.serial_parity = value,
            SettingsTextKey::SerialFlowControl => self.serial_flow_control = value,
            SettingsTextKey::LineEnd => self.line_end = value,
            SettingsTextKey::LocalEcho => self.local_echo = value,
            SettingsTextKey::RdpColorDepth => self.rdp_color_depth = value,
            SettingsTextKey::VncTimeout => self.vnc_timeout = value,
            SettingsTextKey::VncRectCollapseThresholdDefault => {
                self.vnc_rect_collapse_threshold_default = value
            }
            SettingsTextKey::VncMaxEventsPerTickDefault => {
                self.vnc_max_events_per_tick_default = value
            }
            SettingsTextKey::VncEventBudgetMsDefault => self.vnc_event_budget_ms_default = value,
            SettingsTextKey::VncRectCollapseThresholdRemoteCursor => {
                self.vnc_rect_collapse_threshold_remote_cursor = value
            }
            SettingsTextKey::VncMaxEventsPerTickRemoteCursor => {
                self.vnc_max_events_per_tick_remote_cursor = value
            }
            SettingsTextKey::VncEventBudgetMsRemoteCursor => {
                self.vnc_event_budget_ms_remote_cursor = value
            }
            SettingsTextKey::VncRectCollapseThresholdRemoteCursorCopyRect => {
                self.vnc_rect_collapse_threshold_remote_cursor_copyrect = value
            }
            SettingsTextKey::VncMaxEventsPerTickRemoteCursorCopyRect => {
                self.vnc_max_events_per_tick_remote_cursor_copyrect = value
            }
            SettingsTextKey::VncEventBudgetMsRemoteCursorCopyRect => {
                self.vnc_event_budget_ms_remote_cursor_copyrect = value
            }
        }
    }
}

// ── File I/O ─────────────────────────────────────────────────────────────

/// Return the path to the settings JSON file (in the data directory).
pub fn settings_path() -> PathBuf {
    files::data_dir().join("topos_weaver_settings.json")
}

/// 전역 설정을 읽습니다. 읽지 못하면 기본값과 사용자에게 알릴 글을 반환합니다. 처리 방식은
/// [`files::load_config`]에 있습니다.
pub fn load_settings() -> (SettingsData, Option<String>) {
    load_settings_from(&settings_path())
}

fn load_settings_from(path: &Path) -> (SettingsData, Option<String>) {
    let legacy = path.with_file_name("kterm_settings.json");
    if !path.exists() && legacy.exists() {
        // 이전 이름의 파일은 읽기만 합니다.
        return match files::load_json(&legacy) {
            Ok(data) => (data, None),
            Err(e) => (SettingsData::default(), Some(format!("이전 설정 파일을 읽지 못해 기본값으로 시작합니다. {e}"))),
        };
    }
    files::load_config(path)
}

/// 전역 설정을 저장합니다. 기본값과 다른 항목만 기록합니다.
pub fn save_settings(data: &SettingsData) -> Result<(), String> {
    files::save_config(&settings_path(), data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_toggle_flips_value() {
        let mut data = SettingsData::default();
        assert!(!data.toggle_value(SettingsToggleKey::AutoReconnect));
        data.toggle(SettingsToggleKey::AutoReconnect);
        assert!(data.toggle_value(SettingsToggleKey::AutoReconnect));
    }

    #[test]
    fn default_serializes_to_empty_json() {
        let data = SettingsData::default();
        let json = serde_json::to_string(&data).unwrap();
        assert_eq!(json, "{}");
    }

    #[test]
    fn only_changed_fields_appear() {
        let data = SettingsData { rdp_nla: false, ssh_terminal_type: "vt100".to_string(), ..Default::default() };
        let json = serde_json::to_string_pretty(&data).unwrap();
        assert!(json.contains("rdp_nla"));
        assert!(json.contains("ssh_terminal_type"));
        assert!(!json.contains("auto_reconnect"));
        assert!(!json.contains("vnc_timeout"));
    }

    /// 전에는 기본값이 0이라 저장하지 않았습니다. 그때 만든 세션도 새 기본값을 씁니다.
    #[test]
    fn keepalive_is_on_unless_turned_off() {
        let old: SettingsData = serde_json::from_str("{}").unwrap();
        assert_eq!(old.ssh_keepalive, "60");
        let off = SettingsData { ssh_keepalive: "0".into(), ..Default::default() };
        let loaded: SettingsData = serde_json::from_str(&serde_json::to_string(&off).unwrap()).unwrap();
        assert_eq!(loaded.ssh_keepalive, "0");
    }

    #[test]
    fn roundtrip() {
        let data = SettingsData { vnc_view_only: true, serial_parity: "Even".to_string(), ..Default::default() };
        let json = serde_json::to_string(&data).unwrap();
        let loaded: SettingsData = serde_json::from_str(&json).unwrap();
        assert!(loaded.vnc_view_only);
        assert_eq!(loaded.serial_parity, "Even");
        // Non-changed fields should still be defaults
        assert!(loaded.rdp_nla);
        assert_eq!(loaded.vnc_timeout, "10");
    }

    #[test]
    fn hardware_flow_control_from_older_versions_is_kept() {
        let read = |json: &str| serde_json::from_str::<SettingsData>(json).unwrap().serial_flow_control;
        assert_eq!(read(r#"{"serial_hardware_flow_control":true}"#), "Hardware");
        assert_eq!(read(r#"{"serial_hardware_flow_control":false}"#), "None");
        assert_eq!(read(r#"{"serial_flow_control":"Software"}"#), "Software");
        assert_eq!(read("{}"), "None");
        let data = SettingsData { serial_flow_control: "Hardware".into(), ..Default::default() };
        assert_eq!(serde_json::to_string(&data).unwrap(), r#"{"serial_flow_control":"Hardware"}"#);
    }

    #[test]
    fn renamed_settings_preserve_legacy_and_prefer_new_file() {
        let dir = std::env::temp_dir().join(format!("topos_weaver_settings_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("topos_weaver_settings.json");
        let legacy_path = dir.join("kterm_settings.json");
        let timeout = || {
            let (data, notice) = load_settings_from(&path);
            (data.vnc_timeout, notice.is_some())
        };
        assert_eq!(timeout(), ("10".into(), false));

        std::fs::write(&legacy_path, r#"{"vnc_timeout":"42"}"#).unwrap();
        assert_eq!(timeout(), ("42".into(), false));
        assert!(!path.exists());

        let data = SettingsData { vnc_timeout: "60".into(), ..Default::default() };
        files::save_config(&path, &data).unwrap();
        assert_eq!(timeout(), ("60".into(), false));

        // 새 파일이 손상되면 기본값으로 시작하고, 다음에도 이전 파일로 돌아가지 않습니다.
        std::fs::write(&path, "invalid json").unwrap();
        assert_eq!(timeout(), ("10".into(), true));
        assert_eq!(timeout(), ("10".into(), false));
        assert_eq!(std::fs::read_to_string(&legacy_path).unwrap(), r#"{"vnc_timeout":"42"}"#);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
