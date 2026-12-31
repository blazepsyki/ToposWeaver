// SPDX-License-Identifier: MIT OR Apache-2.0

//! SSH 로그인입니다. 서버가 허용하는 방식에 맞춰 개인키(agent나 파일), 서버가 묻는 질문(MFA), 비밀번호를
//! 차례로 씁니다. 모르는 값은 그 값이 필요해졌을 때 사용자에게 묻습니다.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use russh::client::{AuthResult, Handle, Handler, KeyboardInteractiveAuthResponse as Interactive};
use russh::keys::agent::AgentIdentity;
use russh::keys::agent::client::{AgentClient, AgentStream};
use russh::keys::{self, HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKey};
use russh::{MethodKind, MethodSet};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::timeout;
use topos_core::connection::Secrets;
use topos_core::vault::{Entry, Vault};

use crate::ssh::Login;
use crate::trust::ASKING;

const WRONG_PASSWORD: &str = "사용자 이름이나 비밀번호가 맞지 않습니다.";
pub(crate) const HUNG_UP: &str = "로그인하는 중에 서버가 연결을 끊었습니다. 로그인을 너무 여러 번 시도했거나 입력할 시간이 지났을 수 있습니다.";

/// 서버는 보통 여섯 번 실패하면 연결을 끊습니다. 비밀번호를 입력할 기회를 남깁니다.
const AGENT_KEYS: usize = 4;
/// agent의 잠금을 풀거나 키 사용을 허락할 시간입니다.
const AGENT_LIMIT: Duration = Duration::from_secs(120);
/// 서버가 보낸 안내 글과 질문은 이만큼만 보여 줍니다.
const SERVER_TEXT: usize = 2000;
const SERVER_FIELDS: usize = 10;

// ── 사용자에게 묻기 ─────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub label: String,
    /// 입력한 글을 가립니다.
    pub secret: bool,
}

/// 사용자에게 물을 내용입니다. `answer`를 보내지 않고 버리면 로그인을 취소합니다.
pub struct Prompt {
    /// 로그인하는 사용자와 서버입니다.
    pub account: String,
    pub text: String,
    /// 바로 앞의 시도가 실패한 이유입니다.
    pub error: Option<String>,
    /// 비어 있으면 글을 보여 주고 동의하는지만 묻습니다.
    pub fields: Vec<Field>,
    /// 답을 자격 증명 관리자에 보관할 수 있으면 값이 있고, 그 값은 보관할지의 처음 상태입니다.
    pub keep: Option<bool>,
    pub answer: oneshot::Sender<Answer>,
}

/// 비밀번호가 있으므로 `Debug`를 구현하지 않습니다.
pub struct Answer {
    /// `fields`와 같은 순서와 개수로 답합니다.
    pub values: Vec<String>,
    /// 로그인에 성공하면 답을 보관합니다.
    pub keep: bool,
}

/// 모르는 로그인 값을 찾거나 물어보는 곳입니다. 기본값은 이미 아는 값으로만 로그인합니다.
#[derive(Clone, Default)]
pub struct Prompts {
    ask: Option<mpsc::UnboundedSender<Prompt>>,
    vault: Option<Vault>,
}

impl Prompts {
    pub fn new(ask: mpsc::UnboundedSender<Prompt>, vault: Option<Vault>) -> Self {
        Self { ask: Some(ask), vault }
    }

    /// 묻지 않고 아는 값과 보관한 값만 씁니다.
    pub fn quiet(&self) -> Self {
        Self { ask: None, vault: self.vault.clone() }
    }

    pub(crate) fn saved(&self, entry: &Entry) -> Option<String> {
        self.vault.as_ref()?.get(entry)
    }

    /// 보관할 수 있으면, 앞에서 고른 값이나 전에 보관했는지를 반환합니다.
    pub(crate) fn keep(&self, entry: &Entry, chosen: Option<bool>) -> Option<bool> {
        self.vault.as_ref().map(|vault| chosen.unwrap_or_else(|| vault.get(entry).is_some()))
    }

    /// 로그인에 성공한 값을 사용자가 고른 대로 보관하거나 지웁니다.
    pub(crate) fn store(&self, entry: &Entry, value: &str, keep: Option<bool>) {
        if let (Some(vault), Some(keep)) = (&self.vault, keep) {
            vault.keep(entry, value, keep);
        }
    }

