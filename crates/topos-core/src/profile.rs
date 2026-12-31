// SPDX-License-Identifier: MIT OR Apache-2.0

//! 저장한 세션입니다. 비밀번호는 이 파일에 넣지 않고 [`crate::vault`]에 보관합니다.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::connection::{ConnectRequest, Known};
use crate::files;
use crate::local_shell::LocalShellOption;
use crate::settings::SettingsData;
use crate::vault::Entry;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Protocol {
    Ssh,
    Rdp,
    Vnc,
    Telnet,
    Serial,
    Local,
}

impl Protocol {
    pub const ALL: [Self; 6] = [Self::Ssh, Self::Rdp, Self::Vnc, Self::Telnet, Self::Serial, Self::Local];

    pub fn label(self) -> &'static str {
        match self {
            Self::Ssh => "SSH",
            Self::Rdp => "RDP",
            Self::Vnc => "VNC",
            Self::Telnet => "Telnet",
            Self::Serial => "Serial",
            Self::Local => "로컬",
        }
    }

    pub fn default_port(self) -> Option<u16> {
        match self {
            Self::Ssh => Some(22),
            Self::Rdp => Some(3389),
            Self::Vnc => Some(5900),
            Self::Telnet => Some(23),
            Self::Serial | Self::Local => None,
        }
    }
}

/// RDP 서버 바로 앞에서 거치는 RD Gateway입니다. 서버의 이름도 게이트웨이가 찾습니다.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Gateway {
    pub host: String,
    pub port: u16,
    #[serde(flatten)]
    pub login: GatewayLogin,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "login", rename_all = "lowercase")]
pub enum GatewayLogin {
    /// 브라우저에서 로그인하고 받은 토큰을 씁니다.
    Web,
    /// RDP 서버에 로그인하는 계정을 그대로 씁니다.
    Same,
    /// `도메인\\사용자`로 쓸 수 있습니다.
    Account { user: String },
}

impl Gateway {
    pub const PORT: u16 = 443;

    /// 기본 포트는 생략합니다.
    pub fn address(&self) -> String {
        address(&self.host, self.port, Some(Self::PORT))
    }

    /// `route`를 거쳐 이 게이트웨이까지 거치는 곳을 모두 적은 이름입니다. `route`는 비어 있을 수 있습니다.
    pub fn after(&self, route: &str) -> String {
        let label = format!("{}:{}", self.host.to_lowercase(), self.port);
        if route.is_empty() { label } else { format!("{route} > {label}") }
    }

    /// 브라우저에서 로그인하고 `host:port`에 접속할 파일을 받는 주소입니다. rdpgw가 쓰는 형식입니다.
    pub fn sign_in_url(&self, host: &str, port: u16) -> String {
        let server: String = address(host, port, None)
            .bytes()
            .map(|b| match b {
                b if b.is_ascii_alphanumeric() || b"-._~:".contains(&b) => char::from(b).to_string(),
                b => format!("%{b:02X}"),
            })
            .collect();
        format!("https://{}/connect?host={server}", self.address())
    }

    /// 게이트웨이에만 쓰는 비밀번호를 보관할 이름입니다. `route`는 게이트웨이까지 거치는 곳입니다.
    pub fn entry(&self, route: &str) -> Option<Entry> {
        match &self.login {
            GatewayLogin::Account { user } => Some(Entry::password("rdgw", user, &self.host, self.port).via(route)),
            _ => None,
        }
    }
}

/// `default`와 같은 포트는 생략합니다.
fn address(host: &str, port: u16, default: Option<u16>) -> String {
    let host = if host.contains(':') { format!("[{host}]") } else { host.to_owned() };
    if Some(port) == default { host } else { format!("{host}:{port}") }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "protocol", rename_all = "lowercase")]
