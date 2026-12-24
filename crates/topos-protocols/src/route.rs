// SPDX-License-Identifier: MIT OR Apache-2.0

//! 서버까지 가는 길입니다. 바로 접속하거나 SSH 서버와 프록시를 차례로 거칩니다. 모든 프로토콜이 함께 씁니다.

use std::pin::Pin;
use std::task::{Context, Poll};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use russh::ChannelStream;
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _, ReadBuf};
use tokio::net::TcpStream;
use tokio::sync::watch;
use topos_core::connection::{Known, Secrets};
use topos_core::profile::ProxyKind;
use topos_core::vault::Entry;

use crate::ssh::{Client, CloseOnDrop, Failure, Login};
use crate::ssh_auth::{Field, Prompts, Request};
use crate::trust::Trust;

pub(crate) trait Io: AsyncRead + AsyncWrite + Send + Sync + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Sync + Unpin> Io for T {}

/// 서버까지 연 연결입니다. 버리면 거쳐 온 서버와의 연결도 끝납니다.
pub(crate) type Stream = Box<dyn Io>;

#[derive(Clone)]
pub struct Proxy {
    pub kind: ProxyKind,
    pub host: String,
    pub port: u16,
    /// 비어 있으면 로그인하지 않습니다.
    pub user: String,
    pub secrets: Known,
}

impl Proxy {
    pub fn entry(&self, via: &str) -> Entry {
        Entry::password(self.kind.scheme(), &self.user, &self.host, self.port).via(via)
    }
}

/// 거치는 곳 하나입니다.
#[derive(Clone)]
pub enum Hop {
    Ssh(Box<Login>),
    Proxy(Proxy),
}

impl Hop {
    fn address(&self) -> (&str, u16) {
        match self {
            Self::Ssh(login) => (&login.host, login.port),
            Self::Proxy(proxy) => (&proxy.host, proxy.port),
        }
    }
}

/// 이 컴퓨터에서 가까운 순서로 거치는 곳들입니다. 비어 있으면 바로 접속합니다.
#[derive(Clone, Default)]
pub struct Route(pub Vec<Hop>);

/// 거치는 곳에 로그인할 때 쓰는 계정, 개인키 파일, 값입니다.
pub struct Account {
    pub entry: Entry,
    pub key_file: String,
    pub secrets: Known,
}

fn label(hops: &[Hop]) -> String {
    let address = |hop: &Hop| {
        let (host, port) = hop.address();
        format!("{}:{port}", host.to_lowercase())
    };
    hops.iter().map(address).collect::<Vec<_>>().join(" > ")
}

/// 접속하지 못한 이유입니다.
enum Failed {
    /// 이 순서의 프록시가 비밀번호를 거절했습니다.
    Password(usize, String),
    Other(Failure),
}

impl<E: Into<Failure>> From<E> for Failed {
    fn from(e: E) -> Self {
        Self::Other(e.into())
    }
}

/// 지금까지 닿은 곳입니다.
enum Reached<'a> {
    Here,
    Gateway(Client),
    Proxy { stream: Stream, proxy: &'a Proxy, password: String, keep: Option<bool>, at: usize },
}

impl Route {
    /// 거치는 곳의 주소입니다. 바로 접속하면 비어 있습니다.
    pub fn label(&self) -> String {
        label(&self.0)
    }

    pub fn accounts(&self) -> Vec<Account> {
        let account = |(at, hop): (usize, &Hop)| {
            let via = label(&self.0[..at]);
            match hop {
                Hop::Ssh(login) => Account {
                    entry: login.entry(&via),
                    key_file: login.key_file.clone(),
                    secrets: login.secrets.clone(),
                },
                Hop::Proxy(proxy) => {
                    Account { entry: proxy.entry(&via), key_file: String::new(), secrets: proxy.secrets.clone() }
                }
            }
        };
        self.0.iter().enumerate().map(account).collect()
    }

    /// 거치는 곳마다 서버를 확인하고 로그인한 뒤 `host:port`에 접속합니다. 사용자의 답을 기다리는 동안 `asking`을
    /// 참으로 바꿉니다.
    pub(crate) async fn open(
        &self,
        host: &str,
        port: u16,
        trust: &Trust,
        prompts: &Prompts,
        asking: &watch::Sender<bool>,
    ) -> Result<Stream, Failure> {
        let mut wrong = None;
        loop {
            match self.attempt(host, port, trust, prompts, asking, wrong.take()).await {
                Ok(stream) => return Ok(stream),
                Err(Failed::Other(e)) => return Err(e),
                // 거절한 프록시는 연결을 끊으므로 처음부터 다시 접속합니다.
                Err(Failed::Password(at, e)) => wrong = Some((at, e)),
            }
        }
    }

