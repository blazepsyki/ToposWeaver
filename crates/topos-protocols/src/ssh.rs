// SPDX-License-Identifier: MIT OR Apache-2.0

//! SSH 연결입니다. [`Client`] 하나를 터미널, 파일, 상태 감시가 함께 씁니다.

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::{Arc, Mutex, OnceLock};
use std::task::{Context, Poll};
use std::time::Duration;

use futures::StreamExt;
use russh::keys::{self, HashAlg, PublicKeyOrCertificate};
use russh::{Channel, ChannelMsg, ChannelOpenFailure, Disconnect, client};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tokio_util::sync::{CancellationToken, WaitForCancellationFutureOwned};
use topos_core::connection::{ConnectionEvent, ConnectionInput, Known};
use topos_core::settings::SettingsData;
use topos_core::vault::Entry;

use crate::Hooks;
use crate::route::{Route, Stream};
use crate::ssh_auth::{Agent, HUNG_UP, Prompts, Session};
use crate::task::{CONNECT_LIMIT, within, within_unless};
use crate::trust::{Kind, Recorded, Trust};

#[derive(Clone)]
pub struct Login {
    pub host: String,
    pub port: u16,
    pub user: String,
    /// 이미 아는 값입니다. 비어 있으면 필요할 때 찾거나 묻고, 로그인하면 실제로 쓴 값을 남깁니다.
    pub secrets: Known,
    /// 개인키 파일입니다. 지정하면 이 키만 씁니다. 공개키 파일이면 agent에서 짝이 되는 개인키를 찾습니다.
    pub key_file: String,
    pub agent: Agent,
    /// 서버에서 이 컴퓨터의 agent를 쓸 수 있게 합니다. 터미널에만 적용합니다.
    pub forward_agent: bool,
    /// 초 단위이며 0이면 보내지 않습니다.
    pub keepalive: u64,
}

impl Login {
    pub fn new(host: String, port: u16, user: String, secrets: Known, settings: &SettingsData) -> Self {
        Self {
            host,
            port,
            user,
            secrets,
            key_file: settings.ssh_key_file.clone(),
            agent: if settings.ssh_use_agent { Agent::Default } else { Agent::Off },
            forward_agent: settings.ssh_use_agent_forwarding,
            keepalive: settings.ssh_keepalive.parse().unwrap_or(0),
        }
    }

    /// 비밀번호를 보관할 이름입니다. `via`는 거쳐 온 서버들입니다.
    pub fn entry(&self, via: &str) -> Entry {
        Entry::password("ssh", &self.user, &self.host, self.port).via(via)
    }
}

/// 접속하지 못한 이유입니다. 글은 화면에 그대로 보여 줄 수 있습니다.
#[derive(Debug)]
pub struct Failure {
    pub text: String,
    /// 서버를 믿지 않거나 로그인하지 못했습니다. 그대로 다시 시도해도 결과가 같을 수 있습니다.
    pub refused: bool,
}

impl Failure {
    pub(crate) fn refused(text: String) -> Self {
        Self { text, refused: true }
    }
}

impl From<String> for Failure {
    fn from(text: String) -> Self {
        Self { text, refused: false }
    }
}

impl From<russh::Error> for Failure {
    fn from(e: russh::Error) -> Self {
        match e {
            russh::Error::KeepaliveTimeout => SILENT.to_owned().into(),
            e => e.to_string().into(),
        }
    }
}

/// 연결 유지 신호에 답이 없어 끊은 이유입니다.
pub(crate) const SILENT: &str = "서버가 연결 유지 신호에 답하지 않아 연결을 끊었습니다. 네트워크와 서버의 상태를 확인하십시오.";
/// 끝낸다는 말 없이 연결이 끊긴 이유입니다.
pub(crate) const LOST: &str = "서버와의 연결이 끊겼습니다. 네트워크 문제이거나, 오래 쓰지 않아 서버나 공유기가 끊었을 수 있습니다.";

impl From<Failure> for String {
    fn from(e: Failure) -> Self {
        e.text
    }
}

