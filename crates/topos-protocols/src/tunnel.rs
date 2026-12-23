// SPDX-License-Identifier: MIT OR Apache-2.0

//! SSH 터널을 실행합니다.

use std::io::{Error, ErrorKind};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Duration;

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _, copy_bidirectional};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;
use topos_core::tunnel::{Tunnel, TunnelKind};

use crate::ssh::Client;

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
