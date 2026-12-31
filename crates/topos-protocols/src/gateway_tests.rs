// SPDX-License-Identifier: MIT OR Apache-2.0

//! 이 시험 안에서 띄운 가짜 RD Gateway로 인증서 확인, 로그인, 안내문, 오류 안내를 확인합니다.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use futures::{SinkExt as _, StreamExt as _};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, watch};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::crypto::aws_lc_rs;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::Role;
use topos_core::connection::{Known, Secrets};
use topos_core::profile::{Gateway, GatewayLogin};

use crate::Hooks;
use crate::gateway::Gate;
use crate::route::Stream;
use crate::ssh::Failure;
use crate::ssh_auth::{Answer, Prompts};
use crate::trust::{Kind, Question, Trust};

/// 이 시험에만 쓰는 자체 서명 인증서(localhost)와 열쇠입니다.
const CERT: &str = "MIIBlTCCATugAwIBAgIUIuAiq3I/0FqCwg9dPLI0Kgzf1PcwCgYIKoZIzj0EAwIwFDESMBAGA1UEAwwJbG9jYWxob3N0MCAXDTI2MTIzMTExND\
    E1NloYDzIxMjYxMjA3MTE0MTU2WjAUMRIwEAYDVQQDDAlsb2NhbGhvc3QwWTATBgcqhkjOPQIBBggqhkjOPQMBBwNCAAR4CI7laVoakR7m+tM9\
    XbIQXE4inItSbCxpB93jMJNb1aW2cdSBGA8lXGJgb5YJ/XHFrl767Iur8J1fgVdjftOpo2kwZzAdBgNVHQ4EFgQUE/UlGFB9GRtVGT88a70n1Z\
    gvaZAwHwYDVR0jBBgwFoAUE/UlGFB9GRtVGT88a70n1ZgvaZAwDwYDVR0TAQH/BAUwAwEB/zAUBgNVHREEDTALgglsb2NhbGhvc3QwCgYIKoZI\
    zj0EAwIDSAAwRQIhAN6VldH5MgbOgFbgq+Qudv6i6EQh/WidvhPeTwv3pjEZAiAj9fzjF/7fg9JH1sJ0I5rsBsuGfbd1rgkNwMZJvqExNg==";
const KEY: &str = "MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgeF9UPseMfiN8qnYsYLxLXlIuUezkjbACepo3FlxMz6ihRANCAAR4CI7laVoakR\
    7m+tM9XbIQXE4inItSbCxpB93jMJNb1aW2cdSBGA8lXGJgb5YJ/XHFrl767Iur8J1fgVdjftOp";

const LIMIT: Duration = Duration::from_secs(10);

/// 게이트웨이가 할 일입니다.
#[derive(Clone, Default)]
struct Plan {
    /// 있으면 이 사용자와 비밀번호(`사용자:비밀번호`)로 Basic 로그인을 받습니다.
    password: Option<&'static str>,
    status: Option<&'static str>,
    tunnel: u32,
    consent: &'static str,
    channel: u32,
    /// 터널을 만들어 달라는 요청에 이 자료로 답합니다.
    broken: Option<Vec<u8>>,
    /// 터널을 만들어 달라는 요청에 답하지 않습니다.
    silent: bool,
    /// WebSocket을 받지 않고 HTTP 연결 두 개를 씁니다.
    two: bool,
}

/// 연결을 두 개 쓸 때 한쪽에서 받은 패킷의 답을 다른 쪽으로 보냅니다.
type Pair = Arc<(mpsc::UnboundedSender<Vec<u8>>, tokio::sync::Mutex<mpsc::UnboundedReceiver<Vec<u8>>>)>;

type Seen = Arc<Mutex<Vec<String>>>;

fn wide(text: &str) -> Vec<u8> {
    text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

fn narrow(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes(*b)).collect();
    String::from_utf16(&units).unwrap().trim_end_matches('\0').to_owned()
}

fn packet(kind: u16, body: &[u8]) -> Vec<u8> {
    let size = u32::try_from(body.len() + 8).unwrap();
    [&kind.to_le_bytes()[..], &[0, 0], &size.to_le_bytes(), body].concat()
}

