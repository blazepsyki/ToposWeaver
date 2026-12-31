// SPDX-License-Identifier: MIT OR Apache-2.0

//! 개인키, agent, MFA 로그인을 이 시험 안에서 띄운 SSH 서버와 agent로 확인합니다.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::StreamExt;
use russh::keys::agent::client::AgentClient;
use russh::keys::agent::server::{Agent as AgentPolicy, MessageType};
use russh::keys::ssh_key::LineEnding;
use russh::keys::{self, Algorithm, PrivateKey, PublicKey};
use russh::server::{self, Auth, ChannelOpenHandle, Msg, Response, Session, VerifiedPublicKey};
use russh::{Channel, ChannelId, MethodKind, MethodSet};
use tokio::net::TcpListener;
use tokio::net::windows::named_pipe::ServerOptions;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use topos_core::connection::{ConnectRequest, ConnectionEvent, Known, Secrets};
use topos_core::profile::ProxyKind;
use topos_core::settings::SettingsData;
use topos_core::vault::{Entry, Vault};

use crate::Hooks;
use crate::route::{Hop, Proxy, Route};
use crate::ssh::{Client, LOST, Login, SILENT, connect_and_subscribe};
use crate::ssh_auth::{Agent, Answer, Prompts};
use crate::trust::{Kind, Question, Trust};

const PASSWORD: &str = "맞는 비밀번호";
const CODE: &str = "123456";
const LIMIT: Duration = Duration::from_secs(20);

use MethodKind::{KeyboardInteractive, Password, PublicKey as Key};

// ── 서버 ────────────────────────────────────────────────────────────────

#[derive(Clone, Default)]
struct Server {
    key: Option<PublicKey>,
    /// 모두 통과해야 하는 방법입니다. 비어 있으면 `any` 중 하나만 통과하면 됩니다.
    all: Vec<MethodKind>,
    any: Vec<MethodKind>,
    /// keyboard-interactive에서 한 번에 하나씩 묻는 질문과 답입니다.
    questions: Vec<(&'static str, &'static str)>,
    passed: usize,
    asked: usize,
    /// 서버가 겪은 일입니다.
    seen: Arc<Mutex<Vec<String>>>,
}

impl Server {
    fn judge(&mut self, method: MethodKind, right: bool) -> Auth {
        self.seen.lock().unwrap().push(format!("{} {right}", <&str>::from(&method)));
        if self.all.is_empty() {
            // 정하지 않으면 russh가 한 번 실패한 방법을 목록에서 뺍니다. OpenSSH는 빼지 않습니다.
            let again = Some(self.any.as_slice().into());
            let rejected = Auth::Reject { proceed_with_methods: again, partial_success: false };
            return if right && self.any.contains(&method) { Auth::Accept } else { rejected };
        }
        let right = right && self.all[self.passed] == method;
        self.passed += usize::from(right);
        match self.all.get(self.passed) {
            None => Auth::Accept,
            Some(next) => {
                let next = MethodSet::from([*next].as_slice());
                Auth::Reject { proceed_with_methods: Some(next), partial_success: right }
            }
        }
    }

    fn question(&self) -> Auth {
        let prompts = vec![(self.questions[self.asked].0.into(), false)];
        Auth::Partial { name: "".into(), instructions: "앱을 확인하십시오.\x1b[31m".into(), prompts: prompts.into() }
    }

    /// 접속을 계속 받으며, 접속할 포트를 반환합니다.
    async fn start(self) -> u16 {
        let methods = if self.all.is_empty() { self.any.as_slice() } else { &self.all[..1] };
        let config = Arc::new(server::Config {
            methods: methods.into(),
            auth_rejection_time: Duration::ZERO,
            keys: vec![new_key()],
            ..Default::default()
        });
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let (config, server) = (config.clone(), self.clone());
                tokio::spawn(async move {
                    let seen = server.seen.clone();
                    if let Ok(session) = server::run_stream(config, tcp, server).await {
                        let _ = session.await;
                    }
                    seen.lock().unwrap().push("끝".into());
                });
            }
        });
        port
    }
}

impl server::Handler for Server {
    type Error = russh::Error;

    async fn auth_password(&mut self, _: &str, password: &str) -> Result<Auth, russh::Error> {
        Ok(self.judge(Password, password == PASSWORD))
    }

    async fn auth_publickey_offered(&mut self, _: &str, offer: server::PublicKeyOffer<'_>) -> Result<Auth, russh::Error> {
        let known = self.key.as_ref().is_some_and(|k| k.key_data() == offer.public_key.key_data());
        Ok(if known { Auth::Accept } else { self.judge(Key, false) })
    }

    async fn auth_publickey(&mut self, _: &str, key: VerifiedPublicKey<'_>) -> Result<Auth, russh::Error> {
        self.seen.lock().unwrap().push(key.algorithm.to_string());
        Ok(self.judge(Key, true))
    }

