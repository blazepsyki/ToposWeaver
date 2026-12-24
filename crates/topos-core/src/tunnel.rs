// SPDX-License-Identifier: MIT OR Apache-2.0

//! 저장한 SSH 터널입니다. 접속할 서버는 저장한 SSH 세션의 ID로 가리킵니다.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::files;
use crate::profile::valid_host;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TunnelKind {
    /// 이 컴퓨터의 포트를 서버를 거쳐 다른 주소에 연결합니다(ssh -L).
    Local,
    /// 서버의 포트를 이 컴퓨터를 거쳐 다른 주소에 연결합니다(ssh -R).
    Remote,
    /// 이 컴퓨터에 SOCKS5 프록시를 엽니다(ssh -D).
    Dynamic,
}

impl TunnelKind {
    pub const ALL: [Self; 3] = [Self::Local, Self::Remote, Self::Dynamic];

    pub fn label(self) -> &'static str {
        match self {
            Self::Local => "로컬 → 서버",
            Self::Remote => "서버 → 로컬",
            Self::Dynamic => "SOCKS 프록시",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tunnel {
    pub id: u64,
    pub name: String,
    /// 저장한 SSH 세션의 ID입니다.
    pub session: u64,
    pub kind: TunnelKind,
    pub listen_host: String,
    pub listen_port: u16,
    /// SOCKS 프록시에서는 쓰지 않습니다.
    #[serde(default)]
    pub target_host: String,
    #[serde(default)]
    pub target_port: u16,
    /// 앱을 시작할 때 켭니다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto_start: bool,
}

impl Tunnel {
    pub fn check(&self) -> Result<(), String> {
        if !valid_host(&self.listen_host) {
            return Err("여는 주소를 확인하십시오.".into());
        }
        if self.listen_port == 0 {
            return Err("여는 포트를 1~65535로 입력하십시오.".into());
        }
        if self.kind != TunnelKind::Dynamic {
            if !valid_host(&self.target_host) {
                return Err("연결할 주소를 확인하십시오.".into());
            }
            if self.target_port == 0 {
                return Err("연결할 포트를 1~65535로 입력하십시오.".into());
            }
        }
        Ok(())
    }

    /// 목록의 둘째 줄에 표시할 설명입니다.
    pub fn route(&self) -> String {
        let listen = format!("{}:{}", self.listen_host, self.listen_port);
        match self.kind {
            TunnelKind::Local => format!("{listen} → {}:{}", self.target_host, self.target_port),
            TunnelKind::Remote => format!("서버 {listen} → {}:{}", self.target_host, self.target_port),
            TunnelKind::Dynamic => format!("SOCKS5 {listen}"),
        }
    }

    /// 이 컴퓨터나 서버의 밖에서도 접속할 수 있는 주소인지입니다.
    pub fn is_public(&self) -> bool {
        let host = self.listen_host.as_str();
        host != "localhost" && !host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
    }
}

/// 저장한 터널 목록입니다. 파일에 쓴 뒤에 목록을 바꿉니다.
pub struct TunnelStore {
    path: PathBuf,
    list: Vec<Tunnel>,
    /// 파일을 읽지 못한 이유입니다. 이때는 원래 파일을 덮어쓰지 않도록 저장을 막습니다.
    error: Option<String>,
}

impl TunnelStore {
    pub fn default_path() -> PathBuf {
        files::data_dir().join("topos_weaver_tunnels.json")
    }

    pub fn load(path: PathBuf) -> Self {
        let (list, error) = match files::load_json(&path) {
            Ok(list) => (list, None),
            Err(e) => (Vec::new(), Some(e)),
        };
        Self { path, list, error }
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn list(&self) -> &[Tunnel] {
        &self.list
    }

    pub fn get(&self, id: u64) -> Option<&Tunnel> {
        self.list.iter().find(|t| t.id == id)
    }

    fn commit(&mut self, list: Vec<Tunnel>) -> Result<(), String> {
        if let Some(e) = &self.error {
            return Err(format!("터널 파일을 읽지 못해 저장하지 않았습니다. {e}"));
        }
        files::save_json(&self.path, &list)?;
        self.list = list;
        Ok(())
    }

    /// `id`가 0이면 새로 추가하고, 아니면 같은 ID를 바꿉니다.
    pub fn save(&mut self, mut tunnel: Tunnel) -> Result<(), String> {
        tunnel.check()?;
        let mut list = self.list.clone();
        match list.iter_mut().find(|t| t.id == tunnel.id) {
            Some(old) => *old = tunnel,
            None => {
                tunnel.id = list.iter().map(|t| t.id).max().unwrap_or(0) + 1;
                list.push(tunnel);
            }
        }
        self.commit(list)
    }

    pub fn remove(&mut self, id: u64) -> Result<(), String> {
        self.commit(self.list.iter().filter(|t| t.id != id).cloned().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tunnel() -> Tunnel {
        Tunnel {
            id: 0,
            name: "DB".into(),
            session: 3,
            kind: TunnelKind::Local,
            listen_host: "127.0.0.1".into(),
            listen_port: 15432,
            target_host: "db.internal".into(),
            target_port: 5432,
            auto_start: false,
        }
    }

    #[test]
    fn saves_and_reloads() {
        let path = std::env::temp_dir().join(format!("topos-tunnels-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut store = TunnelStore::load(path.clone());
        store.save(tunnel()).unwrap();
        store.save(Tunnel { kind: TunnelKind::Dynamic, target_port: 0, ..tunnel() }).unwrap();
        store.save(Tunnel { id: 1, listen_port: 1, auto_start: true, ..tunnel() }).unwrap();
        store.remove(2).unwrap();
        let store = TunnelStore::load(path.clone());
        assert_eq!(store.list(), [Tunnel { id: 1, listen_port: 1, auto_start: true, ..tunnel() }]);

        std::fs::write(&path, "broken").unwrap();
        let mut store = TunnelStore::load(path.clone());
        assert!(store.error().is_some() && store.save(tunnel()).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "broken");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn rejects_incomplete_values() {
        assert!(tunnel().check().is_ok());
        assert!(Tunnel { listen_port: 0, ..tunnel() }.check().is_err());
        assert!(Tunnel { target_host: String::new(), ..tunnel() }.check().is_err());
        assert!(Tunnel { kind: TunnelKind::Dynamic, target_host: String::new(), ..tunnel() }.check().is_ok());
        assert!(!tunnel().is_public() && !Tunnel { listen_host: "::1".into(), ..tunnel() }.is_public());
        assert!(Tunnel { listen_host: "0.0.0.0".into(), ..tunnel() }.is_public());
    }
}