/// 머리글이 끝날 때까지 읽어 돌려줍니다.
async fn head(tls: &mut (impl AsyncRead + Unpin)) -> Option<String> {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        head.push(tls.read_u8().await.ok()?);
    }
    String::from_utf8(head).ok()
}

async fn serve(mut tls: impl AsyncRead + AsyncWrite + Unpin, plan: Plan, seen: Seen, pair: Pair) -> Option<()> {
    let log = |text: String| seen.lock().unwrap().push(text);
    let request = loop {
        let request = head(&mut tls).await?;
        let header = |name: &str| request.lines().find_map(|l| l.strip_prefix(name)).map(str::to_owned);
        let authorization = header("authorization: ");
        log(format!("요청 {}", authorization.as_deref().unwrap_or("-")));
        let refusal = match (&plan.password, plan.status) {
            (Some(right), _) if authorization != Some(format!("Basic {}", STANDARD.encode(right))) => {
                "401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"gw\""
            }
            (_, Some(status)) => status,
            _ => break request,
        };
        tls.write_all(format!("HTTP/1.1 {refusal}\r\nContent-Length: 0\r\n\r\n").as_bytes()).await.ok()?;
    };
    if request.starts_with("RDG_IN_DATA") {
        tls.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n").await.ok()?;
        // rdpgw처럼 처음 받은 자료를 버립니다. 다음 요청의 머리글만 들어 있어야 합니다.
        let mut skipped = vec![0; 32_767];
        let n = tls.read(&mut skipped).await.ok()?;
        if !skipped[..n].ends_with(b"\r\n\r\n") {
            log("머리글과 함께 온 자료".into());
        }
        let mut data = Vec::new();
        loop {
            let mut size = Vec::new();
            while !size.ends_with(b"\r\n") {
                size.push(tls.read_u8().await.ok()?);
            }
            let size = usize::from_str_radix(std::str::from_utf8(&size).ok()?.trim(), 16).ok()?;
            let mut chunk = vec![0; size + 2];
            tls.read_exact(&mut chunk).await.ok()?;
            data.extend(&chunk[..size]);
            while data.len() >= 8 {
                let size = u32::from_le_bytes([data[4], data[5], data[6], data[7]]) as usize;
                if data.len() < size {
                    break;
                }
                let packet: Vec<u8> = data.drain(..size).collect();
                if let Some(answer) = respond(&packet, &plan, &seen) {
                    pair.0.send(answer).ok()?;
                }
            }
        }
    }
    if plan.two {
        tls.write_all(b"HTTP/1.1 200 OK\r\n\r\n0123456789").await.ok()?;
        let mut answers = pair.1.lock().await;
        while let Some(answer) = answers.recv().await {
            tls.write_all(&answer).await.ok()?;
        }
        return Some(());
    }
    let key = request.lines().find_map(|l| l.strip_prefix("sec-websocket-key: "))?;
    let accept = derive_accept_key(key.as_bytes());
    let upgrade = format!(
        "HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
    );
    tls.write_all(upgrade.as_bytes()).await.ok()?;
    let mut socket = WebSocketStream::from_raw_socket(tls, Role::Server, None).await;
    while let Some(Ok(message)) = socket.next().await {
        let Message::Binary(data) = message else { continue };
        let Some(answer) = respond(&data, &plan, &seen) else { continue };
        socket.send(Message::Binary(answer.into())).await.ok()?;
    }
    Some(())
}