    async fn auth_keyboard_interactive<'a>(
        &'a mut self,
        _: &str,
        _: &str,
        response: Option<Response<'a>>,
    ) -> Result<Auth, russh::Error> {
        let Some(mut response) = response else {
            self.asked = 0;
            return Ok(if self.questions.is_empty() { self.judge(KeyboardInteractive, false) } else { self.question() });
        };
        let right = response.next().is_some_and(|r| r == self.questions[self.asked].1.as_bytes());
        self.asked += 1;
        Ok(match right && self.asked < self.questions.len() {
            true => self.question(),
            false => self.judge(KeyboardInteractive, right),
        })
    }

    async fn channel_open_session(
        &mut self,
        _: Channel<Msg>,
        reply: ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), russh::Error> {
        reply.accept().await;
        Ok(())
    }

    async fn channel_open_direct_tcpip(
        &mut self,
        channel: Channel<Msg>,
        host: &str,
        port: u32,
        _: &str,
        _: u32,
        reply: ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), russh::Error> {
        self.seen.lock().unwrap().push("경유".into());
        let target = (host.to_owned(), port as u16);
        tokio::spawn(async move {
            match TcpStream::connect(target).await {
                Err(_) => reply.reject(russh::ChannelOpenFailure::ConnectFailed).await,
                Ok(mut tcp) => {
                    reply.accept().await;
                    let _ = tokio::io::copy_bidirectional(&mut channel.into_stream(), &mut tcp).await;
                }
            }
        });
        Ok(())
    }

    async fn agent_request(&mut self, _: ChannelId, _: &mut Session) -> Result<bool, russh::Error> {
        self.seen.lock().unwrap().push("agent 전달 요청".into());
        Ok(true)
    }

    /// 전달 요청이 없었어도 agent를 쓰려고 시도합니다.
    async fn shell_request(&mut self, _: ChannelId, session: &mut Session) -> Result<(), russh::Error> {
        let (handle, seen) = (session.handle(), self.seen.clone());
        tokio::spawn(async move {
            let result = match handle.channel_open_agent().await {
                Err(_) => "agent 거절".to_owned(),
                Ok(channel) => {
                    let mut agent = AgentClient::connect(channel.into_stream());
                    format!("agent 키 {}개", agent.request_identities().await.map_or(0, |keys| keys.len()))
                }
            };
            seen.lock().unwrap().push(result);
        });
        Ok(())
    }
}

// ── agent ───────────────────────────────────────────────────────────────

/// `signs`가 거짓이면 목록만 알려 주고 서명은 거절합니다.
#[derive(Clone)]
struct Policy {
    signs: bool,
}

impl AgentPolicy for Policy {
    async fn confirm_request(&self, message: MessageType) -> bool {
        self.signs || !matches!(message, MessageType::Sign)
    }
}

fn unique() -> u32 {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

pub(crate) async fn agent(signs: bool, keys: &[&PrivateKey]) -> Agent {
    let pipe = format!(r"\\.\pipe\topos-test-agent-{}-{}", std::process::id(), unique());
    let open = move |pipe: &str, first| ServerOptions::new().first_pipe_instance(first).create(pipe);
    let first = open(&pipe, true).unwrap();
    let listener = futures::stream::unfold((first, pipe.clone()), move |(server, pipe)| async move {
        server.connect().await.ok()?;
        let next = open(&pipe, false).ok()?;
        Some((Ok(server), (next, pipe)))
    });
    tokio::spawn(keys::agent::server::serve(Box::pin(listener), Policy { signs }));
    let mut client = AgentClient::connect_named_pipe(&pipe).await.unwrap();
    for key in keys {
        client.add_identity(key, &[]).await.unwrap();
    }
    Agent::Pipe(pipe)
}

// ── 클라이언트 ──────────────────────────────────────────────────────────

pub(crate) fn new_key() -> PrivateKey {
    PrivateKey::random(&mut keys::key::safe_rng(), Algorithm::Ed25519).unwrap()
}

/// 시험이 끝나면 지우는 키 파일입니다.
pub(crate) struct File(PathBuf);

impl File {
    pub(crate) fn new(text: &str) -> Self {
        let path = std::env::temp_dir().join(format!("topos-test-key-{}-{}", std::process::id(), unique()));
        std::fs::write(&path, text).unwrap();
        Self(path)
    }

    fn locked(key: &PrivateKey, passphrase: &str) -> Self {
        let locked = key.encrypt(&mut keys::key::safe_rng(), passphrase).unwrap();
        Self::new(&locked.to_openssh(LineEnding::CRLF).unwrap())
    }

    pub(crate) fn path(&self) -> String {
        self.0.to_str().unwrap().to_owned()
    }
}

impl Drop for File {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn login(port: u16) -> Login {
    let secrets = Known::default();
    let mut login = Login::new("127.0.0.1".into(), port, "me".into(), secrets, &SettingsData::default());
    login.agent = Agent::Off;
    login
}

fn trust() -> Trust {
    Trust::with_file(std::env::temp_dir().join("topos-auth-tests-no-such-file.json"), None)
}

/// 물을 때마다 `answers`를 차례로 답하고, 다 쓰면 취소합니다. 받은 질문을 `질문 | 오류`로 적어 반환합니다.
pub(crate) fn answering(answers: &'static [&'static str]) -> (Prompts, JoinHandle<Vec<String>>) {
    answering_with(answers, None)
}

/// 물어본 값을 `vault`에 보관할 수 있으면 보관합니다.
fn answering_with(answers: &'static [&'static str], vault: Option<Vault>) -> (Prompts, JoinHandle<Vec<String>>) {
    let (ask, mut asked) = mpsc::unbounded_channel::<crate::ssh_auth::Prompt>();
    let answering = tokio::spawn(async move {
        let (mut seen, mut answers) = (Vec::new(), answers.iter());
        while let Some(prompt) = asked.recv().await {
            assert!(prompt.account.contains("@127.0.0.1:"));
            assert!(prompt.fields.iter().all(|f| f.secret) && !prompt.text.contains('\x1b'));
            seen.push(format!("{} | {}", prompt.fields[0].label, prompt.error.unwrap_or_default()));
            if let Some(answer) = answers.next() {
                let _ = prompt.answer.send(Answer { values: vec![answer.to_string()], keep: prompt.keep.is_some() });
            }
        }
        seen
    });
    (Prompts::new(ask, vault), answering)
}

