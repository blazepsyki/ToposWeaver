// SPDX-License-Identifier: MIT OR Apache-2.0

//! SSH 연결입니다. [`Client`] 하나를 터미널, 파일, 상태 감시가 함께 씁니다.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::StreamExt;
use russh::keys::{self, HashAlg, PublicKeyOrCertificate};
use russh::{Channel, ChannelMsg, ChannelOpenFailure, Disconnect, client};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use topos_core::connection::{ConnectionEvent, ConnectionInput};

use crate::trust::{Kind, Recorded, Trust};

#[derive(Clone)]
pub struct Login {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: String,
    /// 초 단위이며 0이면 보내지 않습니다.
    pub keepalive: u64,
}

/// 화면에 그대로 보여 줄 수 있는 오류입니다.
#[derive(Debug)]
pub struct Error(String);

impl From<russh::Error> for Error {
    fn from(e: russh::Error) -> Self {
        Self(e.to_string())
    }
}

/// 서버가 연 포트와, 그 연결을 넘겨 줄 이 컴퓨터 쪽 주소입니다.
type RemoteForwards = Arc<Mutex<HashMap<u32, (String, u16)>>>;

struct Handler {
    host: String,
    port: u16,
    trust: Trust,
    forwards: RemoteForwards,
}

impl client::Handler for Handler {
    type Error = Error;

    async fn check_server_key(&mut self, server: &PublicKeyOrCertificate) -> Result<bool, Error> {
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
        self.trust.check(Kind::Ssh, &self.host, self.port, fingerprint, recorded).await.map_err(Error)?;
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
    ) -> Result<(), Error> {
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
}

/// 로그인을 마친 SSH 연결입니다. 복제해도 같은 연결을 가리킵니다.
#[derive(Clone)]
pub struct Client {
    handle: Arc<client::Handle<Handler>>,
    forwards: RemoteForwards,
}

impl Client {
    pub async fn connect(login: Login, trust: Trust) -> Result<Self, String> {
        let Login { host, port, user, password, keepalive } = login;
        let config = client::Config {
            keepalive_interval: (keepalive > 0).then(|| Duration::from_secs(keepalive)),
            ..Default::default()
        };
        let forwards = RemoteForwards::default();
        let handler = Handler { host: host.clone(), port, trust, forwards: forwards.clone() };
        let mut handle =
            client::connect(Arc::new(config), (host.as_str(), port), handler).await.map_err(|Error(e)| e)?;
        match handle.authenticate_password(user, password).await {
            Ok(client::AuthResult::Success) => Ok(Self { handle: Arc::new(handle), forwards }),
            Ok(client::AuthResult::Failure { remaining_methods, .. }) => {
                Err(if remaining_methods.contains(&russh::MethodKind::Password) {
                    "사용자 이름이나 비밀번호가 맞지 않습니다.".into()
                } else {
                    "이 서버는 비밀번호 로그인을 허용하지 않습니다.".into()
                })
            }
            Err(e) => Err(e.to_string()),
        }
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

/// 터미널이 끝나면 같은 연결을 쓰는 파일과 상태 감시도 끝냅니다.
struct CloseOnDrop(Client);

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
    Connected { client: CloseOnDrop, output: russh::ChannelReadHalf, writer: JoinHandle<Result<(), String>> },
    Finished,
}

/// 터미널을 엽니다. 로그인하면 `shared`로 연결을 넘겨 다른 기능이 함께 쓰게 합니다.
pub fn connect_and_subscribe(
    login: Login,
    terminal_type: String,
    trust: Trust,
    shared: Option<mpsc::UnboundedSender<Client>>,
) -> futures::stream::BoxStream<'static, ConnectionEvent> {
    futures::stream::unfold(State::Init, move |state| {
        let (login, trust) = (login.clone(), trust.clone());
        let (terminal_type, shared) = (terminal_type.clone(), shared.clone());
        async move {
            let failed = |e: String| Some((ConnectionEvent::Error(e), State::Finished));
            match state {
                State::Init => match Client::connect(login, trust).await {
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
                        channel.request_shell(true).await.map_err(text)?;
                        Ok(channel)
                    };
                    let (output, input) = match open.await {
                        Ok(channel) => channel.split(),
                        Err(e) => return failed(e),
                    };
                    if let Some(shared) = shared {
                        let _ = shared.send(client.0.clone());
                    }
                    let (tx, rx) = mpsc::unbounded_channel::<ConnectionInput>();
                    let writer = tokio::spawn(write_input(input, rx));
                    Some((ConnectionEvent::Connected(tx), State::Connected { client, output, writer }))
                }
                State::Connected { client, mut output, mut writer } => {
                    tokio::select! {
                        // Output must be read from the channel: russh stops the whole session
                        // once the channel's bounded buffer fills up.
                        msg = output.wait() => {
                            let data = match msg {
                                Some(ChannelMsg::Data { data }) => data.to_vec(),
                                Some(ChannelMsg::Close) => b"\r\nConnection closed by foreign host.\r\n".to_vec(),
                                Some(_) => vec![],
                                None => return Some((ConnectionEvent::Disconnected, State::Finished)),
                            };
                            Some((ConnectionEvent::Data(data), State::Connected { client, output, writer }))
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
            | ConnectionInput::SyncKeyboardIndicators(_)
            | ConnectionInput::ReleaseAllModifiers => {}
        }
    }
    Ok(())
}