    /// 값을 묻습니다. 기다리는 동안 `asking`을 참으로 바꾸고, `gone`이 참이 되면 그만둡니다.
    pub(crate) async fn ask(
        &self,
        asking: &watch::Sender<bool>,
        prompt: Request,
        gone: impl Fn() -> bool,
    ) -> Result<Answer, String> {
        let Request { account, text, error, fields, keep } = prompt;
        let Some(ask) = &self.ask else {
            let missing = || match fields.first() {
                Some(field) => format!("로그인에 필요한 값이 없습니다: {}", field.label),
                None => "서버의 안내문에 동의해야 합니다. 세션을 직접 열어 확인하십시오.".into(),
            };
            return Err(error.unwrap_or_else(missing));
        };
        let _pause = Pause::new(asking);
        // 다른 세션의 질문이 겹치면 엉뚱한 서버의 창에 입력할 수 있으므로 하나씩 묻습니다.
        let _one_at_a_time = ASKING.lock().await;
        let (answer, mut answered) = oneshot::channel();
        let count = fields.len();
        let cancelled = || "로그인을 취소했습니다.".to_owned();
        ask.send(Prompt { account, text, error, fields, keep, answer }).map_err(|_| cancelled())?;
        loop {
            tokio::select! {
                answer = &mut answered => {
                    return answer.ok().filter(|a| a.values.len() == count).ok_or_else(cancelled);
                }
                _ = tokio::time::sleep(Duration::from_millis(500)) => {
                    if gone() {
                        return Err(HUNG_UP.into());
                    }
                }
            }
        }
    }
}

/// 물을 내용입니다. 항목의 뜻은 [`Prompt`]와 같습니다.
pub(crate) struct Request {
    pub account: String,
    pub text: String,
    pub error: Option<String>,
    pub fields: Vec<Field>,
    pub keep: Option<bool>,
}

/// 실제로 쓴 값과, 사용자가 그 값을 보관하라고 했는지입니다. 묻지 않았으면 보관한 값을 바꾸지 않습니다.
#[derive(Default)]
struct Used {
    secrets: Secrets,
    keep_password: Option<bool>,
    keep_passphrase: Option<bool>,
}

/// 제한 시간을 멈춥니다. 버리면 다시 셉니다.
pub(crate) struct Pause<'a>(&'a watch::Sender<bool>);

impl<'a> Pause<'a> {
    pub(crate) fn new(asking: &'a watch::Sender<bool>) -> Self {
        asking.send_replace(true);
        Self(asking)
    }
}

impl Drop for Pause<'_> {
    fn drop(&mut self) {
        self.0.send_replace(false);
    }
}

// ── agent ───────────────────────────────────────────────────────────────

/// 어떤 SSH agent를 쓸지입니다.
#[derive(Clone, Debug, PartialEq)]
pub enum Agent {
    Off,
    /// Windows OpenSSH 방식의 agent(Bitwarden, 1Password도 같음)와 Pageant를 찾습니다.
    Default,
    /// 지정한 named pipe만 씁니다.
    Pipe(String),
}

type AgentConnection = AgentClient<Box<dyn AgentStream + Send + Unpin>>;

