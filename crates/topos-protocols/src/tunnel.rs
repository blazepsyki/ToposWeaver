// SPDX-License-Identifier: MIT OR Apache-2.0

//! SSH 터널을 실행합니다.

use std::io::{Error, ErrorKind};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _, copy_bidirectional};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;
use topos_core::tunnel::{Tunnel, TunnelKind};

use crate::route::Route;
use crate::ssh::{Client, CloseOnDrop, Failure, Login};
use crate::ssh_auth::Prompts;
use crate::trust::Trust;

/// 이 컴퓨터에서 받은 연결의 수입니다. 서버가 연 포트는 세지 않습니다.
#[derive(Default)]
pub struct Traffic {
    pub open: AtomicU64,
    pub total: AtomicU64,
}

struct Open(Arc<Traffic>);

impl Open {
    fn new(traffic: &Arc<Traffic>) -> Self {
        traffic.open.fetch_add(1, Relaxed);
        traffic.total.fetch_add(1, Relaxed);
        Self(traffic.clone())
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        self.0.open.fetch_sub(1, Relaxed);
    }
}

/// 터널이 켜져 있는 동안의 상태입니다.
#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Open,
    /// 이 이유로 끊겼거나 접속하지 못했고, 적힌 초가 지나면 다시 연결합니다.
    Waiting(String, u64),
}

/// 터널을 켜고, 끊기면 다시 연결합니다. 끝낼 때만 이유를 반환하며, 버리면 연결도 끊습니다.
///
/// 처음 켤 때 실패하면 바로 끝냅니다. `unattended`이면 사용자가 지켜보지 않으므로 묻지 않고, 네트워크가 아직
/// 연결되지 않았을 수 있으므로 접속이 될 때까지 기다립니다. 다시 연결할 때도 묻지 않습니다.
pub async fn keep(
    access: Access,
    tunnel: Tunnel,
    unattended: bool,
    traffic: Arc<Traffic>,
    report: impl Fn(Status),
) -> String {
    /// 다시 연결하기까지 기다리는 초입니다. 마지막 값을 되풀이합니다.
    const WAITS: [u64; 6] = [1, 2, 5, 10, 30, 60];
    const UNIT: Duration = if cfg!(test) { Duration::from_millis(20) } else { Duration::from_secs(1) };
    /// 이만큼 이어진 연결이 끊기면 기다리는 시간을 처음부터 다시 셉니다.
    const STEADY: Duration = Duration::from_secs(30);
    /// 다시 로그인하지 못하면 이만큼만 시도합니다. 계정이 잠기는 것을 막습니다.
    const REFUSALS: usize = 3;
    let Access { mut login, route, trust, prompts } = access;
    if login.keepalive == 0 {
        // 확인하지 않으면 네트워크가 끊긴 것을 알 수 없습니다.
        login.keepalive = 30;
    }
    let (mut opened, mut refusals, mut tries) = (false, 0, 0);
    loop {
        let quiet = unattended || opened;
        let (trust, prompts) =
            if quiet { (trust.quiet(), prompts.quiet()) } else { (trust.clone(), prompts.clone()) };
        let reason = match Client::try_connect(login.clone(), route.clone(), trust, prompts).await {
            Ok(client) => {
                let mut since = None;
                let client = CloseOnDrop(client);
                let ready = || {
                    since = Some(Instant::now());
                    report(Status::Open);
                };
                let reason = run(client.0.clone(), tunnel.clone(), traffic.clone(), ready).await;
                match since {
                    Some(since) => {
                        (opened, refusals) = (true, 0);
                        if since.elapsed() > STEADY {
                            tries = 0;
                        }
                    }
                    // 포트를 열지 못했습니다. 끊긴 직후에는 서버가 전의 포트를 아직 붙잡고 있을 수 있습니다.
                    None if !opened => return reason,
                    None => {}
                }
                reason
            }
            Err(Failure { text, refused }) => {
                refusals += usize::from(refused);
                if !quiet || refused && (!opened || refusals >= REFUSALS) {
                    return text;
                }
                text
            }
        };
        let wait = WAITS[tries.min(WAITS.len() - 1)];
        tries += 1;
        log::info!("[TUNNEL] {}: {reason} {wait}초 뒤 다시 연결합니다.", tunnel.name);
        report(Status::Waiting(reason, wait));
        tokio::time::sleep(UNIT * wait as u32).await;
    }
}