/// 서버가 연 포트와, 그 연결을 넘겨 줄 이 컴퓨터 쪽 주소입니다.
type RemoteForwards = Arc<Mutex<HashMap<u32, (String, u16)>>>;

struct Handler {
    host: String,
    port: u16,
    trust: Trust,
    /// 서버를 믿을지 확인하는 동안 참입니다.
    asking: watch::Sender<bool>,
    /// 로그인하기 전에 접속을 그만두면 취소됩니다.
    given_up: CancellationToken,
    forwards: RemoteForwards,
    /// 서버에 전달하기로 한 agent입니다.
    agent: Option<Agent>,
    /// 연결이 끝난 이유입니다.
    ended: Arc<OnceLock<String>>,
}

impl client::Handler for Handler {
    type Error = Failure;

    async fn check_server_key(&mut self, server: &PublicKeyOrCertificate) -> Result<bool, Failure> {
        let key = match server {
            PublicKeyOrCertificate::PublicKey { key, .. } => key.clone(),
            PublicKeyOrCertificate::Certificate(cert) => cert.public_key().clone().into(),
        };
        let recorded = match keys::check_known_hosts(&self.host, self.port, &key) {
            Ok(true) => Recorded::Same,
            Err(keys::Error::KeyChanged { line }) => {
                Recorded::Different(format!("사용자 폴더의 .ssh/known_hosts {line}번째 줄에 있는 키"))
            }
            // 파일이 없거나 읽을 수 없으면 기록이 없는 것으로 봅니다.
            Ok(false) | Err(_) => Recorded::None,
        };
        let fingerprint = key.fingerprint(HashAlg::Sha256).to_string();
        self.asking.send_replace(true);
        let checked = tokio::select! {
            checked = self.trust.check(Kind::Ssh, &self.host, self.port, fingerprint, recorded) => checked,
            _ = self.given_up.cancelled() => Err("접속을 그만두었습니다.".into()),
        };
        self.asking.send_replace(false);
        checked.map_err(Failure::refused)?;
        Ok(true)
    }

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: Channel<client::Msg>,
        _: &str,
        port: u32,
        _: &str,
        _: u32,
        reply: client::ChannelOpenHandle,
        _: &mut client::Session,
    ) -> Result<(), Failure> {
        let target = self.forwards.lock().unwrap().get(&port).cloned();
        tokio::spawn(async move {
            let Some((host, port)) = target else {
                return reply.reject(ChannelOpenFailure::AdministrativelyProhibited).await;
            };
            match tokio::net::TcpStream::connect((host.as_str(), port)).await {
                Ok(mut tcp) => {
                    reply.accept().await;
                    let _ = tokio::io::copy_bidirectional(&mut channel.into_stream(), &mut tcp).await;
                }
                Err(e) => {
                    log::info!("[TUNNEL] {host}:{port}에 연결하지 못했습니다: {e}");
                    reply.reject(ChannelOpenFailure::ConnectFailed).await;
                }
            }
        });
        Ok(())
    }

    async fn server_channel_open_agent_forward(
        &mut self,
        channel: Channel<client::Msg>,
        reply: client::ChannelOpenHandle,
        _: &mut client::Session,
    ) -> Result<(), Failure> {
        let agent = self.agent.clone();
        tokio::spawn(async move {
            // 전달을 켜지 않았는데 서버가 요청하면 거절합니다.
            let Some(agent) = agent else {
                return reply.reject(ChannelOpenFailure::AdministrativelyProhibited).await;
            };
            reply.accept().await;
            agent.relay(channel.into_stream()).await;
        });
        Ok(())
    }

    /// 이 함수가 끝난 뒤에 채널이 닫히므로, 터미널은 끝날 때 여기서 남긴 이유를 볼 수 있습니다.
    async fn disconnected(&mut self, reason: client::DisconnectReason<Failure>) -> Result<(), Failure> {
        let (text, result) = match reason {
            client::DisconnectReason::ReceivedDisconnect(info) => {
                let said: String = info.message.chars().filter(|c| !c.is_control()).take(200).collect();
                let said = if said.is_empty() { ".".to_owned() } else { format!(": {said}") };
                (format!("서버가 연결을 끊었습니다{said}"), Ok(()))
            }
            client::DisconnectReason::Error(e) => {
                log::info!("[SSH] {}:{} 연결이 끊겼습니다: {}", self.host, self.port, e.text);
                (if e.text == SILENT { SILENT } else { LOST }.to_owned(), Err(e))
            }
        };
        let _ = self.ended.set(text);
        result
    }
}