    async fn attempt(
        &self,
        host: &str,
        port: u16,
        trust: &Trust,
        prompts: &Prompts,
        asking: &watch::Sender<bool>,
        wrong: Option<(usize, String)>,
    ) -> Result<Stream, Failed> {
        let mut reached = Reached::Here;
        for (at, hop) in self.0.iter().enumerate() {
            let (hop_host, hop_port) = hop.address();
            let via = label(&self.0[..at]);
            let named = |Failure { text, refused }| {
                Failure { text: format!("경유 서버 {hop_host}:{hop_port}: {text}"), refused }
            };
            let stream = reached.go(hop_host, hop_port, prompts, &via).await.map_err(|e| match e {
                Failed::Other(e) => Failed::Other(named(e)),
                password => password,
            })?;
            reached = match hop {
                Hop::Ssh(login) => {
                    Reached::Gateway(Client::over(stream, login, &via, trust, prompts, asking).await.map_err(named)?)
                }
                Hop::Proxy(proxy) => {
                    let error = wrong.as_ref().filter(|(wrong, _)| *wrong == at).map(|(_, e)| e.clone());
                    let answered = proxy.password(&via, error, prompts, asking).await;
                    let (password, keep) = answered.map_err(Failure::refused)?;
                    Reached::Proxy { stream, proxy, password, keep, at }
                }
            };
        }
        reached.go(host, port, prompts, &label(&self.0)).await
    }
}

impl Reached<'_> {
    /// `via`는 프록시까지 포함해 지금까지 거친 곳입니다.
    async fn go(self, host: &str, port: u16, prompts: &Prompts, via: &str) -> Result<Stream, Failed> {
        match self {
            Self::Here => {
                let tcp = TcpStream::connect((host, port)).await.map_err(|e| format!("접속하지 못했습니다: {e}"))?;
                let _ = tcp.set_nodelay(true);
                Ok(Box::new(tcp))
            }
            Self::Gateway(client) => {
                let client = CloseOnDrop(client);
                let opened = client.0.open_tcp(host, port).await;
                let channel =
                    opened.map_err(|e| format!("경유 서버가 {host}:{port}에 접속하지 못했습니다: {e}"))?;
                Ok(Box::new(Through { stream: channel.into_stream(), _gateway: client }))
            }
            Self::Proxy { mut stream, proxy, password, keep, at } => {
                let result = match proxy.kind {
                    ProxyKind::Socks5 => socks(&mut stream, host, port, &proxy.user, &password).await,
                    ProxyKind::Http => http(&mut stream, host, port, &proxy.user, &password).await,
                };
                match result {
                    Ok(()) => {
                        let before = via.rsplit_once(" > ").map_or("", |(before, _)| before);
                        prompts.store(&proxy.entry(before), &password, keep);
                        proxy.secrets.set(Secrets::password(password));
                        Ok(stream)
                    }
                    Err(Refused::Login) if proxy.user.is_empty() => Err(Failure::refused(
                        "프록시가 로그인을 요구합니다. 세션 편집에서 프록시의 사용자 이름을 입력하십시오.".into(),
                    )
                    .into()),
                    Err(Refused::Login) => {
                        proxy.secrets.set(Secrets::default());
                        Err(Failed::Password(at, "프록시의 사용자 이름이나 비밀번호가 맞지 않습니다.".into()))
                    }
                    Err(Refused::Other(e)) => {
                        Err(format!("프록시가 {host}:{port}에 접속하지 못했습니다: {e}").into())
                    }
                }
            }
        }
    }
}

impl Proxy {
    /// 쓸 비밀번호와, 새로 입력했으면 보관할지를 반환합니다. `wrong`이 있으면 아는 값을 쓰지 않고 묻습니다.
    async fn password(
        &self,
        via: &str,
        wrong: Option<String>,
        prompts: &Prompts,
        asking: &watch::Sender<bool>,
    ) -> Result<(String, Option<bool>), String> {
        if self.user.is_empty() {
            return Ok(Default::default());
        }
        let entry = self.entry(via);
        let known = Some(self.secrets.get().password).filter(|p| !p.is_empty()).or_else(|| prompts.saved(&entry));
        if let Some(password) = known.filter(|_| wrong.is_none()) {
            return Ok((password, None));
        }
        let request = Request {
            account: format!("{} 프록시 {}@{}:{}", self.kind.label(), self.user, self.host, self.port),
            text: "프록시는 비밀번호를 암호화하지 않은 채로 받습니다.".into(),
            error: wrong,
            fields: vec![Field { label: "비밀번호".into(), secret: true }],
            keep: prompts.keep(&entry, None),
        };
        let mut answer = prompts.ask(asking, request, || false).await?;
        Ok((answer.values.pop().unwrap_or_default(), Some(answer.keep)))
    }
}

