// SPDX-License-Identifier: MIT OR Apache-2.0

//! SSH 서버 키와 RDP, RD Gateway 인증서를 확인합니다. 처음 보는 서버와 지문이 바뀐 서버는 사용자에게 묻고,
//! 허락한 지문을 자료 폴더에 저장합니다.

use std::collections::BTreeMap;
use std::path::PathBuf;

use tokio::sync::{Mutex, mpsc, oneshot};
use topos_core::files;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Ssh,
    Rdp,
    /// Windows가 믿는 인증서면 묻지 않습니다.
    Gateway,
}

impl Kind {
    fn scheme(self) -> &'static str {
        match self {
            Self::Ssh => "ssh",
            Self::Rdp => "rdp",
            Self::Gateway => "rdgw",
        }
    }
}

/// 사용자에게 물을 내용입니다. `answer`를 보내지 않고 버리면 거절로 처리합니다.
#[derive(Debug)]
pub struct Question {
    pub kind: Kind,
    pub host: String,
    pub port: u16,
    /// 거쳐 온 서버들입니다. 바로 접속했으면 비어 있습니다.
    pub via: String,
    pub fingerprint: String,
    /// 전에 저장한 지문과 다르면 전에 저장한 값입니다.
    pub previous: Option<String>,
    pub answer: oneshot::Sender<bool>,
}

/// 다른 곳(`~/.ssh/known_hosts`)에 있는 기록과 비교한 결과입니다.
pub enum Recorded {
    None,
    Same,
    Different(String),
}

#[derive(Clone)]
pub struct Trust {
    file: PathBuf,
    via: String,
    /// 없으면 묻지 않습니다. 이때 처음 보는 서버는 허용하고, 지문이 바뀐 서버는 거절합니다.
    ask: Option<mpsc::UnboundedSender<Question>>,
}

/// 한 번에 하나만 묻습니다. 같은 서버에 동시에 연결해도 한 번만 묻게 됩니다. 로그인 값을 물을 때도 함께 씁니다.
pub(crate) static ASKING: Mutex<()> = Mutex::const_new(());

impl Default for Trust {
    fn default() -> Self {
        Self::new(None)
    }
}

impl Trust {
    pub fn new(ask: Option<mpsc::UnboundedSender<Question>>) -> Self {
        Self::with_file(files::data_dir().join("topos_weaver_trusted.json"), ask)
    }

    pub fn with_file(file: PathBuf, ask: Option<mpsc::UnboundedSender<Question>>) -> Self {
        Self { file, via: String::new(), ask }
    }

    /// 다른 서버를 거쳐 접속할 때 씁니다. 사설 주소는 거치는 곳에 따라 다른 서버를 가리키므로 따로 기록합니다.
    pub fn via(&self, via: &str) -> Self {
        Self { via: via.to_owned(), ..self.clone() }
    }

    /// 묻지 않고, 물어야 하는 서버를 거절합니다. 사용자가 지켜보지 않을 때 씁니다.
    pub fn quiet(&self) -> Self {
        let (nobody, _) = mpsc::unbounded_channel();
        Self { ask: Some(nobody), ..self.clone() }
    }

    fn key(&self, kind: Kind, host: &str, port: u16) -> String {
        let via = if self.via.is_empty() { String::new() } else { format!(" via {}", self.via) };
        format!("{}://{}:{port}{via}", kind.scheme(), host.to_lowercase())
    }

    fn load(&self) -> Result<BTreeMap<String, String>, String> {
        files::load_json(&self.file)
    }

    /// 저장해 둔 지문입니다.
    pub fn saved(&self, kind: Kind, host: &str, port: u16) -> Option<String> {
        self.load().ok()?.remove(&self.key(kind, host, port))
    }