/// 패킷 하나에 할 답입니다.
fn respond(data: &[u8], plan: &Plan, seen: &Seen) -> Option<Vec<u8>> {
    let log = |text: String| seen.lock().unwrap().push(text);
    let (kind, body) = (u16::from_le_bytes([data[0], data[1]]), &data[8..]);
    Some(match kind {
        // 클라이언트가 알린 로그인 방식을 그대로 받습니다.
        1 => packet(2, &[&[0; 4][..], &[1, 0, 0, 0], &body[4..6]].concat()),
        4 => {
            let paa = body[4] == 1;
            log(format!("토큰 {}", if paa { narrow(&body[10..]) } else { "-".into() }));
            if plan.silent {
                return None;
            }
            let fields = if plan.consent.is_empty() { 0u16 } else { 0x10 };
            let mut body = [&[0, 0][..], &plan.tunnel.to_le_bytes(), &fields.to_le_bytes(), &[0, 0]].concat();
            if fields != 0 {
                let text = wide(plan.consent);
                body.extend(u16::try_from(text.len()).unwrap().to_le_bytes());
                body.extend(text);
            }
            plan.broken.clone().unwrap_or_else(|| packet(5, &body))
        }
        6 => packet(7, &[0; 8]),
        8 => {
            log(format!("서버 {}:{}", narrow(&body[8..]), u16::from_le_bytes([body[2], body[3]])));
            packet(9, &[&plan.channel.to_le_bytes()[..], &[0; 4]].concat())
        }
        // 받은 자료를 그대로 돌려줍니다.
        10 => data.to_vec(),
        _ => return None,
    })
}

/// 가짜 게이트웨이의 포트와, 그 게이트웨이가 받은 것입니다.
async fn gateway(plan: Plan) -> (u16, Seen) {
    let der = |text: &str| STANDARD.decode(text).unwrap();
    let config = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![CertificateDer::from(der(CERT))], PrivateKeyDer::Pkcs8(der(KEY).into()))
        .unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Seen::default();
    let kept = seen.clone();
    let (answers, answered) = mpsc::unbounded_channel();
    let pair = Pair::new((answers, answered.into()));
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            let (acceptor, plan, seen, pair) = (acceptor.clone(), plan.clone(), seen.clone(), pair.clone());
            tokio::spawn(async move {
                if let Ok(tls) = acceptor.accept(tcp).await {
                    serve(tls, plan, seen, pair).await;
                }
            });
        }
    });
    (port, kept)
}

fn gate(port: u16, login: GatewayLogin, secret: &str) -> Gate {
    let secrets: Known = Secrets::password(secret.into()).into();
    (Gateway { host: "127.0.0.1".into(), port, login }, secrets).into()
}

/// 묻지 않고 허용하며 사용자의 자료 폴더에 아무것도 남기지 않습니다.
fn trusting() -> Hooks {
    let file = std::env::temp_dir().join("topos-gateway-tests-no-such-file.json");
    Hooks { trust: Trust::with_file(file, None), ..Default::default() }
}

async fn open(gate: &Gate, hooks: &Hooks) -> Result<Stream, Failure> {
    let (asking, _paused) = watch::channel(false);
    let opened = gate.open("사내-pc", 3389, (r"CORP\kim", "rdp-password"), hooks, &asking);
    let result = tokio::time::timeout(LIMIT, opened).await.expect("끝나지 않음");
    assert!(!*asking.borrow(), "제한 시간을 멈춘 채로 끝남");
    result
}

fn log(seen: &Seen) -> Vec<String> {
    std::mem::take(&mut seen.lock().unwrap())
}

/// 연결하지 못한 이유와, 다시 시도해도 소용없는지입니다.
fn refusal(result: Result<Stream, Failure>) -> (String, bool) {
    let Failure { text, refused } = result.err().expect("접속됨");
    (text, refused)
}

#[tokio::test]
async fn a_token_opens_a_tunnel_that_carries_data() {
    for two in [false, true] {
        let (port, seen) = gateway(Plan { two, ..Default::default() }).await;
        let mut stream = open(&gate(port, GatewayLogin::Web, "토큰.값"), &trusting()).await.map_err(|e| e.text).unwrap();
        assert_eq!(log(&seen), &["요청 -", "요청 -", "토큰 토큰.값", "서버 사내-pc:3389"][usize::from(!two)..], "연결 두 개: {two}");
        // 한 번에 보낼 수 있는 크기보다 큰 자료입니다.
        let sent: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let (mut reader, mut writer) = tokio::io::split(&mut stream);
        let mut got = vec![0; sent.len()];
        let (wrote, read) = tokio::join!(writer.write_all(&sent), reader.read_exact(&mut got));
        wrote.unwrap();
        read.unwrap();
        assert!(got == sent, "받은 자료가 다름");
    }
}