/// 경유 서버를 거친 연결입니다. 버리면 경유 서버와의 연결도 끝냅니다.
struct Through {
    stream: ChannelStream<russh::client::Msg>,
    _gateway: CloseOnDrop,
}

impl AsyncRead for Through {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stream).poll_read(cx, buf)
    }
}

impl AsyncWrite for Through {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

// ── 프록시 ──────────────────────────────────────────────────────────────

/// 프록시가 거절한 이유입니다.
#[derive(Debug, PartialEq)]
enum Refused {
    Login,
    Other(String),
}

impl From<std::io::Error> for Refused {
    fn from(e: std::io::Error) -> Self {
        Self::Other(e.to_string())
    }
}

/// SOCKS5(RFC 1928, 1929)로 접속을 요청합니다. 서버의 이름은 프록시가 찾습니다.
async fn socks(proxy: &mut Stream, host: &str, port: u16, user: &str, password: &str) -> Result<(), Refused> {
    let other = |text: &str| Refused::Other(text.into());
    let sized = |text: &str| u8::try_from(text.len()).map_err(|_| other("주소나 로그인 값이 너무 깁니다."));
    let methods: &[u8] = if user.is_empty() { &[5, 1, 0] } else { &[5, 2, 0, 2] };
    proxy.write_all(methods).await?;
    let mut chosen = [0; 2];
    proxy.read_exact(&mut chosen).await?;
    match chosen {
        [5, 0] => {}
        [5, 2] if !user.is_empty() => {
            let login = [&[1, sized(user)?], user.as_bytes(), &[sized(password)?], password.as_bytes()].concat();
            proxy.write_all(&login).await?;
            let mut result = [0; 2];
            proxy.read_exact(&mut result).await?;
            if result[1] != 0 {
                return Err(Refused::Login);
            }
        }
        [5, _] => return Err(Refused::Login),
        _ => return Err(other("SOCKS5 프록시가 아닙니다.")),
    }
    let mut request = vec![5, 1, 0];
    match host.parse() {
        Ok(std::net::IpAddr::V4(ip)) => request.extend([&[1], &ip.octets()[..]].concat()),
        Ok(std::net::IpAddr::V6(ip)) => request.extend([&[4], &ip.octets()[..]].concat()),
        Err(_) => request.extend([&[3, sized(host)?], host.as_bytes()].concat()),
    }
    request.extend(port.to_be_bytes());
    proxy.write_all(&request).await?;
    let mut reply = [0; 4];
    proxy.read_exact(&mut reply).await?;
    if reply[1] != 0 {
        let reason = match reply[1] {
            2 => "프록시의 규칙이 허용하지 않습니다.",
            3 => "네트워크에 닿을 수 없습니다.",
            4 => "서버에 닿을 수 없습니다.",
            5 => "서버가 접속을 거절했습니다.",
            6 => "시간이 지났습니다.",
            _ => "프록시가 요청을 처리하지 못했습니다.",
        };
        return Err(other(reason));
    }
    // 뒤따르는 주소는 쓰지 않지만 읽어야 다음 자료와 섞이지 않습니다.
    let len = match reply[3] {
        1 => 4,
        4 => 16,
        3 => proxy.read_u8().await?.into(),
        _ => return Err(other("프록시의 답을 읽을 수 없습니다.")),
    };
    proxy.read_exact(&mut vec![0; len + 2]).await?;
    Ok(())
}

/// HTTP CONNECT로 접속을 요청합니다. 로그인은 Basic 방식만 씁니다.
async fn http(proxy: &mut Stream, host: &str, port: u16, user: &str, password: &str) -> Result<(), Refused> {
    const HEADER_LIMIT: usize = 16 << 10;
    let address = if host.contains(':') { format!("[{host}]:{port}") } else { format!("{host}:{port}") };
    let mut request = format!("CONNECT {address} HTTP/1.1\r\nHost: {address}\r\n");
    if !user.is_empty() {
        request += &format!("Proxy-Authorization: Basic {}\r\n", STANDARD.encode(format!("{user}:{password}")));
    }
    proxy.write_all(format!("{request}\r\n").as_bytes()).await?;
    // 머리글 뒤에는 서버의 자료가 바로 이어지므로 한 바이트씩 읽습니다.
    let mut header = Vec::new();
    while !header.ends_with(b"\r\n\r\n") {
        if header.len() >= HEADER_LIMIT {
            return Err(Refused::Other("프록시의 답이 너무 깁니다.".into()));
        }
        header.push(proxy.read_u8().await?);
    }
    let header = String::from_utf8_lossy(&header);
    let status = header.lines().next().unwrap_or_default();
    let code = status.strip_prefix("HTTP/1.").and_then(|s| s.split(' ').nth(1));
    match code {
        Some(code) if code.len() == 3 && code.starts_with('2') => Ok(()),
        Some("407") => Err(Refused::Login),
        Some(_) => Err(Refused::Other(status.chars().filter(|c| !c.is_control()).take(200).collect())),
        None => Err(Refused::Other("HTTP 프록시가 아닙니다.".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 가짜 프록시에게 요청하고 결과, 프록시가 받은 글, 이어서 온 자료를 반환합니다.
    async fn ask(kind: ProxyKind, user: &str, replies: &'static [&'static [u8]]) -> (Result<(), Refused>, Vec<u8>, Vec<u8>) {
        let (ours, mut theirs) = tokio::io::duplex(4096);
        let server = tokio::spawn(async move {
            let mut seen = Vec::new();
            for reply in replies {
                let mut buf = [0; 1024];
                let n = theirs.read(&mut buf).await.unwrap();
                seen.extend_from_slice(&buf[..n]);
                theirs.write_all(reply).await.unwrap();
            }
            seen
        });
        let mut stream: Stream = Box::new(ours);
        let result = match kind {
            ProxyKind::Socks5 => socks(&mut stream, "db.internal", 22, user, "pw").await,
            ProxyKind::Http => http(&mut stream, "db.internal", 22, user, "pw").await,
        };
        let seen = server.await.unwrap();
        let mut rest = Vec::new();
        let _ = stream.read_to_end(&mut rest).await;
        (result, seen, rest)
    }

    #[tokio::test]
    async fn socks_requests() {
        let (result, seen, rest) = ask(ProxyKind::Socks5, "", &[b"\x05\x00", b"\x05\x00\x00\x01\x00\x00\x00\x00\x00\x00SSH-"]).await;
        assert_eq!((result, rest), (Ok(()), b"SSH-".to_vec()));
        assert_eq!(seen, b"\x05\x01\x00\x05\x01\x00\x03\x0bdb.internal\x00\x16");
        const OK: &[u8] = b"\x05\x00\x00\x03\x02ab\x00\x00";
        let (result, seen, _) = ask(ProxyKind::Socks5, "me", &[b"\x05\x02", b"\x01\x00", OK]).await;
        assert_eq!(result, Ok(()));
        assert!(seen.starts_with(b"\x05\x02\x00\x02\x01\x02me\x02pw\x05\x01"));
        let (result, ..) = ask(ProxyKind::Socks5, "me", &[b"\x05\x02", b"\x01\x01"]).await;
        assert_eq!(result, Err(Refused::Login));
        let (result, ..) = ask(ProxyKind::Socks5, "", &[b"\x05\xff"]).await;
        assert_eq!(result, Err(Refused::Login));
        let (result, ..) = ask(ProxyKind::Socks5, "", &[b"\x05\x00", b"\x05\x05\x00\x01"]).await;
        assert_eq!(result, Err(Refused::Other("서버가 접속을 거절했습니다.".into())));
    }

    #[tokio::test]
    async fn http_requests() {
        let (result, seen, rest) = ask(ProxyKind::Http, "me", &[b"HTTP/1.1 200 OK\r\nX: y\r\n\r\nSSH-"]).await;
        assert_eq!((result, rest), (Ok(()), b"SSH-".to_vec()));
        assert_eq!(
            String::from_utf8(seen).unwrap(),
            "CONNECT db.internal:22 HTTP/1.1\r\nHost: db.internal:22\r\nProxy-Authorization: Basic bWU6cHc=\r\n\r\n"
        );
        let (result, ..) = ask(ProxyKind::Http, "", &[b"HTTP/1.1 407 Login\r\n\r\n"]).await;
        assert_eq!(result, Err(Refused::Login));
        let (result, ..) = ask(ProxyKind::Http, "", &[b"HTTP/1.0 502 Bad\r\n\r\n"]).await;
        assert_eq!(result, Err(Refused::Other("HTTP/1.0 502 Bad".into())));
        let (result, ..) = ask(ProxyKind::Http, "", &[b"SSH-2.0-x\r\n\r\n"]).await;
        assert!(matches!(result, Err(Refused::Other(_))));
    }
}