impl Agent {
    #[cfg(windows)]
    async fn pipe(&self) -> Option<AgentConnection> {
        let pipe = match self {
            Self::Off => return None,
            Self::Pipe(pipe) => pipe.clone(),
            // Git Bash 등은 이 변수에 Windows 프로그램이 열 수 없는 경로를 넣습니다.
            Self::Default => std::env::var("SSH_AUTH_SOCK")
                .ok()
                .filter(|path| path.starts_with(r"\\.\pipe\"))
                .unwrap_or_else(|| r"\\.\pipe\openssh-ssh-agent".into()),
        };
        let opened = timeout(Duration::from_secs(2), AgentClient::connect_named_pipe(&pipe)).await;
        Some(opened.ok()?.ok()?.dynamic())
    }

    #[cfg(windows)]
    async fn pageant(&self) -> Option<AgentConnection> {
        // 실행 중이 아니어도 성공하며, 요청을 보내면 끊깁니다.
        let opened = if *self == Self::Default { AgentClient::connect_pageant().await.ok() } else { None };
        opened.map(AgentClient::dynamic)
    }

    #[cfg(not(windows))]
    async fn pipe(&self) -> Option<AgentConnection> {
        None
    }

    #[cfg(not(windows))]
    async fn pageant(&self) -> Option<AgentConnection> {
        None
    }

    /// 키가 있는 agent와 그 공개키입니다.
    async fn keys(&self) -> Vec<(AgentConnection, Vec<PublicKey>)> {
        let mut found = Vec::new();
        for (agent, pageant) in [(self.pipe().await, false), (self.pageant().await, true)] {
            let Some(mut agent) = agent else { continue };
            let identities = match timeout(AGENT_LIMIT, agent.request_identities()).await {
                Ok(Ok(identities)) => identities,
                // Pageant는 실행 중이 아니어도 여기까지 옵니다. 기록하면 다른 agent의 문제로 보입니다.
                Ok(Err(_)) if pageant => continue,
                Ok(Err(e)) => {
                    log::info!("[SSH] agent의 키 목록을 읽지 못했습니다: {e}");
                    continue;
                }
                Err(_) => {
                    log::warn!("[SSH] agent가 응답하지 않습니다.");
                    continue;
                }
            };
            let plain = |identity| match identity {
                AgentIdentity::PublicKey { key, .. } => Some(key),
                // 인증서는 아직 지원하지 않습니다. 같은 키가 따로 들어 있으면 그것을 씁니다.
                AgentIdentity::Certificate { .. } => None,
            };
            let keys: Vec<_> = identities.into_iter().filter_map(plain).collect();
            if !keys.is_empty() {
                found.push((agent, keys));
            }
        }
        found
    }

    /// 서버가 agent를 쓰려고 연 통로를 이 컴퓨터의 agent에 연결합니다.
    pub(crate) async fn relay(&self, mut server: impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin) {
        let agent = match self.pipe().await {
            Some(agent) => Some(agent),
            None => self.pageant().await,
        };
        if let Some(agent) = agent {
            let _ = tokio::io::copy_bidirectional(&mut server, &mut agent.into_inner()).await;
        }
    }
}

// ── 개인키 파일 ─────────────────────────────────────────────────────────

enum KeyFile {
    /// 공개키 파일입니다. 개인키는 agent에 있어야 합니다.
    Public(PublicKey),
    Open(Arc<PrivateKey>),
    /// 암호를 알아야 읽을 수 있습니다. 공개키는 암호 없이 읽을 수 있는 형식에만 있습니다.
    Locked { text: String, public: Option<PublicKey> },
}

impl KeyFile {
    fn read(path: &str) -> Result<Self, String> {
        let failed = |why: &str| format!("개인키 파일을 읽지 못했습니다. {why} ({path})");
        let size = std::fs::metadata(path).map_err(|e| failed(&e.to_string()))?.len();
        if size > 1 << 20 {
            return Err(failed("키 파일이 아닙니다."));
        }
        let text = std::fs::read_to_string(path).map_err(|e| failed(&e.to_string()))?;
        let old = text.contains("BEGIN RSA PRIVATE KEY") && text.contains("DEK-Info: AES-128-CBC,");
        if text.contains("Proc-Type: 4,ENCRYPTED") && !old {
            return Err(failed("지원하지 않는 암호화 방식입니다. 'ssh-keygen -p -f 파일'로 새 형식으로 바꾸십시오."));
        }
        let putty = text.trim_start().starts_with("PuTTY-User-Key-File-");
        let locked = text.contains("BEGIN ENCRYPTED PRIVATE KEY")
            || putty && text.lines().any(|l| l.strip_prefix("Encryption:").is_some_and(|v| v.trim() != "none"));
        if locked {
            return Ok(Self::Locked { text, public: None });
        }
        match keys::decode_secret_key(&text, None) {
            Ok(key) => Ok(Self::Open(Arc::new(key))),
            Err(keys::Error::KeyIsEncrypted) => {
                let public = PrivateKey::from_openssh(&text).ok().map(|key| key.public_key().clone());
                Ok(Self::Locked { text, public })
            }
            Err(e) => match keys::load_public_key(path) {
                Ok(key) if !text.contains("PRIVATE KEY") => Ok(Self::Public(key)),
                _ => Err(failed(&format!("지원하지 않는 형식이거나 손상된 파일입니다: {e}"))),
            },
        }
    }

    fn public(&self) -> Option<&PublicKey> {
        match self {
            Self::Public(key) => Some(key),
            Self::Open(key) => Some(key.public_key()),
            Self::Locked { public, .. } => public.as_ref(),
        }
    }
}

/// 차례로 시도할 키입니다.
enum Candidate {
    /// `agents[0]`의 키입니다. agent가 서명을 거절하면 파일을 씁니다.
    Agent(usize, PublicKey, Option<KeyFile>),
    File(KeyFile),
}

/// 서버가 키를 받아들이는지만 확인합니다. 받지 않을 키의 암호를 묻지 않으려고 씁니다.
struct Probe;

enum Probed {
    Accepted,
    Closed,
}

impl From<russh::SendError> for Probed {
    fn from(_: russh::SendError) -> Self {
        Self::Closed
    }
}

impl russh::Signer for Probe {
    type Error = Probed;

    async fn auth_sign(&mut self, _: &AgentIdentity, _: Option<HashAlg>, _: Vec<u8>) -> Result<Vec<u8>, Probed> {
        Err(Probed::Accepted)
    }
}

// ── 로그인 ──────────────────────────────────────────────────────────────

/// 시도 하나의 결과입니다.
enum Tried {
    Replied(AuthResult),
    /// 서버에 묻지 못해 다음 방법으로 넘어갑니다.
    Skipped,
}

pub(crate) struct Session<'a, H: Handler> {
    pub handle: &'a mut Handle<H>,
    pub login: &'a Login,
    /// 거쳐 온 서버들입니다. 바로 접속했으면 비어 있습니다.
    pub via: &'a str,
    pub prompts: &'a Prompts,
    /// 사용자나 agent를 기다리는 동안 참으로 바꿉니다.
    pub asking: &'a watch::Sender<bool>,
}

impl<H: Handler> Session<'_, H> {
    /// 로그인하고, 실제로 쓴 비밀번호와 개인키 암호를 `login.secrets`에 남깁니다.
    pub async fn log_in(mut self) -> Result<(), String> {
        let mut used = Used::default();
        self.authenticate(&mut used).await?;
        let Used { secrets, keep_password, keep_passphrase } = used;
        self.prompts.store(&self.account(), &secrets.password, keep_password);
        self.prompts.store(&Entry::passphrase(&self.login.key_file), &secrets.passphrase, keep_passphrase);
        self.login.secrets.set(secrets);
        Ok(())
    }