pub enum Target {
    Ssh { host: String, port: u16, user: String },
    Rdp {
        host: String,
        port: u16,
        user: String,
        width: u16,
        height: u16,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gateway: Option<Gateway>,
    },
    Vnc { host: String, port: u16 },
    Telnet { host: String, port: u16 },
    Serial { port_name: String, baud: u32 },
    Local { program: String, args: Vec<String> },
}

impl Target {
    pub fn protocol(&self) -> Protocol {
        match self {
            Self::Ssh { .. } => Protocol::Ssh,
            Self::Rdp { .. } => Protocol::Rdp,
            Self::Vnc { .. } => Protocol::Vnc,
            Self::Telnet { .. } => Protocol::Telnet,
            Self::Serial { .. } => Protocol::Serial,
            Self::Local { .. } => Protocol::Local,
        }
    }

    /// 목록의 둘째 줄에 표시할 주소입니다. 기본 포트는 생략합니다.
    pub fn address(&self) -> String {
        let default_port = self.protocol().default_port();
        let at = |user: &str, host: &str, port: u16| {
            let user = if user.is_empty() { String::new() } else { format!("{user}@") };
            format!("{user}{}", address(host, port, default_port))
        };
        match self {
            Self::Ssh { host, port, user } | Self::Rdp { host, port, user, .. } => at(user, host, *port),
            Self::Vnc { host, port } | Self::Telnet { host, port } => at("", host, *port),
            Self::Serial { port_name, baud } => format!("{port_name} · {baud}bps"),
            Self::Local { program, .. } => {
                program.rsplit(['\\', '/']).next().unwrap_or(program).to_owned()
            }
        }
    }

    /// 주소 입력란의 글을 연결 대상으로 바꿉니다.
    ///
    /// `rdp://user@host:3390`처럼 앞에 프로토콜을 쓸 수 있고, 없으면 `default`를 씁니다. `COM3`과
    /// `COM3:115200`은 Serial입니다.
    pub fn parse(text: &str, default: Protocol) -> Result<Self, String> {
        let text = text.trim();
        let (protocol, rest) = match text.split_once("://") {
            Some((scheme, rest)) => {
                let named = |p: &&Protocol| **p != Protocol::Local && p.label().eq_ignore_ascii_case(scheme);
                let found = Protocol::ALL.iter().find(named);
                (*found.ok_or_else(|| format!("'{scheme}'은(는) 지원하지 않는 프로토콜입니다."))?, rest)
            }
            None if is_com_port(text) => (Protocol::Serial, text),
            None => (default, text),
        };
        let rest = rest.trim_end_matches('/');
        if protocol == Protocol::Serial {
            let (name, baud) = rest.split_once(':').unwrap_or((rest, "115200"));
            let baud = baud.parse().map_err(|_| format!("'{baud}'은(는) 통신 속도가 아닙니다."))?;
            if name.is_empty() {
                return Err("포트 이름을 입력하십시오.".into());
            }
            return Ok(Self::Serial { port_name: name.into(), baud });
        }
        let (user, address) = rest.rsplit_once('@').unwrap_or(("", rest));
        let (host, port) = split_port(address)?;
        if !valid_host(host) {
            return Err("주소를 확인하십시오.".into());
        }
        let port = port.or(protocol.default_port()).ok_or("포트를 입력하십시오.")?;
        let (host, user) = (host.to_owned(), user.to_owned());
        match protocol {
            Protocol::Ssh => Ok(Self::Ssh { host, port, user }),
            Protocol::Rdp => Ok(Self::Rdp { host, port, user, width: 0, height: 0, gateway: None }),
            Protocol::Vnc => Ok(Self::Vnc { host, port }),
            Protocol::Telnet => Ok(Self::Telnet { host, port }),
            Protocol::Serial | Protocol::Local => Err("주소로 열 수 없는 프로토콜입니다.".into()),
        }
    }

