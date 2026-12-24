// SPDX-License-Identifier: MIT OR Apache-2.0

use log::{info, warn};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsToggleKey {
    AutoReconnect,
    SshUseAgent,
    UseAgentForwarding,
    EchoLocally,
    HardwareFlowControl,
    LaunchInLoginMode,
    RdpNla,
    RdpEnableAudio,
    RdpFontSmoothing,
    RdpDesktopComposition,
    VncRemoteCursor,
    VncUseCopyRect,
    VncSharedSession,
    VncViewOnly,
    CompactTabStyle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTextKey {
    CommonTimeout,
    SshKeepAliveInterval,
    SshTerminalType,
    SshKeyFile,
    TelnetLineEnding,
    SerialDataBits,
    SerialStopBits,
    SerialParity,
    LocalDefaultShell,
    LocalStartupArgs,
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

    #[serde(skip_serializing_if = "is_true")]
    pub ssh_use_agent: bool,

    #[serde(skip_serializing_if = "is_false")]
    pub ssh_use_agent_forwarding: bool,

    #[serde(skip_serializing_if = "is_true")]
    pub telnet_echo_locally: bool,

    #[serde(skip_serializing_if = "is_false")]
    pub serial_hardware_flow_control: bool,

    #[serde(skip_serializing_if = "is_true")]
    pub local_launch_in_login_mode: bool,

    #[serde(skip_serializing_if = "is_true")]
    pub rdp_nla: bool,

    #[serde(skip_serializing_if = "is_true")]
    pub rdp_enable_audio: bool,

    #[serde(skip_serializing_if = "is_true")]
    pub rdp_font_smoothing: bool,

    #[serde(skip_serializing_if = "is_true")]
    pub rdp_desktop_composition: bool,

    #[serde(skip_serializing_if = "is_true")]
    pub vnc_remote_cursor: bool,

    #[serde(skip_serializing_if = "is_false")]
    pub vnc_use_copyrect: bool,

    #[serde(skip_serializing_if = "is_true")]
    pub vnc_shared_session: bool,

    #[serde(skip_serializing_if = "is_false")]
    pub vnc_view_only: bool,

    #[serde(skip_serializing_if = "is_false")]
    pub theme_compact_tab_style: bool,

    // ── Text settings ───────────────────────────────────────────────────
    #[serde(skip_serializing_if = "is_default_30")]
    pub common_timeout: String,

    #[serde(skip_serializing_if = "is_default_0")]
    pub ssh_keepalive: String,

    #[serde(skip_serializing_if = "is_default_xterm256color")]
    pub ssh_terminal_type: String,

    /// 개인키 파일의 경로입니다. 비어 있으면 agent의 키를 씁니다.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub ssh_key_file: String,

    #[serde(skip_serializing_if = "is_default_crlf")]
    pub telnet_line_ending: String,

    #[serde(skip_serializing_if = "is_default_8")]
    pub serial_data_bits: String,

    #[serde(skip_serializing_if = "is_default_1")]
    pub serial_stop_bits: String,

    #[serde(skip_serializing_if = "is_default_none_str")]
    pub serial_parity: String,

    #[serde(skip_serializing_if = "String::is_empty")]
    pub local_default_shell: String,

    #[serde(skip_serializing_if = "String::is_empty")]
    pub local_startup_args: String,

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

fn is_default_30(v: &str) -> bool { v == "30" }
fn is_default_0(v: &str) -> bool { v == "0" }
fn is_default_xterm256color(v: &str) -> bool { v == "xterm-256color" }
fn is_default_crlf(v: &str) -> bool { v == "CRLF" }
fn is_default_8(v: &str) -> bool { v == "8" }
fn is_default_1(v: &str) -> bool { v == "1" }
fn is_default_none_str(v: &str) -> bool { v == "None" }
fn is_default_32(v: &str) -> bool { v == "32" }
fn is_default_10(v: &str) -> bool { v == "10" }
fn is_default_96(v: &str) -> bool { v == "96" }
fn is_default_512(v: &str) -> bool { v == "512" }
fn is_default_24(v: &str) -> bool { v == "24" }
fn is_default_384(v: &str) -> bool { v == "384" }
fn is_default_256(v: &str) -> bool { v == "256" }

// ── Default ──────────────────────────────────────────────────────────────

impl Default for SettingsData {
    fn default() -> Self {
        Self {
            auto_reconnect: false,
            ssh_use_agent: true,
            ssh_use_agent_forwarding: false,
            telnet_echo_locally: true,
            serial_hardware_flow_control: false,
            local_launch_in_login_mode: true,
            rdp_nla: true,
            rdp_enable_audio: true,
            rdp_font_smoothing: true,
            rdp_desktop_composition: true,
            vnc_remote_cursor: true,
            vnc_use_copyrect: false,
            vnc_shared_session: true,
            vnc_view_only: false,
            theme_compact_tab_style: false,
            common_timeout: "30".to_string(),
            ssh_keepalive: "0".to_string(),
            ssh_terminal_type: "xterm-256color".to_string(),
            ssh_key_file: String::new(),
            telnet_line_ending: "CRLF".to_string(),
            serial_data_bits: "8".to_string(),
            serial_stop_bits: "1".to_string(),
            serial_parity: "None".to_string(),
            local_default_shell: String::new(),
            local_startup_args: String::new(),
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
            SettingsToggleKey::EchoLocally => self.telnet_echo_locally,
            SettingsToggleKey::HardwareFlowControl => self.serial_hardware_flow_control,
            SettingsToggleKey::LaunchInLoginMode => self.local_launch_in_login_mode,
            SettingsToggleKey::RdpNla => self.rdp_nla,
            SettingsToggleKey::RdpEnableAudio => self.rdp_enable_audio,
            SettingsToggleKey::RdpFontSmoothing => self.rdp_font_smoothing,
            SettingsToggleKey::RdpDesktopComposition => self.rdp_desktop_composition,
            SettingsToggleKey::VncRemoteCursor => self.vnc_remote_cursor,
            SettingsToggleKey::VncUseCopyRect => self.vnc_use_copyrect,
            SettingsToggleKey::VncSharedSession => self.vnc_shared_session,
            SettingsToggleKey::VncViewOnly => self.vnc_view_only,
            SettingsToggleKey::CompactTabStyle => self.theme_compact_tab_style,
        }
    }

    pub fn toggle(&mut self, key: SettingsToggleKey) {
        match key {
            SettingsToggleKey::AutoReconnect => self.auto_reconnect = !self.auto_reconnect,
            SettingsToggleKey::SshUseAgent => self.ssh_use_agent = !self.ssh_use_agent,
            SettingsToggleKey::UseAgentForwarding => self.ssh_use_agent_forwarding = !self.ssh_use_agent_forwarding,
            SettingsToggleKey::EchoLocally => self.telnet_echo_locally = !self.telnet_echo_locally,
            SettingsToggleKey::HardwareFlowControl => self.serial_hardware_flow_control = !self.serial_hardware_flow_control,
            SettingsToggleKey::LaunchInLoginMode => self.local_launch_in_login_mode = !self.local_launch_in_login_mode,
            SettingsToggleKey::RdpNla => self.rdp_nla = !self.rdp_nla,
            SettingsToggleKey::RdpEnableAudio => self.rdp_enable_audio = !self.rdp_enable_audio,
            SettingsToggleKey::RdpFontSmoothing => self.rdp_font_smoothing = !self.rdp_font_smoothing,
            SettingsToggleKey::RdpDesktopComposition => self.rdp_desktop_composition = !self.rdp_desktop_composition,
            SettingsToggleKey::VncRemoteCursor => self.vnc_remote_cursor = !self.vnc_remote_cursor,
            SettingsToggleKey::VncUseCopyRect => self.vnc_use_copyrect = !self.vnc_use_copyrect,
            SettingsToggleKey::VncSharedSession => self.vnc_shared_session = !self.vnc_shared_session,
            SettingsToggleKey::VncViewOnly => self.vnc_view_only = !self.vnc_view_only,
            SettingsToggleKey::CompactTabStyle => self.theme_compact_tab_style = !self.theme_compact_tab_style,
        }
    }

    pub fn text(&self, key: SettingsTextKey) -> &str {
        match key {
            SettingsTextKey::CommonTimeout => &self.common_timeout,
            SettingsTextKey::SshKeepAliveInterval => &self.ssh_keepalive,
            SettingsTextKey::SshTerminalType => &self.ssh_terminal_type,
            SettingsTextKey::SshKeyFile => &self.ssh_key_file,
            SettingsTextKey::TelnetLineEnding => &self.telnet_line_ending,
            SettingsTextKey::SerialDataBits => &self.serial_data_bits,
            SettingsTextKey::SerialStopBits => &self.serial_stop_bits,
            SettingsTextKey::SerialParity => &self.serial_parity,
            SettingsTextKey::LocalDefaultShell => &self.local_default_shell,
            SettingsTextKey::LocalStartupArgs => &self.local_startup_args,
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
            SettingsTextKey::CommonTimeout => self.common_timeout = value,
            SettingsTextKey::SshKeepAliveInterval => self.ssh_keepalive = value,
            SettingsTextKey::SshTerminalType => self.ssh_terminal_type = value,
            SettingsTextKey::SshKeyFile => self.ssh_key_file = value,
            SettingsTextKey::TelnetLineEnding => self.telnet_line_ending = value,
            SettingsTextKey::SerialDataBits => self.serial_data_bits = value,
            SettingsTextKey::SerialStopBits => self.serial_stop_bits = value,
            SettingsTextKey::SerialParity => self.serial_parity = value,
            SettingsTextKey::LocalDefaultShell => self.local_default_shell = value,
            SettingsTextKey::LocalStartupArgs => self.local_startup_args = value,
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
    }}

// ── File I/O ─────────────────────────────────────────────────────────────

/// Return the path to the settings JSON file (in the data directory).
pub fn settings_path() -> PathBuf {
    crate::files::data_dir().join("topos_weaver_settings.json")
}

/// Load settings from disk. Returns `SettingsData::default()` if the file
/// does not exist or cannot be parsed (logs a warning).
pub fn load_settings() -> SettingsData {
    let path = settings_path();
    load_settings_with_legacy_from(&path)
}

fn load_settings_with_legacy_from(path: &Path) -> SettingsData {
    let legacy_path = path.with_file_name("kterm_settings.json");
    if !path.exists() && legacy_path.exists() {
        return load_settings_from(&legacy_path);
    }
    load_settings_from(path)
}

fn load_settings_from(path: &Path) -> SettingsData {
    if !path.exists() {
        info!("[SETTINGS] no settings file found at {}, using defaults", path.display());
        return SettingsData::default();
    }
    match std::fs::read_to_string(path) {
        Ok(contents) => match serde_json::from_str::<SettingsData>(&contents) {
            Ok(data) => {
                info!("[SETTINGS] loaded settings from {}", path.display());
                data
            }
            Err(e) => {
                warn!("[SETTINGS] failed to parse {}: {}; using defaults", path.display(), e);
                SettingsData::default()
            }
        },
        Err(e) => {
            warn!("[SETTINGS] failed to read {}: {}; using defaults", path.display(), e);
            SettingsData::default()
        }
    }
}

/// Save settings to disk. Only fields that differ from defaults will appear in
/// the JSON output.
pub fn save_settings(data: &SettingsData) {
    save_settings_to(data, &settings_path());
}

fn save_settings_to(data: &SettingsData, path: &Path) {
    match serde_json::to_string_pretty(data) {
        Ok(json) => {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            match std::fs::write(path, &json) {
                Ok(()) => info!("[SETTINGS] saved settings to {}", path.display()),
                Err(e) => warn!("[SETTINGS] failed to write {}: {}", path.display(), e),
            }
        }
        Err(e) => warn!("[SETTINGS] failed to serialize settings: {}", e),
    }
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
        let mut data = SettingsData::default();
        data.rdp_nla = false;
        data.ssh_terminal_type = "vt100".to_string();
        let json = serde_json::to_string_pretty(&data).unwrap();
        assert!(json.contains("rdp_nla"));
        assert!(json.contains("ssh_terminal_type"));
        assert!(!json.contains("auto_reconnect"));
        assert!(!json.contains("common_timeout"));
    }

    #[test]
    fn roundtrip() {
        let mut data = SettingsData::default();
        data.vnc_view_only = true;
        data.serial_parity = "Even".to_string();
        let json = serde_json::to_string(&data).unwrap();
        let loaded: SettingsData = serde_json::from_str(&json).unwrap();
        assert!(loaded.vnc_view_only);
        assert_eq!(loaded.serial_parity, "Even");
        // Non-changed fields should still be defaults
        assert!(loaded.rdp_nla);
        assert_eq!(loaded.common_timeout, "30");
    }

    #[test]
    fn load_nonexistent_returns_default() {
        let data = load_settings_from(Path::new("__nonexistent_test_file__.json"));
        assert_eq!(data.common_timeout, "30");
    }

    #[test]
    fn renamed_settings_preserve_legacy_and_prefer_new_file() {
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "topos_weaver_settings_{}_{}",
            std::process::id(),
            timestamp
        ));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("topos_weaver_settings.json");
        let legacy_path = dir.join("kterm_settings.json");
        std::fs::write(&legacy_path, r#"{"common_timeout":"42"}"#).unwrap();

        let mut data = load_settings_with_legacy_from(&path);
        assert_eq!(data.common_timeout, "42");
        assert!(!path.exists());

        data.common_timeout = "60".to_string();
        save_settings_to(&data, &path);
        assert_eq!(load_settings_with_legacy_from(&path).common_timeout, "60");
        assert_eq!(load_settings_from(&legacy_path).common_timeout, "42");

        std::fs::write(&path, "invalid json").unwrap();
        assert_eq!(load_settings_with_legacy_from(&path).common_timeout, "30");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