/// 접속 결과와 사용자가 받은 질문입니다.
async fn connect(login: Login, answers: &'static [&'static str]) -> (Result<Client, String>, Vec<String>) {
    connect_with(login, answers, None).await
}

async fn connect_with(
    login: Login,
    answers: &'static [&'static str],
    vault: Option<Vault>,
) -> (Result<Client, String>, Vec<String>) {
    connect_through(login, Route::default(), trust(), answers, vault).await
}

async fn connect_through(
    login: Login,
    route: Route,
    trust: Trust,
    answers: &'static [&'static str],
    vault: Option<Vault>,
) -> (Result<Client, String>, Vec<String>) {
    let (prompts, asked) = answering_with(answers, vault);
    let result = tokio::time::timeout(LIMIT, Client::connect(login, route, trust, prompts)).await.expect("끝나지 않음");
    (result, asked.await.unwrap())
}

const ASK_KEY: &str = "개인키 암호(passphrase)";

#[tokio::test]
async fn locked_key_file_asks_until_the_passphrase_is_right() {
    let key = new_key();
    let file = File::locked(&key, "열쇠");
    let port = Server { key: Some(key.public_key().clone()), any: vec![Key], ..Default::default() }.start().await;
    let login = Login { key_file: file.path(), ..login(port) };

    let (client, asked) = connect(login.clone(), &["틀림", "열쇠"]).await;
    assert!(client.is_ok());
    assert_eq!(asked, [format!("{ASK_KEY} | "), format!("{ASK_KEY} | 개인키 암호가 맞지 않습니다.")]);
    // 한 번 쓴 암호는 다시 묻지 않습니다.
    let (again, asked) = connect(login.clone(), &[]).await;
    assert!(again.is_ok() && asked.is_empty(), "{asked:?}");
    // 답하지 않고 닫으면 취소합니다.
    let (cancelled, _) = connect(Login { secrets: Known::default(), ..login }, &[]).await;
    assert_eq!(cancelled.err().unwrap(), "로그인을 취소했습니다.");
}

#[tokio::test]
async fn every_supported_key_format_works() {
    let rng = &mut keys::key::safe_rng();
    let rsa = PrivateKey::random(rng, Algorithm::Rsa { hash: None }).unwrap();
    let ecdsa = PrivateKey::random(rng, Algorithm::Ecdsa { curve: keys::EcdsaCurve::NistP256 }).unwrap();
    let pem = |key: &PrivateKey| key.to_openssh(LineEnding::LF).unwrap().to_string();
    let (mut pkcs8, mut locked) = (Vec::new(), Vec::new());
    keys::encode_pkcs8_pem(&rsa, &mut pkcs8).unwrap();
    keys::encode_pkcs8_pem_encrypted(&rsa, "열쇠".as_bytes(), 1000, &mut locked).unwrap();
    let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap();
    let cases = [
        (&rsa, pem(&rsa), "rsa-sha2-512"),
        (&ecdsa, pem(&ecdsa), "ecdsa-sha2-nistp256"),
        (&rsa, text(pkcs8), "rsa-sha2-512"),
        (&rsa, text(locked), "rsa-sha2-512"),
    ];
    for (i, (key, text, algorithm)) in cases.into_iter().enumerate() {
        let server = Server { key: Some(key.public_key().clone()), any: vec![Key], ..Default::default() };
        let seen = server.seen.clone();
        let file = File::new(&text);
        let (client, _) = connect(Login { key_file: file.path(), ..login(server.start().await) }, &["열쇠"]).await;
        client.map(|_| ()).unwrap_or_else(|e| panic!("{i}: {e}"));
        // RSA에 SHA-1을 쓰지 않습니다.
        assert_eq!(*seen.lock().unwrap(), [algorithm, "publickey true"], "{i}");
    }
}