    /// 연결 전에 로그인 정보를 받아야 하는지입니다. SSH는 사용자 이름만 있으면 됩니다. 나머지는 연결한 뒤에
    /// 서버가 요구할 때 묻습니다.
    pub fn needs_login(&self) -> bool {
        match self {
            Self::Ssh { user, .. } => user.is_empty(),
            Self::Rdp { .. } | Self::Vnc { .. } => true,
            _ => false,
        }
    }

    pub fn user(&self) -> Option<&str> {
        match self {
            Self::Ssh { user, .. } | Self::Rdp { user, .. } => Some(user),
            _ => None,
        }
    }

    pub fn set_user(&mut self, value: String) {
        if let Self::Ssh { user, .. } | Self::Rdp { user, .. } = self {
            *user = value;
        }
    }

    pub fn gateway(&self) -> Option<&Gateway> {
        match self {
            Self::Rdp { gateway, .. } => gateway.as_ref(),
            _ => None,
        }
    }

    /// 연결하기 전에 브라우저에서 로그인해야 하는지입니다.
    pub fn needs_web_login(&self) -> bool {
        self.gateway().is_some_and(|g| g.login == GatewayLogin::Web)
    }

    /// 서버까지 거치는 곳을 모두 적은 이름입니다. `route`는 연결 경로의 이름이며, 바로 접속하면 비어 있습니다.
    pub fn path(&self, route: &str) -> String {
        self.gateway().map_or_else(|| route.to_owned(), |gateway| gateway.after(route))
    }

    /// 원격 화면의 크기를 탭 크기에 맞출지입니다.
    pub fn follows_size(&self, options: &SettingsData) -> bool {
        match self {
            Self::Rdp { width, height, .. } => *width == 0 || *height == 0,
            Self::Vnc { .. } => options.vnc_follow_size,
            _ => false,
        }
    }

    /// 비밀번호를 보관할 이름입니다. 비밀번호를 쓰지 않는 연결에는 없습니다.
    pub fn password_entry(&self) -> Option<Entry> {
        match self {
            Self::Ssh { host, port, user } => Some(Entry::password("ssh", user, host, *port)),
            Self::Rdp { host, port, user, .. } => Some(Entry::password("rdp", user, host, *port)),
            Self::Vnc { host, port } => Some(Entry::password("vnc", "", host, *port)),
            _ => None,
        }
    }

    /// `viewport`는 RDP 화면 크기를 정하지 않았을 때 쓸 패널 크기입니다. `gate`는 RD Gateway에 로그인할 값입니다.
    pub fn request(&self, secrets: Known, gate: Known, viewport: (u16, u16)) -> ConnectRequest {
        let password = secrets.get().password;
        match self.clone() {
            Self::Ssh { host, port, user } => ConnectRequest::Ssh { host, port, user, secrets },
            Self::Rdp { host, port, user, width, height, gateway } => {
                let (width, height) = if width == 0 || height == 0 { viewport } else { (width, height) };
                // RDP의 화면 폭은 짝수여야 합니다.
                let (width, height) = (width.clamp(200, 8192) & !1, height.clamp(200, 8192));
                let gateway = gateway.map(|gateway| (gateway, gate));
                ConnectRequest::Rdp { host, port, user, password, width, height, gateway }
            }
            Self::Vnc { host, port } => {
                ConnectRequest::Vnc { host, port, password: Some(password).filter(|p| !p.is_empty()) }
            }
            Self::Telnet { host, port } => ConnectRequest::Telnet { host, port },
            Self::Serial { port_name, baud } => ConnectRequest::Serial { port_name, baud },
            Self::Local { program, args } => {
                ConnectRequest::Local(LocalShellOption { name: self.address(), program, args })
            }
        }
    }
}

fn is_com_port(text: &str) -> bool {
    let name = text.split(':').next().unwrap_or_default();
    name.get(..3).is_some_and(|p| p.eq_ignore_ascii_case("com"))
        && name.len() > 3
        && name[3..].bytes().all(|b| b.is_ascii_digit())
}