#[tokio::test]
async fn nothing_is_sent_before_the_certificate_is_trusted() {
    let (port, seen) = gateway(Plan::default()).await;
    let file = std::env::temp_dir().join(format!("topos-gateway-{}.json", std::process::id()));
    for agree in [false, true] {
        let (tx, mut rx) = mpsc::unbounded_channel::<Question>();
        let hooks = Hooks { trust: Trust::with_file(file.clone(), Some(tx)), ..Default::default() };
        let (asked_seen, asked) = (seen.clone(), async move {
            let question = rx.recv().await.unwrap();
            assert_eq!((question.kind, &*question.host, question.port), (Kind::Gateway, "127.0.0.1", port));
            question.answer.send(agree).unwrap();
            // 저장한 뒤에는 묻지 않습니다.
            rx
        });
        let gate = gate(port, GatewayLogin::Web, "토큰");
        let (result, mut rx) = tokio::join!(open(&gate, &hooks), async {
            let rx = asked.await;
            assert_eq!(log(&asked_seen), [""; 0], "허락하기 전에 보냄");
            rx
        });
        if agree {
            assert!(result.is_ok() && open(&gate, &hooks).await.is_ok());
            assert!(rx.try_recv().is_err());
        } else {
            let (text, refused) = refusal(result);
            assert!(refused && text.contains("신뢰하지 않아"), "{text}");
            assert_eq!(log(&seen), [""; 0]);
        }
    }
    // 지켜보는 사람이 없으면 처음 보는 인증서를 거절합니다.
    let hooks = Hooks { trust: Trust::with_file(file.with_extension("none"), None).quiet(), ..Default::default() };
    assert!(refusal(open(&gate(port, GatewayLogin::Web, "토큰"), &hooks).await).1);
    std::fs::remove_file(file).unwrap();
}

#[tokio::test]
async fn a_wrong_password_is_asked_again_only_for_its_own_account() {
    let (port, seen) = gateway(Plan { password: Some("gwuser:right"), ..Default::default() }).await;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let hooks = Hooks { prompts: Prompts::new(tx, None), ..trusting() };
    let own = gate(port, GatewayLogin::Account { user: "gwuser".into() }, "");
    let answers = async {
        let mut errors = Vec::new();
        for value in ["wrong", "right"] {
            let prompt = rx.recv().await.unwrap();
            assert_eq!(prompt.account, format!("RD Gateway gwuser@127.0.0.1:{port}"));
            errors.push(prompt.error);
            let _ = prompt.answer.send(Answer { values: vec![value.into()], keep: false });
        }
        errors
    };
    let (result, errors) = tokio::join!(open(&own, &hooks), answers);
    assert!(result.is_ok());
    assert!(errors[0].is_none() && errors[1].as_ref().is_some_and(|e| e.contains("맞지 않습니다")), "{errors:?}");
    // 알게 된 값은 다시 접속할 때 씁니다.
    assert_eq!(own.secrets.get().password, "right");
    assert!(open(&own, &hooks).await.is_ok() && rx.try_recv().is_err());

    // 다른 계정의 비밀번호는 RDP 서버의 것을 쓰지 않고, 같은 계정은 다시 묻지 않고 한 번만 시도합니다.
    let basic = |text: &str| format!("요청 Basic {}", STANDARD.encode(text));
    assert!(!log(&seen).iter().any(|line| line.contains(&STANDARD.encode("rdp-password")[..12])));
    let (text, refused) = refusal(open(&gate(port, GatewayLogin::Same, ""), &hooks).await);
    assert!(refused && text.contains("맞지 않습니다"), "{text}");
    assert_eq!(log(&seen), ["요청 -".to_owned(), basic(r"CORP\kim:rdp-password")]);
}

