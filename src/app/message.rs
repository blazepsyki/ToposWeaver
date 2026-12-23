// SPDX-License-Identifier: MIT OR Apache-2.0

use iced::window;

use topos_core::connection;
use topos_core::settings::{SettingsTextKey, SettingsToggleKey};
use topos_terminal::input::{Key, Modifiers};

use crate::terminal::TerminalAction;

use super::model::{ProtocolMode, SettingsTabKind};

#[derive(Debug, Clone)]
pub enum Message {
    TabSelected(usize),
    CloseTab(usize),
    NewSshTab,
    /// 터미널 키와 조합 키입니다.
    TerminalKey(Key, Modifiers),
    ImePreedit(String),
    ImeCommit(String),
    FontLoaded(Result<(), iced::font::Error>),
    ConnectionMessage(u64, connection::ConnectionEvent),
    Terminal(TerminalAction),
    TerminalSyncTimeout(u64),
    TerminalScrollTo(usize),
    HostChanged(String),
    PortChanged(String),
    UserChanged(String),
    PassChanged(String),
    SerialPortChanged(String),
    SerialBaudChanged(String),
    RdpHostChanged(String),
    RdpPortChanged(String),
    RdpUserChanged(String),
    RdpPassChanged(String),
    RdpResolutionSelected(usize),
    VncHostChanged(String),
    VncPortChanged(String),
    VncPassChanged(String),
    SelectProtocol(ProtocolMode),
    SelectLocalShell(usize),
    ConnectSsh,
    ConnectTelnet,
    ConnectLocal,
    ConnectSerial,
    ConnectRdp,
    ConnectVnc,
    TabPressed(bool),
    WindowIdCaptured(window::Id),
    WindowDrag,
    WindowResize(window::Direction),
    ResizeFinished,
    MinimizeWindow,
    MaximizeWindow,
    CloseWindow,
    ToggleMenu(&'static str),
    CloseMenuDeferred,
    CloseMenu,
    OpenProtocolTab(ProtocolMode),
    PasteData(Option<String>),
    RemoteDisplayInput(connection::RemoteInput),
    RemoteSecureAttention(bool),
    SyncRemoteKeyboardIndicators,
    WindowFocused(bool),
    WindowSizeChanged(f32, f32),
    RemoteDisplayRedrawPulse,
    OpenSettingsTab(SettingsTabKind),
    SettingsCategorySelected(usize),
    ToggleSettingsCheckbox(SettingsToggleKey),
    SettingsTextChanged(SettingsTextKey, String),
}