#[tokio::test]
async fn unwanted_key_is_not_unlocked_and_password_is_asked_again() {
    let file = File::locked(&new_key(), "열쇠");
    let port = Server { any: vec![Key, Password], ..Default::default() }.start().await;
    let login = Login { key_file: file.path(), ..login(port) };
    let (client, asked) = connect(login.clone(), &["틀림", PASSWORD]).await;
    assert!(client.is_ok());
    assert_eq!(login.secrets.get().password, PASSWORD);
    assert_eq!(
        asked,
        ["비밀번호 | 서버가 개인키를 받아들이지 않았습니다.", "비밀번호 | 사용자 이름이나 비밀번호가 맞지 않습니다."]
    );
    // 알고 있던 비밀번호가 바뀌었으면 묻습니다.
    let old = Login { secrets: Secrets::password("옛 비밀번호".into()).into(), ..login };
    let (client, asked) = connect(old, &[PASSWORD]).await;
    assert!(client.is_ok());
    assert_eq!(asked, ["비밀번호 | 사용자 이름이나 비밀번호가 맞지 않습니다."]);
}

#[tokio::test]
async fn key_then_password_and_one_time_code() {
    let key = new_key();
    let file = File::new(&key.to_openssh(LineEnding::LF).unwrap());
    let server = Server {
        key: Some(key.public_key().clone()),
        all: vec![Key, KeyboardInteractive],
        questions: vec![("Password: ", PASSWORD), ("Verification code: ", CODE)],
        ..Default::default()
    };
    let login = Login { key_file: file.path(), ..login(server.start().await) };
    let (client, asked) = connect(login.clone(), &[PASSWORD, "000000", PASSWORD, CODE]).await;
    assert!(client.is_ok());
    assert_eq!(login.secrets.get().password, PASSWORD);
    assert_eq!(asked.len(), 4);
    assert_eq!(asked[1], "Verification code: | ");
    // 다시 접속하면 비밀번호는 알고 있으므로 일회용 번호만 묻습니다.
    let (client, asked) = connect(login, &[CODE]).await;
    assert!(client.is_ok());
    assert_eq!(asked, ["Verification code: | "]);
}

#[tokio::test]
async fn kept_values_are_used_until_they_stop_working() {
    let key = new_key();
    let file = File::locked(&key, "열쇠");
    let server = Server {
        key: Some(key.public_key().clone()),
        all: vec![Key, KeyboardInteractive],
        questions: vec![("Password: ", PASSWORD), ("Verification code: ", CODE)],
        ..Default::default()
    };
    let port = server.start().await;
    let login = Login { key_file: file.path(), ..login(port) };
    let vault = Vault::new(&format!("ToposWeaverTestSsh{}", std::process::id()), None);
    let entries = [Entry::password("ssh", "me", "127.0.0.1", port), Entry::passphrase(&login.key_file)];
    let kept = || entries.clone().map(|entry| vault.get(&entry));
    let connect = |answers| connect_with(Login { secrets: Known::default(), ..login.clone() }, answers, Some(vault.clone()));

    // 로그인하지 못했으면 보관하지 않습니다.
    let (failed, _) = connect(&["열쇠", PASSWORD]).await;
    let after_failure = kept();
    let (first, _) = connect(&["열쇠", PASSWORD, CODE]).await;
    let after_success = kept();
    // 일회용 번호는 보관하지 않으므로 다시 묻습니다.
    let (second, asked) = connect(&[CODE]).await;
    vault.set(&entries[0], "옛 비밀번호").unwrap();
    let (third, asked_again) = connect(&[PASSWORD, CODE]).await;
    let after_change = kept();
    let count = vault.list().unwrap().len();
    entries.iter().for_each(|entry| vault.remove(entry).unwrap());

    assert!(failed.is_err() && first.is_ok() && second.is_ok() && third.is_ok());
    assert_eq!(after_failure, [None, None]);
    let right = [Some(PASSWORD.to_owned()), Some("열쇠".to_owned())];
    assert_eq!((&after_success, &after_change, count), (&right, &right, 2));
    assert_eq!(asked, ["Verification code: | "]);
    assert_eq!(asked_again, ["Password: | 사용자 이름이나 비밀번호가 맞지 않습니다.", "Verification code: | "]);
}