    pub async fn check(
        &self,
        kind: Kind,
        host: &str,
        port: u16,
        fingerprint: String,
        recorded: Recorded,
    ) -> Result<(), String> {
        let key = self.key(kind, host, port);
        if self.load()?.get(&key) == Some(&fingerprint) {
            return Ok(());
        }
        let _one_at_a_time = ASKING.lock().await;
        // 기다리는 동안 다른 연결이 저장했을 수 있습니다.
        let previous = match (self.load()?.remove(&key), recorded) {
            (Some(saved), _) if saved == fingerprint => return Ok(()),
            (Some(saved), _) => Some(saved),
            (None, Recorded::Same) => return Ok(()),
            (None, Recorded::Different(previous)) => Some(previous),
            (None, Recorded::None) => None,
        };
        let Some(ask) = &self.ask else {
            return match previous {
                Some(_) => Err("서버의 지문이 전과 달라 연결하지 않았습니다.".into()),
                None => Ok(()),
            };
        };
        let (answer, answered) = oneshot::channel();
        let (host, via, shown) = (host.to_owned(), self.via.clone(), fingerprint.clone());
        let question = Question { kind, host, port, via, fingerprint: shown, previous, answer };
        if ask.send(question).is_err() {
            return Err("서버의 지문을 확인해야 합니다. 세션을 직접 열어 확인하십시오.".into());
        }
        if !answered.await.unwrap_or(false) {
            return Err("서버를 신뢰하지 않아 연결하지 않았습니다.".into());
        }
        let mut saved = self.load()?;
        saved.insert(key, fingerprint);
        files::save_json(&self.file, &saved)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("topos-trust-{}-{name}.json", std::process::id()));
        let _ = std::fs::remove_file(&path);
        path
    }

    async fn check(trust: &Trust, fingerprint: &str) -> Result<(), String> {
        trust.check(Kind::Ssh, "Host", 22, fingerprint.into(), Recorded::None).await
    }

    #[tokio::test]
    async fn asks_once_and_again_when_the_fingerprint_changes() {
        let path = temp("ask");
        let (tx, mut rx) = mpsc::unbounded_channel::<Question>();
        let trust = Trust::with_file(path.clone(), Some(tx));
        let asked = tokio::spawn(async move {
            let mut previous = Vec::new();
            while let Some(q) = rx.recv().await {
                previous.push(q.previous);
                let _ = q.answer.send(q.fingerprint != "evil");
            }
            previous
        });
        // 같은 서버에 동시에 연결해도 한 번만 묻습니다.
        let (a, b) = tokio::join!(check(&trust, "one"), check(&trust, "one"));
        assert!(a.is_ok() && b.is_ok());
        assert!(check(&trust, "evil").await.is_err());
        assert_eq!(trust.saved(Kind::Ssh, "host", 22).as_deref(), Some("one"));
        assert!(check(&trust, "two").await.is_ok());
        // 다른 서버를 거치면 주소가 같아도 처음 보는 서버입니다.
        let inner = trust.via("gw:22");
        assert!(check(&inner, "inner").await.is_ok());
        assert_eq!(trust.saved(Kind::Ssh, "host", 22).as_deref(), Some("two"));
        assert_eq!(inner.saved(Kind::Ssh, "host", 22).as_deref(), Some("inner"));
        drop((trust, inner));
        assert_eq!(asked.await.unwrap(), [None, Some("one".to_owned()), Some("one".to_owned()), None]);
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn without_a_screen_only_changed_servers_are_refused() {
        let path = temp("quiet");
        std::fs::write(&path, r#"{"ssh://host:22":"one"}"#).unwrap();
        let trust = Trust::with_file(path.clone(), None);
        assert!(check(&trust, "one").await.is_ok());
        assert!(check(&trust, "two").await.is_err());
        assert!(trust.check(Kind::Rdp, "host", 22, "two".into(), Recorded::None).await.is_ok());
        let different = Recorded::Different("known_hosts".into());
        assert!(trust.check(Kind::Ssh, "other", 22, "x".into(), different).await.is_err());
        // 지켜보는 사람이 없으면 처음 보는 서버도 거절합니다.
        assert!(check(&trust.quiet(), "one").await.is_ok());
        assert!(trust.quiet().check(Kind::Ssh, "new", 22, "x".into(), Recorded::None).await.is_err());
        // 읽을 수 없는 파일은 처음 보는 서버로 넘기지 않습니다.
        std::fs::write(&path, "broken").unwrap();
        assert!(check(&trust, "one").await.is_err());
        let _ = std::fs::remove_file(path);
    }
}