/// `given_up`이 취소되면 서버가 끊은 것처럼 읽기를 끝내는 연결입니다. russh는 키를 교환하는 작업을 따로
/// 실행하므로, 기다리기를 그만둬도 그 작업과 연결이 남습니다.
struct Wire {
    tcp: Stream,
    given_up: Pin<Box<WaitForCancellationFutureOwned>>,
}

impl AsyncRead for Wire {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        if self.given_up.as_mut().poll(cx).is_ready() {
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.tcp).poll_read(cx, buf)
    }
}

impl AsyncWrite for Wire {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.tcp).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.tcp).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.tcp).poll_shutdown(cx)
    }
}

/// 로그인을 마친 SSH 연결입니다. 복제해도 같은 연결을 가리킵니다.
#[derive(Clone)]
pub struct Client {
    handle: Arc<client::Handle<Handler>>,
    forwards: RemoteForwards,
    origin: Arc<str>,
    ended: Arc<OnceLock<String>>,
}

impl Client {
    /// 접속해 로그인합니다. 서버가 응답하지 않으면 그만두며, 사용자나 agent의 답을 기다리는 동안은 시간을 세지
    /// 않습니다.
    pub async fn connect(login: Login, route: Route, trust: Trust, prompts: Prompts) -> Result<Self, String> {
        Ok(Self::try_connect(login, route, trust, prompts).await?)
    }

    /// [`Self::connect`]와 같지만 실패한 이유를 구분합니다.
    pub(crate) async fn try_connect(
        login: Login,
        route: Route,
        trust: Trust,
        prompts: Prompts,
    ) -> Result<Self, Failure> {
        let (asking, paused) = watch::channel(false);
        let work = async {
            let stream = route.open(&login.host, login.port, &trust, &prompts, &asking).await?;
            Self::over(stream, &login, &route.label(), &trust, &prompts, &asking).await
        };
        within_unless(CONNECT_LIMIT, paused, work).await
    }

    /// 이미 연 연결 위에서 서버를 확인하고 로그인합니다. `via`는 거쳐 온 서버들입니다.
    pub(crate) async fn over(
        stream: Stream,
        login: &Login,
        via: &str,
        trust: &Trust,
        prompts: &Prompts,
        asking: &watch::Sender<bool>,
    ) -> Result<Self, Failure> {
        let config = client::Config {
            keepalive_interval: (login.keepalive > 0).then(|| Duration::from_secs(login.keepalive)),
            ..Default::default()
        };
        let forwards = RemoteForwards::default();
        let given_up = CancellationToken::new();
        let ended = Arc::new(OnceLock::new());
        let handler = Handler {
            host: login.host.clone(),
            port: login.port,
            trust: trust.via(via),
            asking: asking.clone(),
            given_up: given_up.clone(),
            forwards: forwards.clone(),
            agent: login.forward_agent.then(|| login.agent.clone()),
            ended: ended.clone(),
        };
        // 이 함수가 끝나기 전에 그만두면 취소합니다.
        let guard = given_up.clone().drop_guard();
        let wire = Wire { tcp: stream, given_up: Box::pin(given_up.cancelled_owned()) };
        let mut handle = client::connect_stream(Arc::new(config), wire, handler).await?;
        let session = Session { handle: &mut handle, login, via, prompts, asking };
        let hung_up = |e: String| if e == HUNG_UP { e.into() } else { Failure::refused(e) };
        session.log_in().await.map_err(hung_up)?;
        guard.disarm();
        let origin = format!("{}@{}:{} {via}", login.user, login.host, login.port).into();
        Ok(Self { handle: Arc::new(handle), forwards, origin, ended })
    }

