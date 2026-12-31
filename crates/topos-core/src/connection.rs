
// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::display::FrameUpdate;
use crate::local_shell::LocalShellOption;
use crate::profile::Gateway;
use std::sync::{Arc, Mutex, PoisonError};
use tokio::sync::{OwnedSemaphorePermit, mpsc};

#[derive(Debug, Clone)]
pub enum RemoteInput {
    KeyboardScancode {
        code: u8,
        extended: bool,
        down: bool,
    },
    KeyboardUnicode {
        codepoint: u16,
        down: bool,
    },
    MouseMove {
        x: u16,
        y: u16,
    },
    MouseButton {
        button: RemoteMouseButton,
        down: bool,
    },
    MouseWheel {
        delta: i16,
    },
    MouseHorizontalWheel {
        delta: i16,
    },
}

#[derive(Debug, Clone)]
pub enum RemoteMouseButton {
    Left,
    Right,
    Middle,
}

/// 메모리에만 두는 로그인 값입니다. 비어 있으면 모르는 값입니다. `Debug`와 `Serialize`를 구현하지 않습니다.
#[derive(Clone, Default, PartialEq)]
pub struct Secrets {
    pub password: String,
    /// SSH 개인키 파일의 암호입니다.
    pub passphrase: String,
}

impl Secrets {
    pub fn password(password: String) -> Self {
        Self { password, ..Self::default() }
    }
}

/// 같은 계정으로 로그인하는 곳들이 함께 쓰는 값입니다. 복제해도 같은 값을 가리키며, 로그인에 성공하면 실제로 쓴
/// 값으로 바뀝니다. 메모리에만 있습니다.
#[derive(Clone, Default)]
pub struct Known(Arc<Mutex<Secrets>>);

impl Known {
    pub fn get(&self) -> Secrets {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub fn set(&self, secrets: Secrets) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = secrets;
    }
}

impl From<Secrets> for Known {
    fn from(secrets: Secrets) -> Self {
        Self(Arc::new(Mutex::new(secrets)))
    }
}

/// 화면에서 연결을 시작할 때 넘기는 값입니다. 비밀번호가 있으므로 `Debug`를 구현하지 않습니다.
#[derive(Clone)]
pub enum ConnectRequest {
    Ssh { host: String, port: u16, user: String, secrets: Known },
    Telnet { host: String, port: u16 },
    Serial { port_name: String, baud: u32 },
    Local(LocalShellOption),
    Rdp {
        host: String,
        port: u16,
        user: String,
        password: String,
        width: u16,
        height: u16,
        /// 거칠 RD Gateway와 로그인 값입니다. 웹 로그인이면 비밀번호 자리에 받은 토큰이 있습니다.
        gateway: Option<(Gateway, Known)>,
    },
    Vnc { host: String, port: u16, password: Option<String> },
}

impl ConnectRequest {
    /// 탭에 표시할 이름입니다.
    pub fn title(&self) -> String {
        match self {
            Self::Ssh { host, user, .. } => format!("SSH: {user}@{host}"),
            Self::Telnet { host, port } => format!("Telnet: {host}:{port}"),
            Self::Serial { port_name, baud } => format!("Serial: {port_name} ({baud}bps)"),
            Self::Local(shell) => format!("Local: {}", shell.name),
            Self::Rdp { host, port, user, .. } => format!("RDP: {user}@{host}:{port}"),
            Self::Vnc { host, port, .. } => format!("VNC: {host}:{port}"),
        }
    }
}