/// 이름이나 IP 주소로 쓸 수 있는지 확인합니다. 콜론은 IPv6 주소에만 허용합니다.
pub fn valid_host(host: &str) -> bool {
    let address = host.split('%').next().unwrap_or(host);
    !host.is_empty()
        && !host.contains(|c: char| c.is_whitespace() || "/@".contains(c))
        && (!host.contains(':') || address.parse::<std::net::Ipv6Addr>().is_ok())
}

pub(crate) fn split_port(address: &str) -> Result<(&str, Option<u16>), String> {
    let (host, port) = if let Some(rest) = address.strip_prefix('[') {
        let (host, port) = rest.split_once(']').ok_or("IPv6 주소의 ']'가 없습니다.")?;
        (host, port.strip_prefix(':'))
    } else {
        match address.split_once(':') {
            // 콜론이 여러 개면 포트가 없는 IPv6 주소입니다.
            Some((host, port)) if !port.contains(':') => (host, Some(port)),
            _ => (address, None),
        }
    };
    let parse = |p: &str| p.parse().ok().filter(|p| *p != 0).ok_or(format!("'{p}'은(는) 포트 번호가 아닙니다."));
    Ok((host, port.map(parse).transpose()?))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProxyKind {
    Socks5,
    Http,
}

impl ProxyKind {
    pub const ALL: [Self; 2] = [Self::Socks5, Self::Http];

    pub fn label(self) -> &'static str {
        match self {
            Self::Socks5 => "SOCKS5",
            Self::Http => "HTTP",
        }
    }

    /// 비밀번호를 보관할 때 쓰는 이름입니다.
    pub fn scheme(self) -> &'static str {
        match self {
            Self::Socks5 => "socks5",
            Self::Http => "http",
        }
    }
}

/// 서버까지 가는 길입니다.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Via {
    #[default]
    Direct,
    /// 저장한 SSH 세션의 서버를 거칩니다. 그 세션도 다른 곳을 거칠 수 있습니다.
    Session { id: u64 },
    Proxy {
        proxy: ProxyKind,
        host: String,
        port: u16,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        user: String,
    },
}

impl Via {
    fn is_direct(&self) -> bool {
        *self == Self::Direct
    }
}

/// [`ProfileStore::steps`]가 찾은, 거치는 곳 하나입니다.
#[derive(Clone, Debug)]
pub enum Step {
    Session(Box<Profile>),
    Proxy { proxy: ProxyKind, host: String, port: u16, user: String },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Profile {
    pub id: u64,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub folder: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub favorite: bool,
    /// 마지막으로 연결한 시각(Unix 초)입니다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used: Option<i64>,
    #[serde(flatten)]
    pub target: Target,
    #[serde(default, skip_serializing_if = "Via::is_direct")]
    pub via: Via,
    /// 이 세션에만 적용하는 연결 설정입니다.
    #[serde(default)]
    pub options: SettingsData,
}

impl Profile {
    /// 이름, 주소, 폴더, 태그에서 찾습니다. 띄어쓴 낱말이 모두 있어야 합니다.
    pub fn matches(&self, query: &str) -> bool {
        let text = [&self.name, &self.target.address(), &self.folder, self.target.protocol().label(), &self.tags.join(" ")]
            .join(" ")
            .to_lowercase();
        query.to_lowercase().split_whitespace().all(|word| text.contains(word))
    }
}

const VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct File {
    version: u32,
    sessions: Vec<Profile>,
}

impl File {
    fn read(path: &Path) -> Result<Self, String> {
        let file = files::load_json::<Self>(path)?;
        if file.version > VERSION {
            return Err(format!("{}: 더 새로운 버전에서 저장한 파일입니다.", path.display()));
        }
        Ok(file)
    }
}

impl Default for File {
    fn default() -> Self {
        Self { version: VERSION, sessions: Vec::new() }
    }
}

/// 저장한 세션 목록입니다. 바꾸는 함수는 파일에 쓴 뒤에 목록을 바꿉니다.
pub struct ProfileStore {
    path: PathBuf,
    list: Vec<Profile>,
    /// 파일을 읽지 못한 이유입니다. 이때는 원래 파일을 덮어쓰지 않도록 저장을 막습니다.
    error: Option<String>,
}

impl ProfileStore {
    pub fn default_path() -> PathBuf {
        files::data_dir().join("topos_weaver_sessions.json")
    }