/// 질문에 답하지 않은 채 탭을 닫으면 질문도 연결도 남지 않아야 합니다.
#[tokio::test]
async fn closing_while_asking_ends_the_connection() {
    let key = new_key();
    let file = File::locked(&key, "열쇠");
    for method in [Key, KeyboardInteractive, Password] {
        let questions = vec![("Code: ", CODE)];
        let server = Server { key: Some(key.public_key().clone()), any: vec![method], questions, ..Default::default() };
        let seen = server.seen.clone();
        let login = Login { key_file: file.path(), ..login(server.start().await) };
        let (ask, mut asked) = mpsc::unbounded_channel();
        let connecting = tokio::spawn(Client::connect(login, Route::default(), trust(), Prompts::new(ask, None)));
        let mut prompt = tokio::time::timeout(LIMIT, asked.recv()).await.unwrap().unwrap();
        connecting.abort();
        let ended = async {
            prompt.answer.closed().await;
            while seen.lock().unwrap().last().is_none_or(|s| s != "끝") {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        assert!(tokio::time::timeout(Duration::from_secs(5), ended).await.is_ok(), "{method:?} 연결이 남았습니다.");
    }
}

#[tokio::test]
async fn without_a_screen_only_known_values_are_used() {
    let connect = |login| tokio::time::timeout(LIMIT, Client::connect(login, Route::default(), trust(), Prompts::default()));
    // 답할 수 없는 질문은 건너뛰고 비밀번호로 로그인합니다.
    let any = vec![KeyboardInteractive, Password];
    let port = Server { any, questions: vec![("Code: ", CODE)], ..Default::default() }.start().await;
    let known = Login { secrets: Secrets::password(PASSWORD.into()).into(), ..login(port) };
    assert!(connect(known).await.unwrap().is_ok());
    let missing = connect(login(port)).await.unwrap().err().unwrap();
    assert!(missing.contains("필요한 값이 없습니다"), "{missing}");

    let port = Server { any: vec![Key], ..Default::default() }.start().await;
    let refused = connect(login(port)).await.unwrap().err().unwrap();
    assert!(refused.contains("개인키 로그인만 허용합니다"), "{refused}");
    let missing = connect(Login { key_file: r"C:\없는 파일".into(), ..login(port) }).await.unwrap().err().unwrap();
    assert!(missing.starts_with("개인키 파일을 읽지 못했습니다."), "{missing}");
}

#[tokio::test]
async fn agent_signs_and_a_refusal_falls_back_to_the_file() {
    let (key, other) = (new_key(), new_key());
    let server = Server { key: Some(key.public_key().clone()), any: vec![Key], ..Default::default() };
    let login = login(server.start().await);

    // 키 파일을 지정하지 않으면 agent의 키를 차례로 씁니다.
    let ready = agent(true, &[&other, &key]).await;
    let (client, asked) = connect(Login { agent: ready.clone(), ..login.clone() }, &[]).await;
    assert!(client.is_ok() && asked.is_empty());
    // 잠긴 키가 agent에 있으면 암호를 묻지 않습니다. 공개키 파일로도 키를 고를 수 있습니다.
    let locked = File::locked(&key, "열쇠");
    let public = File::new(&key.public_key().to_openssh().unwrap());
    for file in [&locked, &public] {
        let (client, asked) = connect(Login { agent: ready.clone(), key_file: file.path(), ..login.clone() }, &[]).await;
        assert!(client.is_ok() && asked.is_empty());
    }
    // agent가 거절하면 파일의 암호를 묻습니다.
    let refusing = agent(false, &[&key]).await;
    let (client, asked) = connect(Login { agent: refusing, key_file: locked.path(), ..login.clone() }, &["열쇠"]).await;
    assert!(client.is_ok());
    assert_eq!(asked, [format!("{ASK_KEY} | ")]);
    // agent에 없는 공개키는 이유를 알립니다.
    let (failed, _) = connect(Login { agent: agent(true, &[&other]).await, key_file: public.path(), ..login }, &[]).await;
    assert!(failed.err().unwrap().contains("짝이 되는 개인키가 없습니다"));
}

#[tokio::test]
async fn too_many_agent_keys_leave_room_for_the_password() {
    let keys: Vec<_> = (0..6).map(|_| new_key()).collect();
    let agent = agent(true, &keys.iter().collect::<Vec<_>>()).await;
    let server = Server { any: vec![Key, Password], ..Default::default() };
    let seen = server.seen.clone();
    let (client, _) = connect(Login { agent, ..login(server.start().await) }, &[PASSWORD]).await;
    assert!(client.is_ok());
    assert_eq!(seen.lock().unwrap().iter().filter(|s| *s == "publickey false").count(), 4);
}

#[tokio::test]
async fn agent_is_forwarded_only_when_allowed() {
    let key = new_key();
    let agent = agent(true, &[&key]).await;
    for (forward_agent, expected) in [(true, ["agent 전달 요청", "agent 키 1개"].as_slice()), (false, &["agent 거절"])] {
        let server = Server { any: vec![Password], ..Default::default() };
        let seen = server.seen.clone();
        let secrets = Secrets::password(PASSWORD.into()).into();
        let login = Login { agent: agent.clone(), forward_agent, secrets, ..login(server.start().await) };
        let hooks = Hooks { trust: trust(), ..Default::default() };
        let mut events = connect_and_subscribe(login, "xterm".into(), hooks);
        let done = async {
            let mut input = None;
            loop {
                tokio::select! {
                    event = events.next() => match event {
                        Some(ConnectionEvent::Connected(tx)) => input = Some(tx),
                        Some(ConnectionEvent::Data(_)) => {}
                        other => panic!("연결이 끝났습니다: {other:?}"),
                    },
                    _ = tokio::time::sleep(Duration::from_millis(20)) => {}
                }
                if input.is_some() && seen.lock().unwrap().iter().any(|s| s == expected[expected.len() - 1]) {
                    break;
                }
            }
        };
        assert!(tokio::time::timeout(LIMIT, done).await.is_ok(), "{:?}", seen.lock().unwrap());
        assert_eq!(seen.lock().unwrap()[1..], *expected);
    }
}

/// 터미널을 연 뒤 서버와의 길을 막거나 끊고, 알려 주는 이유를 반환합니다.
async fn reason_after(cut: bool) -> String {
    let server = Server { any: vec![Password], ..Server::default() }.start().await;
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let mut login = login(listener.local_addr().unwrap().port());
    login.secrets = topos_core::connection::Secrets::password(PASSWORD.into()).into();
    login.keepalive = 1;
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    tokio::spawn(async move {
        let (mut near, _) = listener.accept().await.unwrap();
        let mut far = TcpStream::connect(("127.0.0.1", server)).await.unwrap();
        tokio::select! {
            _ = tokio::io::copy_bidirectional(&mut near, &mut far) => {}
            _ = stopped => {}
        }
        if !cut {
            // 연결은 그대로 두고 아무것도 전달하지 않습니다.
            tokio::time::sleep(LIMIT * 2).await;
        }
    });
    let hooks = Hooks { route: Route::default(), trust: trust(), prompts: Prompts::default(), ssh: None };
    let mut events = connect_and_subscribe(login, "xterm".into(), hooks);
    let mut stop = Some(stop);
    // 버리면 터미널을 닫은 것으로 봅니다.
    let mut input = None;
    let work = async {
        while let Some(event) = events.next().await {
            match event {
                ConnectionEvent::Connected(sender) => {
                    input = Some(sender);
                    let _ = stop.take().unwrap().send(());
                }
                ConnectionEvent::Error(reason) => return reason,
                ConnectionEvent::Disconnected => return "이유 없음".into(),
                _ => {}
            }
        }
        "끝".into()
    };
    let reason = tokio::time::timeout(LIMIT, work).await.expect("끊긴 것을 알지 못함");
    drop(input);
    reason
}

#[tokio::test]
async fn a_lost_connection_tells_why() {
    let (silent, lost) = tokio::join!(reason_after(false), reason_after(true));
    assert_eq!(silent, SILENT);
    assert_eq!(lost, LOST);
}

// ── 경유 ────────────────────────────────────────────────────────────────

/// `me`의 비밀번호가 맞으면 요청받은 곳에 이어 주는 HTTP 프록시입니다.
async fn http_proxy(password: &'static str) -> u16 {
    use base64::Engine as _;
    let right = base64::engine::general_purpose::STANDARD.encode(format!("me:{password}"));
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = listener.accept().await {
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(tcp.read_u8().await.unwrap());
            }
            let request = String::from_utf8(request).unwrap();
            if !request.contains(&right) {
                let _ = tcp.write_all(b"HTTP/1.1 407 Login\r\nContent-Length: 0\r\n\r\n").await;
                continue;
            }
            let mut server = TcpStream::connect(request.split(' ').nth(1).unwrap()).await.unwrap();
            tcp.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.unwrap();
            tokio::spawn(async move { tokio::io::copy_bidirectional(&mut tcp, &mut server).await });
        }
    });
    port
}