    /// 접속한 계정, 서버, 거쳐 온 길입니다.
    pub(crate) fn origin(&self) -> Arc<str> {
        self.origin.clone()
    }

    /// 끊긴 연결이 끝난 이유입니다.
    fn why_ended(&self) -> String {
        self.ended.get().cloned().unwrap_or_else(|| LOST.to_owned())
    }

    pub fn is_closed(&self) -> bool {
        self.handle.is_closed()
    }

    /// 이 연결을 함께 쓰는 모든 기능을 끝냅니다.
    pub async fn close(&self) {
        let _ = self.handle.disconnect(Disconnect::ByApplication, "", "").await;
    }

    pub(crate) async fn channel(&self) -> Result<Channel<client::Msg>, String> {
        self.handle.channel_open_session().await.map_err(|e| e.to_string())
    }

    /// 서버에서 명령을 실행하고 표준 출력을 반환합니다.
    pub async fn exec(&self, command: &str) -> Result<String, String> {
        const LIMIT: usize = 4 << 20;
        let mut channel = self.channel().await?;
        channel.exec(true, command).await.map_err(|e| e.to_string())?;
        let mut output = Vec::new();
        while let Some(msg) = channel.wait().await {
            match msg {
                ChannelMsg::Data { data } => output.extend_from_slice(&data),
                ChannelMsg::Failure => return Err("서버가 명령 실행을 허용하지 않습니다.".into()),
                _ => {}
            }
            if output.len() > LIMIT {
                return Err("명령의 출력이 너무 많습니다.".into());
            }
        }
        Ok(String::from_utf8_lossy(&output).into_owned())
    }

    /// 서버를 거쳐 `host:port`에 연결합니다.
    pub(crate) async fn open_tcp(&self, host: &str, port: u16) -> Result<Channel<client::Msg>, String> {
        let opened = self.handle.channel_open_direct_tcpip(host, port.into(), "127.0.0.1", 0).await;
        opened.map_err(|e| e.to_string())
    }

    /// 서버가 `port`를 열고, 들어온 연결을 이 컴퓨터에서 `target`에 연결합니다. 열린 포트를 반환합니다.
    pub(crate) async fn listen_on_server(&self, host: &str, port: u16, target: (String, u16)) -> Result<u16, String> {
        // 요청이 끝나기 전에 연결이 들어올 수 있으므로 먼저 등록합니다.
        self.forwards.lock().unwrap().insert(port.into(), target.clone());
        match self.handle.tcpip_forward(host, port.into()).await {
            Ok(0) => Ok(port),
            Ok(chosen) => {
                self.forwards.lock().unwrap().insert(chosen, target);
                Ok(chosen as u16)
            }
            Err(russh::Error::RequestDenied) => {
                Err(format!("서버가 {port} 포트를 열지 않았습니다. 이미 쓰고 있거나 허용하지 않는 포트입니다."))
            }
            Err(e) => Err(e.to_string()),
        }
    }
}

/// 버리면 연결을 끝냅니다. 터미널이 끝나면 같은 연결을 쓰는 파일과 상태 감시도 끝납니다.
pub(crate) struct CloseOnDrop(pub Client);

impl Drop for CloseOnDrop {
    fn drop(&mut self) {
        let client = self.0.clone();
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(async move { client.close().await });
        }
    }
}

enum State {
    Init,
    Authenticated(CloseOnDrop),
    Connected {
        client: CloseOnDrop,
        output: russh::ChannelReadHalf,
        writer: JoinHandle<Result<(), String>>,
        /// 서버가 터미널을 끝냈습니다. 그 전에 연결이 끊기면 이유를 알립니다.
        finished: bool,
    },
    Finished,
}