    fn account(&self) -> Entry {
        self.login.entry(self.via)
    }

    async fn authenticate(&mut self, used: &mut Used) -> Result<(), String> {
        let user = self.login.user.as_str();
        let account = self.account();
        let known = Some(self.login.secrets.get().password).filter(|p| !p.is_empty());
        let mut known = known.or_else(|| self.prompts.saved(&account));
        let mut agents = Vec::new();
        let mut candidates: Option<VecDeque<Candidate>> = None;
        // 질문 없이 거절하는 서버에서 같은 방법을 되풀이하지 않습니다.
        let mut interactive = true;
        let mut note = String::new();
        let mut error: Option<String> = None;

        let mut reply = Tried::Replied(self.handle.authenticate_none(user).await.map_err(text)?);
        let mut methods = MethodSet::empty();
        loop {
            match reply {
                Tried::Replied(AuthResult::Success) => return Ok(()),
                Tried::Replied(AuthResult::Failure { remaining_methods, partial_success }) => {
                    if remaining_methods.is_empty() {
                        // 연결이 끊겨도 빈 목록이 옵니다. 정리되기를 잠깐 기다려 구분합니다.
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        return Err(if self.handle.is_closed() { HUNG_UP.into() } else { refused(&remaining_methods) });
                    }
                    methods = remaining_methods;
                    if partial_success {
                        error = None;
                    }
                }
                Tried::Skipped if self.handle.is_closed() => return Err(HUNG_UP.into()),
                Tried::Skipped => {}
            }
            if methods.contains(&MethodKind::PublicKey) {
                if candidates.is_none() {
                    let (found, list, skipped) = self.candidates().await?;
                    if skipped > 0 {
                        note = format!(
                            "agent의 키 중 {AGENT_KEYS}개만 시도했고 {skipped}개가 남았습니다. 세션 설정의 개인키 파일에 쓸 \
                             키를 지정하면 그 키만 씁니다."
                        );
                    }
                    (agents, candidates) = (found, Some(list));
                }
                if let Some(candidate) = candidates.as_mut().and_then(VecDeque::pop_front) {
                    reply = match candidate {
                        Candidate::Agent(index, key, file) => {
                            let tried = self.agent_key(&mut agents[index], key).await?;
                            if let (Tried::Skipped, Some(file), Some(rest)) = (&tried, file, &mut candidates) {
                                rest.push_front(Candidate::File(file));
                            }
                            tried
                        }
                        Candidate::File(file) => self.key_file(file, used).await?,
                    };
                    let refused = |r: &AuthResult| matches!(r, AuthResult::Failure { partial_success: false, .. });
                    if matches!(&reply, Tried::Replied(r) if refused(r)) && !self.login.key_file.is_empty() {
                        error = Some("서버가 개인키를 받아들이지 않았습니다.".into());
                    }
                    continue;
                }
            }
            // 비밀번호와 함께 일회용 번호를 묻는 서버가 있으므로 서버의 질문을 먼저 받습니다.
            if interactive && methods.contains(&MethodKind::KeyboardInteractive) {
                (reply, interactive) = self.questions(&mut known, used, &note, &mut error).await?;
                continue;
            }
            if methods.contains(&MethodKind::Password) {
                let password = match known.take() {
                    Some(password) => password,
                    None => {
                        let keep = self.prompts.keep(&account, used.keep_password);
                        let (password, keep) = self.ask_one(&note, &error, "비밀번호", keep).await?;
                        used.keep_password = Some(keep);
                        password
                    }
                };
                let result = self.handle.authenticate_password(user, password.as_str()).await.map_err(text)?;
                match &result {
                    AuthResult::Failure { partial_success: false, .. } => error = Some(WRONG_PASSWORD.into()),
                    _ => used.secrets.password = password,
                }
                reply = Tried::Replied(result);
                continue;
            }
            return Err(error.unwrap_or_else(|| refused(&methods)));
        }
    }