#[tokio::test]
async fn the_consent_message_is_shown_once() {
    let (port, seen) = gateway(Plan { consent: "회사 자산입니다.", ..Default::default() }).await;
    let gate = gate(port, GatewayLogin::Web, "토큰");
    // 물을 수 없으면 대신 동의하지 않습니다.
    let (text, refused) = refusal(open(&gate, &trusting()).await);
    assert!(refused && text.contains("동의하지 않아"), "{text}");
    assert_eq!(log(&seen), ["요청 -", "토큰 토큰"]);

    let (tx, mut rx) = mpsc::unbounded_channel();
    let hooks = Hooks { prompts: Prompts::new(tx, None), ..trusting() };
    for agree in [false, true] {
        let (result, ()) = tokio::join!(open(&gate, &hooks), async {
            let prompt = rx.recv().await.unwrap();
            assert_eq!((&*prompt.text, prompt.fields.len()), ("회사 자산입니다.", 0));
            if agree {
                let _ = prompt.answer.send(Answer { values: Vec::new(), keep: false });
            }
        });
        assert_eq!(result.is_ok(), agree);
    }
    assert!(open(&gate, &hooks).await.is_ok() && rx.try_recv().is_err());
}

#[tokio::test]
async fn refusals_are_explained_in_words() {
    let plan = |tunnel, channel| Plan { tunnel, channel, ..Default::default() };
    let http = |status| Plan { status: Some(status), ..Default::default() };
    let cases = [
        (plan(0x8007_59F8, 0), "만료됐거나", true, true),
        (plan(0x8007_59DB, 0), "게이트웨이를 쓸 권한이 없습니다", true, true),
        (plan(0x59E6, 0), "최대 접속 수", false, true),
        (plan(0x1234, 0), "0x00001234", false, true),
        (plan(0, 0x8007_59DA), "허락하지 않았습니다", true, false),
        (plan(0, 0x8007_59DD), "사내-pc:3389에 접속하지 못했습니다", false, false),
        (http("404 Not Found"), "RD Gateway가 없습니다", true, false),
        (http("503 Service Unavailable"), "HTTP 503", false, false),
        (Plan { password: Some("a:b"), ..Default::default() }, "웹 로그인을 받지 않습니다", true, false),
        // 길이가 틀린 자료와 끊긴 연결에 앱이 멈추지 않아야 합니다.
        (Plan { broken: Some(packet(5, &[0; 3])), ..Default::default() }, "접속하지 못했습니다", false, false),
        (Plan { broken: Some(vec![5, 0, 0, 0, 1, 0, 0, 0]), ..Default::default() }, "접속하지 못했습니다", false, false),
        (Plan { broken: Some(vec![0xff; 40]), ..Default::default() }, "접속하지 못했습니다", false, false),
    ];
    for (plan, expected, refused, forgets) in cases {
        let (port, _) = gateway(plan).await;
        let gate = gate(port, GatewayLogin::Web, "토큰");
        let (text, stop) = refusal(open(&gate, &trusting()).await);
        assert!(text.contains(expected) && text.contains(&format!("127.0.0.1:{port}")), "{expected}: {text}");
        assert_eq!((stop, gate.secrets.get().password.is_empty()), (refused, forgets), "{text}");
    }
    // 아무도 듣지 않는 포트입니다.
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let (text, refused) = refusal(open(&gate(port, GatewayLogin::Web, "토큰"), &trusting()).await);
    assert!(!refused && text.contains("접속하지 못했습니다"), "{text}");
}

/// 게이트웨이가 답하지 않아도 그만둘 수 있고, 그만두면 연결도 닫힙니다.
#[tokio::test]
async fn a_silent_gateway_can_be_given_up() {
    let (port, seen) = gateway(Plan { silent: true, ..Default::default() }).await;
    let gate = gate(port, GatewayLogin::Web, "토큰");
    let (asking, paused) = watch::channel(false);
    let hooks = trusting();
    let opening = gate.open("pc", 3389, ("", ""), &hooks, &asking);
    assert!(tokio::time::timeout(Duration::from_secs(1), opening).await.is_err());
    assert_eq!(log(&seen), ["요청 -", "토큰 토큰"]);
    assert!(!*paused.borrow());
}