/// 터미널을 엽니다. 로그인하면 `hooks.ssh`로 연결을 넘겨 다른 기능이 함께 쓰게 합니다.
pub fn connect_and_subscribe(
    login: Login,
    terminal_type: String,
    hooks: Hooks,
) -> futures::stream::BoxStream<'static, ConnectionEvent> {
    futures::stream::unfold(State::Init, move |state| {
        let (login, terminal_type, hooks) = (login.clone(), terminal_type.clone(), hooks.clone());
        async move {
            let failed = |e: String| Some((ConnectionEvent::Error(e), State::Finished));
            match state {
                State::Init => match Client::connect(login, hooks.route, hooks.trust, hooks.prompts).await {
                    Ok(client) => {
                        let text = b"Authenticated...\r\n".to_vec();
                        Some((ConnectionEvent::Data(text), State::Authenticated(CloseOnDrop(client))))
                    }
                    Err(e) => failed(e),
                },
                State::Authenticated(client) => {
                    let open = async {
                        let channel = client.0.channel().await?;
                        let text = |e: russh::Error| e.to_string();
                        channel.request_pty(true, &terminal_type, 80, 24, 0, 0, &[]).await.map_err(text)?;
                        if login.forward_agent {
                            channel.agent_forward(true).await.map_err(text)?;
                        }
                        channel.request_shell(true).await.map_err(text)?;
                        Ok(channel)
                    };
                    let (output, input) = match within(CONNECT_LIMIT, open).await {
                        Ok(channel) => channel.split(),
                        Err(e) => return failed(e),
                    };
                    if let Some(shared) = hooks.ssh {
                        let _ = shared.send(client.0.clone());
                    }
                    let (tx, rx) = mpsc::unbounded_channel::<ConnectionInput>();
                    let writer = tokio::spawn(write_input(input, rx));
                    Some((ConnectionEvent::Connected(tx), State::Connected { client, output, writer, finished: false }))
                }
                State::Connected { client, mut output, mut writer, mut finished } => {
                    tokio::select! {
                        // Output must be read from the channel: russh stops the whole session
                        // once the channel's bounded buffer fills up.
                        msg = output.wait() => {
                            let data = match msg {
                                Some(ChannelMsg::Data { data }) => data.to_vec(),
                                Some(ChannelMsg::Close) => {
                                    finished = true;
                                    b"\r\nConnection closed by foreign host.\r\n".to_vec()
                                }
                                Some(ChannelMsg::Eof | ChannelMsg::ExitStatus { .. } | ChannelMsg::ExitSignal { .. }) => {
                                    finished = true;
                                    vec![]
                                }
                                Some(_) => vec![],
                                None if finished => return Some((ConnectionEvent::Disconnected, State::Finished)),
                                None => return failed(client.0.why_ended()),
                            };
                            Some((ConnectionEvent::Data(data), State::Connected { client, output, writer, finished }))
                        }
                        res = &mut writer => {
                            let event = match res {
                                Ok(Ok(())) => ConnectionEvent::Disconnected,
                                Ok(Err(e)) => ConnectionEvent::Error(e),
                                Err(e) => ConnectionEvent::Error(e.to_string()),
                            };
                            Some((event, State::Finished))
                        }
                    }
                }
                State::Finished => None,
            }
        }
    })
    .boxed()
}

/// Sends input until the session is shut down. It runs as a separate task because a large paste
/// waits for the server's window, which only opens while output keeps being read.
async fn write_input(
    channel: russh::ChannelWriteHalf<client::Msg>,
    mut input: mpsc::UnboundedReceiver<ConnectionInput>,
) -> Result<(), String> {
    while let Some(input) = input.recv().await {
        match input {
            ConnectionInput::Data(data) => {
                channel.data(&data[..]).await.map_err(|e| format!("Send Error: {}", e))?;
            }
            ConnectionInput::Resize { cols, rows } => {
                channel
                    .window_change(cols as u32, rows as u32, 0, 0)
                    .await
                    .map_err(|e| format!("Resize Error: {}", e))?;
            }
            ConnectionInput::Shutdown => break,
            ConnectionInput::RemoteInput(_)
            | ConnectionInput::Break
            | ConnectionInput::SetLine(..)
            | ConnectionInput::SyncKeyboardIndicators(_)
            | ConnectionInput::Clipboard(_)
            | ConnectionInput::ReleaseAllModifiers => {}
        }
    }
    Ok(())
}