    /// 시도할 키와, 너무 많아 시도하지 않을 agent 키의 수입니다.
    async fn candidates(&self) -> Result<(Vec<AgentConnection>, VecDeque<Candidate>, usize), String> {
        let path = self.login.key_file.clone();
        let file = match path.is_empty() {
            true => None,
            false => {
                let read = tokio::task::spawn_blocking(move || KeyFile::read(&path)).await;
                Some(read.map_err(text)??)
            }
        };
        // 암호 없이 읽은 키가 있으면 agent가 필요 없습니다.
        if let Some(file @ KeyFile::Open(_)) = file {
            return Ok((Vec::new(), [Candidate::File(file)].into(), 0));
        }
        let found = {
            let _pause = Pause::new(self.asking);
            self.login.agent.keys().await
        };
        let mut agents = Vec::new();
        let mut held = Vec::new();
        for (index, (agent, keys)) in found.into_iter().enumerate() {
            agents.push(agent);
            held.extend(keys.into_iter().map(|key| (index, key)));
        }
        let Some(file) = file else {
            let skipped = held.len().saturating_sub(AGENT_KEYS);
            let list = held.into_iter().take(AGENT_KEYS).map(|(index, key)| Candidate::Agent(index, key, None));
            return Ok((agents, list.collect(), skipped));
        };
        let same = |(_, key): &(usize, PublicKey)| file.public().is_some_and(|p| p.key_data() == key.key_data());
        let candidate = match (held.into_iter().find(same), file) {
            (Some((index, key)), KeyFile::Public(_)) => Candidate::Agent(index, key, None),
            (None, KeyFile::Public(_)) => {
                return Err("공개키 파일을 지정했지만 SSH agent에 짝이 되는 개인키가 없습니다.".into());
            }
            (Some((index, key)), file) => Candidate::Agent(index, key, Some(file)),
            (None, file) => Candidate::File(file),
        };
        Ok((agents, [candidate].into(), 0))
    }

    /// RSA 키로 서명할 방식입니다. 서버가 알려 주지 않으면 오래된 서버이므로 SHA-1을 씁니다.
    async fn hash_for(&self, key: &PublicKey) -> Result<Option<HashAlg>, String> {
        if !key.algorithm().is_rsa() {
            return Ok(None);
        }
        Ok(self.handle.best_supported_rsa_hash().await.map_err(text)?.flatten())
    }