    pub fn load(path: PathBuf) -> Self {
        let (list, error) = match File::read(&path) {
            Ok(file) => (file.sessions, None),
            Err(e) => {
                log::error!("[SESSIONS] {e}");
                (Vec::new(), Some(e))
            }
        };
        Self { path, list, error }
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn list(&self) -> &[Profile] {
        &self.list
    }

    pub fn get(&self, id: u64) -> Option<&Profile> {
        self.list.iter().find(|p| p.id == id)
    }

    /// `via`로 갈 때 거치는 곳을 이 컴퓨터에서 가까운 순서로 반환합니다. 세션이 없거나 서로를 가리키면 오류입니다.
    pub fn steps(&self, via: &Via) -> Result<Vec<Step>, String> {
        const LIMIT: usize = 8;
        let mut steps = Vec::new();
        let mut via = via.clone();
        loop {
            via = match via {
                Via::Direct => break,
                Via::Proxy { proxy, host, port, user } => {
                    steps.push(Step::Proxy { proxy, host, port, user });
                    break;
                }
                Via::Session { id } => {
                    let session = self.get(id).ok_or("경유할 세션이 없습니다. 세션 편집의 연결 경로에서 다시 고르십시오.")?;
                    let name = &session.name;
                    match &session.target {
                        Target::Ssh { user, .. } if user.is_empty() => {
                            return Err(format!("경유할 세션 '{name}'에 사용자 이름이 없습니다. 그 세션을 편집해 입력하십시오."));
                        }
                        Target::Ssh { .. } => {}
                        _ => return Err(format!("경유할 세션 '{name}'은(는) SSH 세션이 아닙니다.")),
                    }
                    steps.push(Step::Session(Box::new(session.clone())));
                    session.via.clone()
                }
            };
            if steps.len() > LIMIT {
                return Err("경유할 세션이 서로를 가리키거나 너무 많습니다. 세션 편집의 연결 경로를 확인하십시오.".into());
            }
        }
        steps.reverse();
        Ok(steps)
    }

    fn commit(&mut self, list: Vec<Profile>) -> Result<(), String> {
        if let Some(e) = &self.error {
            return Err(format!("세션 파일을 읽지 못해 저장하지 않았습니다. {e}"));
        }
        let file = File { version: VERSION, sessions: list };
        files::save_json(&self.path, &file)?;
        self.list = file.sessions;
        Ok(())
    }

    fn next_id(list: &[Profile]) -> u64 {
        list.iter().map(|p| p.id).max().unwrap_or(0) + 1
    }

    /// `id`가 0이면 새로 추가하고, 아니면 같은 ID를 바꿉니다. 저장한 ID를 반환합니다.
    pub fn save(&mut self, mut profile: Profile) -> Result<u64, String> {
        let mut list = self.list.clone();
        match list.iter_mut().find(|p| p.id == profile.id) {
            Some(old) => *old = profile.clone(),
            None => {
                profile.id = Self::next_id(&list);
                list.push(profile.clone());
            }
        }
        self.commit(list)?;
        Ok(profile.id)
    }

    /// 모든 세션을 다른 컴퓨터로 옮길 파일에 씁니다. 비밀번호와 최근 접속 시각은 넣지 않습니다.
    pub fn export(&self, path: &Path) -> Result<(), String> {
        let sessions = self.list.iter().cloned().map(|p| Profile { last_used: None, ..p }).collect();
        files::save_json(path, &File { version: VERSION, sessions })
    }

    /// [`ProfileStore::export`]로 만든 파일을 읽습니다.
    pub fn read_exported(path: &Path) -> Result<Vec<Profile>, String> {
        Ok(File::read(path)?.sessions)
    }

    /// 여러 세션을 한 번에 추가합니다. 폴더, 이름, 주소가 모두 같은 세션은 건너뜁니다.
    /// 추가한 개수를 반환합니다. 경유할 세션의 번호는 이 목록의 번호로 바꿉니다.
    pub fn import(&mut self, profiles: Vec<Profile>) -> Result<usize, String> {
        let mut list = self.list.clone();
        let mut moved = std::collections::BTreeMap::new();
        for mut profile in profiles {
            let same = |p: &&Profile| p.folder == profile.folder && p.name == profile.name && p.target == profile.target;
            let old = profile.id;
            let id = list.iter().find(same).map(|p| p.id).unwrap_or_else(|| {
                profile.id = Self::next_id(&list);
                let id = profile.id;
                list.push(profile);
                id
            });
            moved.insert(old, id);
        }
        for profile in &mut list[self.list.len()..] {
            if let Via::Session { id } = &mut profile.via {
                // 0번 세션은 없으므로 접속할 때 다시 고르라고 알립니다.
                *id = moved.get(id).copied().unwrap_or(0);
            }
        }
        let added = list.len() - self.list.len();
        if added > 0 {
            self.commit(list)?;
        }
        Ok(added)
    }

    pub fn update(&mut self, id: u64, change: impl FnOnce(&mut Profile)) -> Result<(), String> {
        let mut list = self.list.clone();
        if let Some(profile) = list.iter_mut().find(|p| p.id == id) {
            change(profile);
            self.commit(list)?;
        }
        Ok(())
    }

    pub fn remove(&mut self, id: u64) -> Result<(), String> {
        let list = self.list.iter().filter(|p| p.id != id).cloned().collect();
        self.commit(list)
    }

    /// 폴더 이름을 가나다순으로 반환합니다. 폴더가 없는 세션의 빈 이름은 넣지 않습니다.
    pub fn folders(&self) -> Vec<String> {
        let mut folders: Vec<_> = self.list.iter().map(|p| p.folder.clone()).filter(|f| !f.is_empty()).collect();
        folders.sort();
        folders.dedup();
        folders
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ssh(host: &str, port: u16, user: &str) -> Target {
        Target::Ssh { host: host.into(), port, user: user.into() }
    }

    fn profile(name: &str, target: Target) -> Profile {
        Profile {
            id: 0,
            name: name.into(),
            folder: String::new(),
            tags: vec![],
            favorite: false,
            last_used: None,
            target,
            via: Via::Direct,
            options: SettingsData::default(),
        }
    }

    fn temp_file(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("topos_profile_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("sessions.json")
    }

    #[test]
    fn addresses_parse_and_print() {
        let parse = |s: &str| Target::parse(s, Protocol::Ssh);
        assert_eq!(parse("root@10.0.0.1"), Ok(ssh("10.0.0.1", 22, "root")));
        assert_eq!(parse(" host:2222 "), Ok(ssh("host", 2222, "")));
        assert_eq!(parse("a@b@host"), Ok(ssh("host", 22, "a@b")));
        assert_eq!(parse("fe80::1"), Ok(ssh("fe80::1", 22, "")));
        assert_eq!(parse("me@[fe80::1]:2222"), Ok(ssh("fe80::1", 2222, "me")));
        assert_eq!(parse("vnc://pc/"), Ok(Target::Vnc { host: "pc".into(), port: 5900 }));
        assert_eq!(parse("com3"), Ok(Target::Serial { port_name: "com3".into(), baud: 115200 }));
        assert_eq!(parse("COM12:9600"), Ok(Target::Serial { port_name: "COM12".into(), baud: 9600 }));
        assert_eq!(parse("company"), Ok(ssh("company", 22, "")));
        assert_eq!(parse("한글서버"), Ok(ssh("한글서버", 22, "")));
        assert_eq!(
            Target::parse("me@pc", Protocol::Rdp),
            Ok(Target::Rdp { host: "pc".into(), port: 3389, user: "me".into(), width: 0, height: 0, gateway: None })
        );
        for bad in ["", "host:", "1.1.1.1:2.2.2.2:22", "host:0", "host:99999", "ftp://host", "local://x", "a b", "user@", "[::1"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        for text in ["root@10.0.0.1", "host:2222", "me@[fe80::1]:2222"] {
            assert_eq!(parse(text).unwrap().address(), text);
        }
    }

    #[test]
    fn rdp_request_uses_the_panel_size_unless_fixed() {
        let size = |width, height| {
            let target = Target::Rdp { host: "h".into(), port: 3389, user: "u".into(), width, height, gateway: None };
            match target.request(Known::default(), Known::default(), (1279, 100)) {
                ConnectRequest::Rdp { width, height, .. } => (width, height),
                _ => unreachable!(),
            }
        };
        assert_eq!(size(0, 0), (1278, 200));
        assert_eq!(size(1920, 1080), (1920, 1080));
    }

    #[test]
    fn store_saves_updates_and_removes() {
        let path = temp_file("store");
        let mut store = ProfileStore::load(path.clone());
        let id = store.save(profile("웹", ssh("web", 22, "root"))).unwrap();
        let other = store.save(profile("DB", ssh("db", 22, "root"))).unwrap();
        assert_ne!(id, other);
        store.update(id, |p| {
            p.favorite = true;
            p.folder = "운영".into();
            p.options.ssh_keepalive = "30".into();
        })
        .unwrap();
        store.remove(other).unwrap();

        let loaded = ProfileStore::load(path.clone());
        assert_eq!(loaded.list().len(), 1);
        let p = loaded.get(id).unwrap();
        assert!(p.favorite && p.matches("운영 WEB ssh") && !p.matches("web 없음"));
        assert_eq!((p.options.ssh_keepalive.as_str(), loaded.folders()), ("30", vec!["운영".to_owned()]));
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn steps_follow_gateways_and_reject_loops() {
        let path = temp_file("steps");
        let mut store = ProfileStore::load(path.clone());
        let proxy = Via::Proxy { proxy: ProxyKind::Http, host: "proxy".into(), port: 8080, user: String::new() };
        let mut save = |name, target, via| store.save(Profile { via, ..profile(name, target) }).unwrap();
        let outer = save("바깥", ssh("outer", 22, "a"), proxy);
        let inner = save("안쪽", ssh("inner", 22, "b"), Via::Session { id: outer });
        let nobody = save("이름 없음", ssh("x", 22, ""), Via::Direct);
        let vnc = save("화면", Target::Vnc { host: "v".into(), port: 5900 }, Via::Session { id: inner });
        let hosts = |store: &ProfileStore, via| {
            let host = |step: &Step| match step {
                Step::Session(p) => p.target.address(),
                Step::Proxy { host, .. } => host.clone(),
            };
            store.steps(&via).map(|steps| steps.iter().map(host).collect::<Vec<_>>())
        };
        let loaded = ProfileStore::load(path.clone());
        assert_eq!(hosts(&loaded, loaded.get(vnc).unwrap().via.clone()).unwrap(), ["proxy", "a@outer", "b@inner"]);
        assert_eq!(hosts(&loaded, Via::Direct).unwrap(), [""; 0]);
        assert!(hosts(&loaded, Via::Session { id: nobody }).unwrap_err().contains("사용자 이름"));
        assert!(hosts(&loaded, Via::Session { id: vnc }).unwrap_err().contains("SSH 세션이 아닙니다"));
        assert!(hosts(&loaded, Via::Session { id: 99 }).unwrap_err().contains("없습니다"));

        // 다른 목록으로 옮겨도 같은 세션을 가리킵니다.
        let moved = path.with_file_name("moved.json");
        store.export(&moved).unwrap();
        let mut other = ProfileStore::load(path.with_file_name("other.json"));
        other.save(profile("먼저 있던 세션", ssh("first", 22, ""))).unwrap();
        other.import(ProfileStore::read_exported(&moved).unwrap()).unwrap();
        let vnc = other.list().iter().find(|p| p.name == "화면").unwrap().via.clone();
        assert_eq!(hosts(&other, vnc).unwrap(), ["proxy", "a@outer", "b@inner"]);

        store.update(outer, |p| p.via = Via::Session { id: inner }).unwrap();
        assert!(hosts(&store, Via::Session { id: inner }).unwrap_err().contains("서로를 가리키거나"));
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn gateways_are_saved_and_change_the_path() {
        let rdp = |gateway| Target::Rdp { host: "PC".into(), port: 3389, user: "me".into(), width: 0, height: 0, gateway };
        let gate = |port, login| Gateway { host: "GW.example.test".into(), port, login };
        // 게이트웨이가 없던 때에 저장한 세션입니다.
        let old = r#"{"protocol":"rdp","host":"PC","port":3389,"user":"me","width":0,"height":0}"#;
        assert_eq!(serde_json::from_str::<Target>(old).unwrap(), rdp(None));
        assert_eq!(serde_json::to_string(&rdp(None)).unwrap(), old);
        for login in [GatewayLogin::Web, GatewayLogin::Same, GatewayLogin::Account { user: r"dom\me".into() }] {
            let target = rdp(Some(gate(443, login)));
            let text = serde_json::to_string(&target).unwrap();
            assert_eq!(serde_json::from_str::<Target>(&text).unwrap(), target, "{text}");
        }
        assert_eq!((rdp(None).path(""), rdp(None).path("a:22")), (String::new(), "a:22".into()));
        let target = rdp(Some(gate(8443, GatewayLogin::Web)));
        assert_eq!(target.path(""), "gw.example.test:8443");
        assert_eq!(target.path("a:22"), "a:22 > gw.example.test:8443");
        assert_eq!(gate(443, GatewayLogin::Web).sign_in_url("PC", 3390), "https://GW.example.test/connect?host=PC:3390");
        let url = gate(8443, GatewayLogin::Web).sign_in_url("::1", 3389);
        assert_eq!(url, "https://GW.example.test:8443/connect?host=%5B::1%5D:3389");
    }

    #[test]
    fn unreadable_file_is_never_overwritten() {
        let path = temp_file("broken");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        for text in ["{ 잘린 파일", r#"{"version":99,"sessions":[]}"#] {
            std::fs::write(&path, text).unwrap();
            let mut store = ProfileStore::load(path.clone());
            assert!(store.error().is_some());
            assert!(store.save(profile("x", ssh("x", 22, ""))).is_err());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        }
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn import_skips_sessions_that_already_exist() {
        let path = temp_file("import");
        let mut store = ProfileStore::load(path.clone());
        let list = vec![profile("a", ssh("a", 22, "")), profile("b", ssh("b", 22, "")), profile("a", ssh("a", 22, ""))];
        assert_eq!(store.import(list.clone()), Ok(2));
        assert_eq!(store.import(list), Ok(0));

        // 내보낸 파일을 다른 목록에 넣으면 그대로 옮겨집니다.
        store.update(1, |p| (p.last_used, p.folder) = (Some(1), "운영".into())).unwrap();
        let moved = path.with_file_name("moved.json");
        store.export(&moved).unwrap();
        let mut other = ProfileStore::load(path.with_file_name("other.json"));
        assert_eq!(other.import(ProfileStore::read_exported(&moved).unwrap()), Ok(2));
        assert_eq!((other.list()[0].last_used, other.folders()), (None, vec!["운영".to_owned()]));
        assert_eq!(other.list()[1].target, ssh("b", 22, ""));
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}