/// 프록시, 경유 서버, 대상 서버를 차례로 거치며 각각 확인하고 로그인합니다.
#[tokio::test]
async fn every_hop_is_checked_and_logged_in_separately() {
    let key = new_key();
    let file = File::locked(&key, "열쇠");
    let gateway = Server { any: vec![Password], ..Default::default() };
    let seen = gateway.seen.clone();
    let gateway_port = gateway.start().await;
    let target = Server { key: Some(key.public_key().clone()), any: vec![Key], ..Default::default() };
    let target_port = target.start().await;
    let proxy_port = http_proxy("프록시").await;

    let proxy = Proxy {
        kind: ProxyKind::Http,
        host: "127.0.0.1".into(),
        port: proxy_port,
        user: "me".into(),
        secrets: Known::default(),
    };
    let route = || Route(vec![Hop::Proxy(proxy.clone()), Hop::Ssh(Box::new(login(gateway_port)))]);
    let target = Login { key_file: file.path(), ..login(target_port) };
    let vault = Vault::new(&format!("ToposWeaverTestRoute{}", std::process::id()), None);
    let trusted = std::env::temp_dir().join(format!("topos-route-{}.json", std::process::id()));
    let (ask, mut questions) = mpsc::unbounded_channel::<Question>();
    let trust = Trust::with_file(trusted.clone(), Some(ask));
    let checked = tokio::spawn(async move {
        let mut seen = Vec::new();
        while let Some(q) = questions.recv().await {
            seen.push((q.port, q.via));
            let _ = q.answer.send(true);
        }
        seen
    });

    let answers = &["틀림", "프록시", PASSWORD, "열쇠"];
    let (first, asked) = connect_through(target.clone(), route(), trust.clone(), answers, Some(vault.clone())).await;
    let kept = vault.list().unwrap();
    // 보관한 값과 저장한 지문으로 다시 접속하면 묻지 않습니다.
    proxy.secrets.set(Secrets::default());
    let again = Login { secrets: Known::default(), ..target.clone() };
    let (second, asked_again) = connect_through(again, route(), trust.clone(), &[], Some(vault.clone())).await;
    kept.iter().for_each(|entry| vault.remove(entry).unwrap());

    let first = first.unwrap_or_else(|e| panic!("{e}"));
    assert!(second.is_ok() && asked_again.is_empty(), "{asked_again:?}");
    let passwords = ["비밀번호 | ", "비밀번호 | 프록시의 사용자 이름이나 비밀번호가 맞지 않습니다.", "비밀번호 | "];
    assert_eq!(asked[..3], passwords);
    assert_eq!(asked[3], format!("{ASK_KEY} | "));
    assert_eq!(kept.len(), 3);
    let saved = trust.via(&route().label()).saved(Kind::Ssh, "127.0.0.1", target_port);
    assert!(saved.is_some() && trust.saved(Kind::Ssh, "127.0.0.1", target_port).is_none());
    // 대상과의 연결이 끝나면 경유 서버와의 연결도 남지 않습니다.
    first.close().await;
    drop((first, second));
    let ended = async {
        while seen.lock().unwrap().iter().filter(|s| *s == "끝").count() < 2 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    assert!(tokio::time::timeout(LIMIT, ended).await.is_ok(), "{:?}", seen.lock().unwrap());

    drop(trust);
    let proxy_label = format!("127.0.0.1:{proxy_port}");
    let both = format!("{proxy_label} > 127.0.0.1:{gateway_port}");
    assert_eq!(checked.await.unwrap(), [(gateway_port, proxy_label), (target_port, both)]);
    let _ = std::fs::remove_file(trusted);
}

/// SSH가 아닌 프로토콜도 경유 서버를 거치며, 탭을 닫으면 경유 서버와의 연결까지 끝납니다.
#[tokio::test]
async fn telnet_goes_through_a_gateway_and_closes_it() {
    let gateway = Server { any: vec![Password], ..Default::default() };
    let seen = gateway.seen.clone();
    let secrets = Secrets::password(PASSWORD.into()).into();
    let hop = Login { secrets, ..login(gateway.start().await) };
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let connect = |port| {
        let request = ConnectRequest::Telnet { host: "127.0.0.1".into(), port };
        let hooks = Hooks { trust: trust(), route: Route(vec![Hop::Ssh(Box::new(hop.clone()))]), ..Default::default() };
        crate::connect(1, request, &SettingsData::default(), hooks)
    };
    let mut events = connect(port);
    let server = tokio::spawn(async move {
        let (mut tcp, _) = listener.accept().await.unwrap();
        tcp.write_all(b"hello").await.unwrap();
        // 상대가 끊을 때까지 기다립니다.
        let _ = tcp.read_to_end(&mut Vec::new()).await;
    });
    let mut input = None;
    let hello = async {
        loop {
            match events.next().await.unwrap() {
                ConnectionEvent::Connected(tx) => input = Some(tx),
                ConnectionEvent::Data(data) => break data,
                other => panic!("{other:?}"),
            }
        }
    };
    assert_eq!(tokio::time::timeout(LIMIT, hello).await.unwrap(), b"hello");
    drop((events, input));
    tokio::time::timeout(LIMIT, server).await.expect("서버와의 연결이 남았습니다.").unwrap();
    let ended = async {
        while seen.lock().unwrap().last().is_none_or(|s| s != "끝") {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    assert!(tokio::time::timeout(LIMIT, ended).await.is_ok(), "경유 서버와의 연결이 남았습니다.");

    // 이제 대상 서버가 없습니다. 경유 서버가 접속하지 못한 것을 알립니다.
    let failed = tokio::time::timeout(LIMIT, connect(port).next()).await.unwrap();
    assert!(matches!(&failed, Some(ConnectionEvent::Error(e)) if e.contains("경유 서버가 127.0.0.1")), "{failed:?}");
}

// ── 터널 ────────────────────────────────────────────────────────────────

/// 연결을 이어 주다가 `cut`을 부르면 모두 끊는 중계입니다.
struct Relay {
    port: u16,
    links: Arc<Mutex<Vec<tokio::task::AbortHandle>>>,
}

impl Relay {
    async fn new(to: Arc<Mutex<u16>>) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let links = Arc::<Mutex<Vec<_>>>::default();
        let held = links.clone();
        tokio::spawn(async move {
            while let Ok((mut tcp, _)) = listener.accept().await {
                let to = *to.lock().unwrap();
                let link = tokio::spawn(async move {
                    if let Ok(mut server) = TcpStream::connect(("127.0.0.1", to)).await {
                        let _ = tokio::io::copy_bidirectional(&mut tcp, &mut server).await;
                    }
                });
                held.lock().unwrap().push(link.abort_handle());
            }
        });
        Self { port, links }
    }

    fn cut(&self) {
        self.links.lock().unwrap().drain(..).for_each(|link| link.abort());
    }
}

/// 끊기면 스스로 다시 켜지고, 비밀번호가 바뀌었으면 몇 번 만에 그만둡니다.
#[tokio::test]
async fn tunnel_reopens_and_gives_up_when_the_login_is_refused() {
    use crate::tunnel::{Access, Status, keep};
    use topos_core::tunnel::{Tunnel, TunnelKind};
    let good = Server { any: vec![Password], ..Default::default() }.start().await;
    let refusing = Server { any: vec![Key], ..Default::default() };
    let refused = refusing.seen.clone();
    let refusing = refusing.start().await;
    let to = Arc::new(Mutex::new(good));
    let relay = Relay::new(to.clone()).await;
    let echo = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let tunnel = Tunnel {
        id: 1,
        name: "시험".into(),
        session: 1,
        kind: TunnelKind::Local,
        listen_host: "127.0.0.1".into(),
        listen_port: TcpListener::bind(("127.0.0.1", 0)).await.unwrap().local_addr().unwrap().port(),
        target_host: "127.0.0.1".into(),
        target_port: echo.local_addr().unwrap().port(),
        auto_start: false,
    };
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = echo.accept().await {
            tcp.write_all(b"hello").await.unwrap();
        }
    });

    let file = std::env::temp_dir().join(format!("topos-tunnel-trust-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&file);
    let access = |prompts, trust| Access { login: login(relay.port), route: Route::default(), trust, prompts };
    // 지켜보는 사람이 없으면 처음 보는 서버에 접속하지 않습니다.
    let trust = Trust::with_file(file.clone(), None);
    let ended = keep(access(Prompts::default(), trust.clone()), tunnel.clone(), true, Default::default(), |_| {});
    let ended = tokio::time::timeout(LIMIT, ended).await.unwrap();
    assert!(ended.contains("지문을 확인해야"), "{ended}");

    // 비밀번호는 처음에 한 번만 묻습니다.
    let (ask, mut questions) = mpsc::unbounded_channel::<Question>();
    tokio::spawn(async move {
        while let Some(q) = questions.recv().await {
            let _ = q.answer.send(true);
        }
    });
    let (prompts, asked) = answering(&[PASSWORD]);
    let (tx, mut states) = mpsc::unbounded_channel();
    let access = access(prompts, Trust::with_file(file.clone(), Some(ask)));
    let port = tunnel.listen_port;
    let running = tokio::spawn(keep(access, tunnel, false, Default::default(), move |s| _ = tx.send(s)));
    let mut next = async || tokio::time::timeout(LIMIT, states.recv()).await.expect("상태가 오지 않습니다.").unwrap();
    for _ in 0..2 {
        assert_eq!(next().await, Status::Open);
        let mut hello = [0; 5];
        TcpStream::connect(("127.0.0.1", port)).await.unwrap().read_exact(&mut hello).await.unwrap();
        assert_eq!(&hello, b"hello");
        relay.cut();
        assert!(matches!(next().await, Status::Waiting(..)));
    }
    assert_eq!(next().await, Status::Open);
    // 서버가 다른 키를 보여 주므로 로그인하지 않고 그만둡니다.
    *to.lock().unwrap() = refusing;
    relay.cut();
    let ended = tokio::time::timeout(Duration::from_secs(60), running).await.unwrap().unwrap();
    assert!(ended.contains("지문을 확인해야"), "{ended}");
    // 서버가 마지막 연결을 정리할 시간을 줍니다. 더 시도하지 않았는지도 함께 봅니다.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(refused.lock().unwrap().iter().filter(|s| *s == "끝").count(), 3);
    assert_eq!(asked.await.unwrap(), ["비밀번호 | "]);
    let _ = std::fs::remove_file(file);
}