    async fn agent_key(&mut self, agent: &mut AgentConnection, key: PublicKey) -> Result<Tried, String> {
        let hash = self.hash_for(&key).await?;
        let _pause = Pause::new(self.asking);
        let signed = self.handle.authenticate_publickey_with(self.login.user.as_str(), key, hash, agent);
        match timeout(AGENT_LIMIT, signed).await {
            Ok(Ok(reply)) => Ok(Tried::Replied(reply)),
            Ok(Err(e)) => {
                log::info!("[SSH] agent가 서명하지 않았습니다: {e}");
                Ok(Tried::Skipped)
            }
            Err(_) => Err("SSH agent가 2분 동안 응답하지 않아 접속을 그만두었습니다.".into()),
        }
    }

    async fn key_file(&mut self, file: KeyFile, used: &mut Used) -> Result<Tried, String> {
        let key = match file {
            KeyFile::Open(key) => key,
            KeyFile::Public(_) => return Ok(Tried::Skipped),
            KeyFile::Locked { text, public } => {
                if let Some(public) = public {
                    let hash = self.hash_for(&public).await?;
                    let user = self.login.user.as_str();
                    match self.handle.authenticate_publickey_with(user, public, hash, &mut Probe).await {
                        Ok(reply) => return Ok(Tried::Replied(reply)),
                        Err(Probed::Accepted) => {}
                        Err(Probed::Closed) => return Err(HUNG_UP.into()),
                    }
                }
                self.unlock(text, used).await?
            }
        };
        let hash = self.hash_for(key.public_key()).await?;
        let key = PrivateKeyWithHashAlg::new(key, hash);
        let reply = self.handle.authenticate_publickey(self.login.user.as_str(), key).await;
        Ok(Tried::Replied(reply.map_err(text)?))
    }

    /// 개인키 파일의 암호를 풉니다. 맞을 때까지 묻습니다.
    async fn unlock(&self, text: String, used: &mut Used) -> Result<Arc<PrivateKey>, String> {
        let entry = Entry::passphrase(&self.login.key_file);
        let known = Some(self.login.secrets.get().passphrase).filter(|p| !p.is_empty());
        let mut known = known.or_else(|| self.prompts.saved(&entry));
        let mut error = None;
        loop {
            let passphrase = match known.take() {
                Some(passphrase) => passphrase,
                None => {
                    let about = format!(
                        "개인키 파일이 암호로 잠겨 있습니다. 이 암호는 이 컴퓨터에서만 쓰고 서버에 보내지 않습니다.\n{}",
                        self.login.key_file
                    );
                    let keep = self.prompts.keep(&entry, used.keep_passphrase);
                    let (passphrase, keep) = self.ask_one(&about, &error, "개인키 암호(passphrase)", keep).await?;
                    used.keep_passphrase = Some(keep);
                    passphrase
                }
            };
            let (secret, pass) = (text.clone(), passphrase.clone());
            // 암호를 푸는 계산은 오래 걸리도록 만들어져 있습니다.
            let opened = tokio::task::spawn_blocking(move || keys::decode_secret_key(&secret, Some(&pass)));
            match opened.await.map_err(self::text)? {
                Ok(key) => {
                    used.secrets.passphrase = passphrase;
                    return Ok(Arc::new(key));
                }
                Err(e) => {
                    log::info!("[SSH] 개인키의 암호를 풀지 못했습니다: {e}");
                    error = Some("개인키 암호가 맞지 않습니다.".into());
                }
            }
        }
    }