/// 터널이 거치는 서버에 접속할 때 쓰는 값입니다.
#[derive(Clone)]
pub struct Access {
    pub login: Login,
    pub route: Route,
    pub trust: Trust,
    pub prompts: Prompts,
}

/// SSH 연결이 끊길 때까지 터널을 유지하고 끝난 이유를 반환합니다. 버리면 열린 연결도 모두 끊습니다.
/// 포트를 열면 `ready`를 한 번 부릅니다.
pub async fn run(client: Client, tunnel: Tunnel, traffic: Arc<Traffic>, ready: impl FnOnce()) -> String {
    let closed = async {
        while !client.is_closed() {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        "SSH 연결이 끊겼습니다.".to_owned()
    };
    let work = async {
        if tunnel.kind == TunnelKind::Remote {
            let target = (tunnel.target_host.clone(), tunnel.target_port);
            match client.listen_on_server(&tunnel.listen_host, tunnel.listen_port, target).await {
                Ok(_) => ready(),
                Err(e) => return e,
            }
            return std::future::pending().await;
        }
        let listener = match TcpListener::bind((tunnel.listen_host.as_str(), tunnel.listen_port)).await {
            Ok(listener) => listener,
            Err(e) => {
                return match e.kind() {
                    ErrorKind::AddrInUse => format!("{} 포트를 이미 다른 프로그램이 쓰고 있습니다.", tunnel.listen_port),
                    _ => format!("{} 포트를 열지 못했습니다: {e}", tunnel.listen_port),
                };
            }
        };
        ready();
        let mut connections = JoinSet::new();
        loop {
            tokio::select! {
                Some(_) = connections.join_next() => {}
                accepted = listener.accept() => match accepted {
                    Ok((tcp, _)) => {
                        let (client, tunnel, open) = (client.clone(), tunnel.clone(), Open::new(&traffic));
                        connections.spawn(async move {
                            let _open = open;
                            if let Err(e) = serve(client, tunnel, tcp).await {
                                log::info!("[TUNNEL] {e}");
                            }
                        });
                    }
                    Err(e) => {
                        log::warn!("[TUNNEL] 연결을 받지 못했습니다: {e}");
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                },
            }
        }
    };
    tokio::select! {
        reason = closed => reason,
        reason = work => reason,
    }
}

async fn serve(client: Client, tunnel: Tunnel, mut tcp: TcpStream) -> Result<(), String> {
    let _ = tcp.set_nodelay(true);
    let channel = if tunnel.kind == TunnelKind::Dynamic {
        const HANDSHAKE: Duration = Duration::from_secs(10);
        let asked = tokio::time::timeout(HANDSHAKE, socks_request(&mut tcp)).await;
        let (host, port) = asked.map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
        let opened = client.open_tcp(&host, port).await;
        // 0은 성공, 5는 연결 거절입니다. 뒤의 주소는 쓰이지 않습니다.
        let code = if opened.is_ok() { 0 } else { 5 };
        tcp.write_all(&[5, code, 0, 1, 0, 0, 0, 0, 0, 0]).await.map_err(|e| e.to_string())?;
        opened.map_err(|e| format!("{host}:{port}: {e}"))?
    } else {
        let opened = client.open_tcp(&tunnel.target_host, tunnel.target_port).await;
        opened.map_err(|e| format!("{}:{}: {e}", tunnel.target_host, tunnel.target_port))?
    };
    // 한쪽이 연결을 끊는 것은 정상적인 끝입니다.
    let _ = copy_bidirectional(&mut channel.into_stream(), &mut tcp).await;
    Ok(())
}

/// SOCKS5(RFC 1928) 요청을 읽습니다. 인증 없는 CONNECT만 받습니다.
async fn socks_request(tcp: &mut (impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin)) -> std::io::Result<(String, u16)> {
    let invalid = |text| Error::new(ErrorKind::InvalidData, text);
    let [version, methods] = read(tcp).await?;
    if version != 5 {
        return Err(invalid("SOCKS5 요청이 아닙니다."));
    }
    let mut offered = vec![0; methods.into()];
    tcp.read_exact(&mut offered).await?;
    if !offered.contains(&0) {
        tcp.write_all(&[5, 0xff]).await?;
        return Err(invalid("인증이 필요한 SOCKS5 요청은 지원하지 않습니다."));
    }
    tcp.write_all(&[5, 0]).await?;
    let [_, command, _, address] = read(tcp).await?;
    let host = match address {
        1 => Ipv4Addr::from(read::<4>(tcp).await?).to_string(),
        4 => Ipv6Addr::from(read::<16>(tcp).await?).to_string(),
        3 => {
            let [len] = read(tcp).await?;
            let mut name = vec![0; len.into()];
            tcp.read_exact(&mut name).await?;
            String::from_utf8(name).map_err(|_| invalid("주소를 읽을 수 없습니다."))?
        }
        _ => {
            tcp.write_all(&[5, 8, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
            return Err(invalid("알 수 없는 주소 형식입니다."));
        }
    };
    let port = u16::from_be_bytes(read(tcp).await?);
    if command != 1 {
        tcp.write_all(&[5, 7, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
        return Err(invalid("CONNECT가 아닌 SOCKS5 요청은 지원하지 않습니다."));
    }
    Ok((host, port))
}

async fn read<const N: usize>(from: &mut (impl tokio::io::AsyncRead + Unpin)) -> std::io::Result<[u8; N]> {
    let mut bytes = [0; N];
    from.read_exact(&mut bytes).await?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn ask(request: &[u8]) -> (std::io::Result<(String, u16)>, Vec<u8>) {
        let (mut browser, mut proxy) = tokio::io::duplex(1024);
        browser.write_all(request).await.unwrap();
        browser.shutdown().await.unwrap();
        let result = socks_request(&mut proxy).await;
        drop(proxy);
        let mut reply = Vec::new();
        browser.read_to_end(&mut reply).await.unwrap();
        (result, reply)
    }

    #[tokio::test]
    async fn socks_addresses() {
        let (got, reply) = ask(b"\x05\x02\x00\x02\x05\x01\x00\x03\x0bexample.com\x01\xbb").await;
        assert_eq!((got.unwrap(), reply), (("example.com".into(), 443), vec![5, 0]));
        let (got, _) = ask(b"\x05\x01\x00\x05\x01\x00\x01\x0a\x00\x00\x01\x00\x50").await;
        assert_eq!(got.unwrap(), ("10.0.0.1".into(), 80));
        let v6 = [&b"\x05\x01\x00\x05\x01\x00\x04"[..], &[0; 15], &[1, 0, 80]].concat();
        assert_eq!(ask(&v6).await.0.unwrap(), ("::1".into(), 80));
    }

    #[tokio::test]
    async fn socks_refusals() {
        assert!(ask(b"\x04\x01").await.0.is_err());
        let (got, reply) = ask(b"\x05\x01\x02").await;
        assert!(got.is_err() && reply == [5, 0xff]);
        // BIND 요청은 거절합니다.
        let (got, reply) = ask(b"\x05\x01\x00\x05\x02\x00\x01\x0a\x00\x00\x01\x00\x50").await;
        assert!(got.is_err() && reply[2..4] == [5, 7]);
        assert!(ask(b"\x05\x01\x00\x05\x01").await.0.is_err());
    }
}