/// `도메인\\사용자`를 나눕니다. 도메인이 없으면 앞쪽이 `None`입니다. `사용자@도메인`은 그대로 사용자 이름으로 씁니다.
pub fn split_domain(user: &str) -> (Option<&str>, &str) {
    match user.split_once('\\') {
        Some((domain, user)) if !domain.is_empty() => (Some(domain), user),
        Some((_, user)) => (None, user),
        None => (None, user),
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct KeyboardIndicators {
    pub scroll_lock: bool,
    pub num_lock: bool,
    pub caps_lock: bool,
}

/// 이 컴퓨터가 켜고 끄는 Serial 신호입니다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SerialLine {
    Dtr,
    Rts,
}

/// Serial 포트의 신호 상태입니다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SerialSignals {
    pub dtr: bool,
    /// 하드웨어 흐름 제어를 쓰면 장치가 스스로 켜고 끄므로 없습니다.
    pub rts: Option<bool>,
    /// 장비가 보내는 신호의 이름과 상태입니다. 알려 주지 않는 장치이면 없습니다.
    pub incoming: Option<[(&'static str, bool); 4]>,
}

/// 화면 갱신 하나가 차지하는 자리입니다. 화면을 그린 뒤 버리면 연결 작업이 다음 갱신을 보냅니다. 버리지 않으면 연결
/// 작업은 바뀐 영역만 기억하므로, 화면이 늦어도 갱신이 메모리에 쌓이지 않습니다.
#[derive(Clone, Default)]
pub struct Turn {
    _permit: Option<Arc<OwnedSemaphorePermit>>,
}

impl From<OwnedSemaphorePermit> for Turn {
    fn from(permit: OwnedSemaphorePermit) -> Self {
        Self { _permit: Some(Arc::new(permit)) }
    }
}

pub enum ConnectionEvent {
    Connected(mpsc::UnboundedSender<ConnectionInput>),
    Data(Vec<u8>),
    Frames(Vec<FrameUpdate>, Turn),
    /// 서버의 클립보드에 새로 들어온 글입니다. RDP는 Windows 클립보드에 직접 연결하므로 쓰지 않습니다.
    Clipboard(String),
    /// Serial 신호가 바뀌었습니다.
    Signals(SerialSignals),
    /// 끊긴 연결을 스스로 다시 맺는 중이며 안내할 글이 있습니다. 성공하면 `Connected`가 다시 옵니다.
    Reconnecting(String),
    Disconnected,
    Error(String),
}

#[derive(Debug, Clone)]
pub enum ConnectionInput {
    Data(Vec<u8>),
    Resize { cols: u16, rows: u16 },
    SyncKeyboardIndicators(KeyboardIndicators),
    ReleaseAllModifiers,
    Shutdown,
    RemoteInput(RemoteInput),
    /// 통신선을 잠시 끊긴 상태로 둡니다. Serial과 Telnet에서 씁니다.
    Break,
    SetLine(SerialLine, bool),
    /// 서버의 클립보드에 넣을 글입니다.
    Clipboard(String),
}

impl std::fmt::Debug for ConnectionEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Connected(_) => write!(f, "Connected"),
            Self::Data(d) => write!(f, "Data({} bytes)", d.len()),
            Self::Frames(frames, _) => write!(f, "Frames({})", frames.len()),
            Self::Clipboard(text) => write!(f, "Clipboard({} bytes)", text.len()),
            Self::Signals(signals) => write!(f, "{signals:?}"),
            Self::Reconnecting(text) => write!(f, "Reconnecting({text})"),
            Self::Disconnected => write!(f, "Disconnected"),
            Self::Error(e) => write!(f, "Error({})", e),
        }
    }
}

impl Clone for ConnectionEvent {
    fn clone(&self) -> Self {
        match self {
            Self::Connected(s) => Self::Connected(s.clone()),
            Self::Data(d) => Self::Data(d.clone()),
            Self::Frames(frames, turn) => Self::Frames(frames.clone(), turn.clone()),
            Self::Clipboard(text) => Self::Clipboard(text.clone()),
            Self::Signals(signals) => Self::Signals(*signals),
            Self::Reconnecting(text) => Self::Reconnecting(text.clone()),
            Self::Disconnected => Self::Disconnected,
            Self::Error(e) => Self::Error(e.clone()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::split_domain;

    #[test]
    fn domains_are_split_from_the_user() {
        assert_eq!(split_domain("CORP\\kim"), (Some("CORP"), "kim"));
        assert_eq!(split_domain("kim@corp.example"), (None, "kim@corp.example"));
        assert_eq!(split_domain("\\kim"), (None, "kim"));
        assert_eq!(split_domain("kim"), (None, "kim"));
    }
}