    /// 서버가 묻는 질문에 답합니다(keyboard-interactive). 이 방법을 다시 써도 되는지를 함께 반환합니다.
    async fn questions(
        &mut self,
        known: &mut Option<String>,
        used: &mut Used,
        note: &str,
        error: &mut Option<String>,
    ) -> Result<(Tried, bool), String> {
        let mut answered = false;
        let mut password = None;
        let mut said = String::new();
        let user = self.login.user.as_str();
        let mut reply = self.handle.authenticate_keyboard_interactive_start(user, None).await.map_err(text)?;
        loop {
            let (name, instructions, prompts) = match reply {
                Interactive::Success => {
                    used.secrets.password = password.unwrap_or_default();
                    return Ok((Tried::Replied(AuthResult::Success), true));
                }
                Interactive::Failure { remaining_methods, partial_success } => {
                    if partial_success {
                        used.secrets.password = password.unwrap_or_default();
                    } else if answered {
                        let only_password = password.is_some();
                        *error = Some(if only_password { WRONG_PASSWORD } else { "입력한 값이 맞지 않습니다." }.into());
                    }
                    let failure = AuthResult::Failure { remaining_methods, partial_success };
                    return Ok((Tried::Replied(failure), answered));
                }
                Interactive::InfoRequest { name, instructions, prompts } => (name, instructions, prompts),
            };
            if prompts.len() > SERVER_FIELDS {
                return Err("서버가 너무 많은 값을 요구해 로그인을 그만두었습니다.".into());
            }
            for line in [name, instructions].iter().map(|t| clean(t)).filter(|t| !t.is_empty()) {
                said = if said.is_empty() { line } else { format!("{said}\n{line}") };
            }
            let answers = if prompts.is_empty() {
                // 안내만 보냈습니다. 다음 질문에 함께 보여 줍니다.
                Vec::new()
            } else {
                let fields: Vec<_> =
                    prompts.iter().map(|p| Field { label: clean(&p.prompt), secret: !p.echo }).collect();
                let is_password = !answered && matches!(fields.as_slice(), [field] if asks_password(field));
                let known = known.take_if(|_| is_password);
                // 물어볼 화면이 없으면 빈 답을 보내 끝내고 다른 방법으로 넘어갑니다. russh는 답을 보내기 전에는
                // 다른 방법을 시작하지 않습니다.
                let silent = known.is_none() && self.prompts.ask.is_none();
                let answers = match known {
                    Some(password) => vec![password],
                    None if silent => vec![String::new(); fields.len()],
                    None => {
                        let mut about = note.to_owned();
                        if !said.is_empty() {
                            about = format!("{about}\n서버의 안내: {said}").trim().to_owned();
                        }
                        said.clear();
                        let keep = self.prompts.keep(&self.account(), used.keep_password).filter(|_| is_password);
                        let answer = self.ask(about, error.take(), fields, keep).await?;
                        if is_password {
                            used.keep_password = Some(answer.keep);
                        }
                        answer.values
                    }
                };
                if !silent {
                    password = answers.first().filter(|_| is_password).cloned().or(password);
                    answered = true;
                }
                answers
            };
            reply = self.handle.authenticate_keyboard_interactive_respond(answers).await.map_err(text)?;
        }
    }

    /// 값 하나를 묻습니다. 그 값을 보관하라고 했는지를 함께 반환합니다.
    async fn ask_one(
        &self,
        about: &str,
        error: &Option<String>,
        label: &str,
        keep: Option<bool>,
    ) -> Result<(String, bool), String> {
        let field = Field { label: label.into(), secret: true };
        let mut answer = self.ask(about.to_owned(), error.clone(), vec![field], keep).await?;
        let value = answer.values.pop().ok_or("로그인을 취소했습니다.")?;
        Ok((value, answer.keep))
    }

    async fn ask(
        &self,
        text: String,
        error: Option<String>,
        fields: Vec<Field>,
        keep: Option<bool>,
    ) -> Result<Answer, String> {
        let Login { host, port, user, .. } = self.login;
        let account = if *port == 22 { format!("{user}@{host}") } else { format!("{user}@{host}:{port}") };
        let request = Request { account, text, error, fields, keep };
        self.prompts.ask(self.asking, request, || self.handle.is_closed()).await
    }
}

fn text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn asks_password(field: &Field) -> bool {
    let label = field.label.to_lowercase();
    field.secret && ["password", "비밀번호", "암호"].iter().any(|word| label.contains(word))
}

/// 서버가 보낸 글에서 화면을 흐트러뜨릴 수 있는 제어 문자를 빼고 길이를 제한합니다.
fn clean(text: &str) -> String {
    let keep = |c: &char| *c == '\n' || !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    text.chars().filter(keep).take(SERVER_TEXT).collect::<String>().trim().to_owned()
}

/// 쓸 수 있는 방법이 남지 않았을 때의 안내입니다.
fn refused(methods: &MethodSet) -> String {
    let only_key = !methods.is_empty() && methods.iter().all(|m| *m == MethodKind::PublicKey);
    if only_key {
        return "이 서버는 개인키 로그인만 허용합니다. 세션 설정에서 개인키 파일을 고르거나 SSH agent에 키를 추가하십시오."
            .into();
    }
    let names: Vec<String> = methods.iter().map(Into::into).collect();
    format!("로그인할 수 있는 방법이 없습니다. 서버가 허용하는 방법: {}", if names.is_empty() { "없음".into() } else { names.join(", ") })
}
