// SPDX-License-Identifier: MIT OR Apache-2.0

use topos_core::session::Session;

use crate::terminal::TerminalUi;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProtocolMode {
    Ssh,
    Telnet,
    Serial,
    Local,
    Rdp,
    Vnc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTabKind {
    Preferences,
    Theme,
}

pub enum TabKind {
    Welcome,
    Settings(SettingsTabKind),
    Session { session: Session, ui: TerminalUi },
}

/// 탭 하나입니다. 세션 탭의 ID는 그 세션의 ID와 같습니다.
pub struct Tab {
    pub id: u64,
    pub kind: TabKind,
}

impl Tab {
    pub fn title(&self) -> &str {
        match &self.kind {
            TabKind::Welcome => "Welcome",
            TabKind::Settings(SettingsTabKind::Preferences) => "Settings",
            TabKind::Settings(SettingsTabKind::Theme) => "Theme",
            TabKind::Session { session, .. } => session.title(),
        }
    }

    pub fn session(&self) -> Option<&Session> {
        match &self.kind {
            TabKind::Session { session, .. } => Some(session),
            _ => None,
        }
    }

    pub fn session_mut(&mut self) -> Option<&mut Session> {
        match &mut self.kind {
            TabKind::Session { session, .. } => Some(session),
            _ => None,
        }
    }
}
