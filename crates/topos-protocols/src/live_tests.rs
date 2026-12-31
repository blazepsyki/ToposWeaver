// SPDX-License-Identifier: MIT OR Apache-2.0

//! 실제 서버에 접속하는 시험입니다. 서버가 필요하므로 기본으로는 실행하지 않습니다.
//! 준비와 실행 방법은 prototypes/README.md의 "제품 연결 코드 시험"에 있습니다.

use std::time::Duration;

use futures::{stream::BoxStream, StreamExt};
use tokio::sync::mpsc::UnboundedSender;

use topos_core::connection::{ConnectionEvent, ConnectionInput, RemoteInput, RemoteMouseButton, Secrets};
use topos_core::display::FrameUpdate;
use topos_core::profile::{Gateway, GatewayLogin, Target};
use topos_core::rdp_file::{self, RdpFile};
use topos_core::settings::SettingsData;

use crate::Hooks;
use crate::route::{Hop, Route};
use crate::ssh::Login;
use crate::ssh_auth::{Answer, Prompt, Prompts};
use crate::trust::{Kind, Question, Trust};

pub(crate) fn env(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.to_owned())
}

pub(crate) fn port(name: &str, default: &str) -> u16 {
    env(name, default).parse().unwrap()
}

struct Client {
    events: BoxStream<'static, ConnectionEvent>,
    input: Option<UnboundedSender<ConnectionInput>>,
    text: String,
    frames: usize,
    clipboard: Option<String>,
    screen: (usize, usize, Vec<u8>),
    ended: Option<String>,
}

impl Client {
    fn new(events: BoxStream<'static, ConnectionEvent>, w: usize, h: usize) -> Self {
        Self { events, input: None, text: String::new(), frames: 0, clipboard: None, screen: (w, h, vec![0; w * h * 4]), ended: None }
    }

    /// `done`이 참이 되거나 연결이 끝나거나 제한 시간이 지날 때까지 이벤트를 처리합니다.
    async fn run_until(&mut self, limit: Duration, done: impl Fn(&Self) -> bool) -> bool {
        let deadline = tokio::time::Instant::now() + limit;
        while !done(self) && self.ended.is_none() {
            let Ok(event) = tokio::time::timeout_at(deadline, self.events.next()).await else { break };
            match event {
                Some(ConnectionEvent::Connected(tx)) => self.input = Some(tx),
                Some(ConnectionEvent::Data(d)) => self.text.push_str(&String::from_utf8_lossy(&d)),
                Some(ConnectionEvent::Frames(f, _)) => f.into_iter().for_each(|f| self.draw(f)),
                Some(ConnectionEvent::Clipboard(text)) => self.clipboard = Some(text),
                Some(ConnectionEvent::Signals(_)) => {}
                Some(ConnectionEvent::Error(e)) => self.ended = Some(e),
                Some(ConnectionEvent::Reconnecting(_)) => self.input = None,
                Some(ConnectionEvent::Disconnected) | None => self.ended = Some("disconnected".to_owned()),
            }
        }
        done(self)
    }

    /// 받은 글의 끝부분만 찾습니다. 전체를 매번 찾으면 대량 출력에서 시험이 느려집니다.
    fn tail_has(&self, s: &str) -> bool {
        let t = self.text.as_bytes();
        t[t.len().saturating_sub(300)..].windows(s.len()).any(|w| w == s.as_bytes())
    }

    fn draw(&mut self, update: FrameUpdate) {
        self.frames += 1;
        let (x, y, w, h, rgba) = match update {
            FrameUpdate::Full { width, height, rgba } => {
                self.screen = (width.into(), height.into(), rgba);
                return;
            }
            FrameUpdate::Rect { x, y, width, height, rgba } => {
                (usize::from(x), usize::from(y), usize::from(width), usize::from(height), rgba)
            }
        };
        let (sw, sh, data) = &mut self.screen;
        assert!(x + w <= *sw && y + h <= *sh, "화면 밖 갱신: {x},{y} {w}x{h}");
        for row in 0..h {
            let at = ((y + row) * *sw + x) * 4;
            data[at..at + w * 4].copy_from_slice(&rgba[row * w * 4..(row + 1) * w * 4]);
        }
    }

    /// 화면에 나타난 색의 수입니다. 빈 화면과 실제 화면을 구분합니다.
    fn colors(&self) -> usize {
        self.screen.2.as_chunks::<4>().0.iter().map(|p| [p[0], p[1], p[2]]).collect::<std::collections::HashSet<_>>().len()
    }

    /// `TOPOS_TEST_SHOTS` 폴더가 지정되면 화면을 저장합니다.
    fn shot(&self, name: &str) {
        let Ok(dir) = std::env::var("TOPOS_TEST_SHOTS") else { return };
        let (w, h, data) = &self.screen;
        let mut out = format!("P6 {w} {h} 255\n").into_bytes();
        out.extend(data.as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]));
        std::fs::write(std::path::Path::new(&dir).join(format!("{name}.ppm")), out).unwrap();
    }

    fn send(&self, input: ConnectionInput) {
        self.input.as_ref().expect("연결되지 않음").send(input).unwrap();
    }

    fn key(&self, code: u8, extended: bool) {
        for down in [true, false] {
            self.send(ConnectionInput::RemoteInput(RemoteInput::KeyboardScancode { code, extended, down }));
        }
    }

    fn click(&self, x: u16, y: u16) {
        self.send(ConnectionInput::RemoteInput(RemoteInput::MouseMove { x, y }));
        for down in [true, false] {
            self.send(ConnectionInput::RemoteInput(RemoteInput::MouseButton { button: RemoteMouseButton::Left, down }));
        }
    }
}

pub(crate) fn login(user: &str, password: &str) -> Login {
    let settings = SettingsData { ssh_keepalive: "30".into(), ssh_use_agent: false, ..Default::default() };
    let (host, port) = (env("TOPOS_TEST_HOST", "127.0.0.1"), port("TOPOS_TEST_SSH_PORT", "33822"));
    Login::new(host, port, user.to_owned(), Secrets::password(password.to_owned()).into(), &settings)
}

/// 묻지 않고 허용하며 사용자의 자료 폴더에 아무것도 남기지 않습니다.
pub(crate) fn trust() -> Trust {
    Trust::with_file(std::env::temp_dir().join("topos-live-tests-no-such-file.json"), None)
}

fn ssh(user: &str, password: &str) -> Client {
    let hooks = Hooks { trust: trust(), ..Default::default() };
    let events =
        super::ssh::connect_and_subscribe(login(user, password), "xterm-256color".to_owned(), hooks);
    Client::new(events, 0, 0)
}

const WAIT: Duration = Duration::from_secs(15);

#[tokio::test(flavor = "multi_thread")]
#[ignore = "실제 SSH 서버가 필요합니다"]
async fn ssh_shell_resize_and_bulk_output() {
    let mut c = ssh(&env("TOPOS_TEST_USER", "tester"), &std::env::var("TOPOS_TEST_PASSWORD").unwrap());
    assert!(c.run_until(WAIT, |c| c.input.is_some()).await, "연결 실패: {:?}", c.ended);

    c.send(ConnectionInput::Resize { cols: 101, rows: 37 });
    c.send(ConnectionInput::Data(b"stty size; echo HAN-$((40+2))-\xed\x95\x9c\n".to_vec()));
    assert!(c.run_until(WAIT, |c| c.text.contains("37 101") && c.text.contains("HAN-42-한")).await, "{:?}", c.text);

    // 수신 창(2MiB)보다 많이 받아 흐름 제어를 확인합니다.
    c.text.clear();
    c.send(ConnectionInput::Data(b"head -c 6000000 /dev/zero | tr '\\0' x; echo; echo END-$((1+1))\n".to_vec()));
    assert!(c.run_until(Duration::from_secs(25), |c| c.tail_has("END-2")).await, "대량 출력이 {}바이트에서 멈춤", c.text.len());
    assert!(c.text.matches('x').count() >= 6_000_000);

    // 보내는 양도 수신 창보다 크게 하고, 되돌아오는 글자를 함께 받습니다.
    c.text.clear();
    c.send(ConnectionInput::Data(b"cat | wc -c\n".to_vec()));
    let mut paste = [&[b'p'; 99][..], b"\n"].concat().repeat(30_000);
    paste.push(4); // Ctrl+D
    c.send(ConnectionInput::Data(paste));
    c.send(ConnectionInput::Data(b"echo END-$((1+2))\n".to_vec()));
    assert!(c.run_until(Duration::from_secs(25), |c| c.tail_has("END-3")).await, "붙여넣기가 멈춤: {}바이트 수신", c.text.len());
    assert!(c.text.contains("\n3000000\r"), "서버가 받은 크기가 다름: {:?}", &c.text[c.text.len() - 200..]);

    c.send(ConnectionInput::Data(b"exit\n".to_vec()));
    assert!(c.run_until(WAIT, |c| c.ended.is_some()).await, "종료되지 않음");
    assert_eq!(c.ended.as_deref(), Some("disconnected"), "정상 종료를 오류로 알림");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "실제 SSH 서버가 필요합니다"]
async fn ssh_tells_when_the_server_dies() {
    let mut c = ssh(&env("TOPOS_TEST_USER", "tester"), &std::env::var("TOPOS_TEST_PASSWORD").unwrap());
    assert!(c.run_until(WAIT, |c| c.input.is_some()).await, "연결 실패: {:?}", c.ended);
    c.send(ConnectionInput::Data(b"kill -9 $PPID\n".to_vec()));
    assert!(c.run_until(WAIT, |c| c.ended.is_some()).await, "종료되지 않음");
    assert_eq!(c.ended.as_deref(), Some(super::ssh::LOST));
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "실제 SSH 서버가 필요합니다"]
async fn ssh_wrong_password_is_rejected() {
    let mut c = ssh(&env("TOPOS_TEST_USER", "tester"), "wrong-password");
    c.run_until(WAIT, |_| false).await;
    assert!(c.input.is_none());
    assert_eq!(c.ended.as_deref(), Some("사용자 이름이나 비밀번호가 맞지 않습니다."));
}

/// WSL의 SSH 서버를 거치는 길입니다. 시험 서버들이 한 WSL에 있으므로 주소는 그대로 씁니다.
pub(crate) fn through_ssh() -> Hooks {
    let gateway = login(&env("TOPOS_TEST_USER", "tester"), &std::env::var("TOPOS_TEST_PASSWORD").unwrap());
    Hooks { trust: trust(), route: Route(vec![Hop::Ssh(Box::new(gateway))]), ..Default::default() }
}

fn direct() -> Hooks {
    Hooks { trust: trust(), ..Default::default() }
}

fn rdp(port: u16, w: u16, h: u16, graphics_pipeline: bool, hooks: Hooks) -> Client {
    let settings = SettingsData { rdp_graphics_pipeline: graphics_pipeline, ..Default::default() };
    rdp_with(port, (w, h), &std::env::var("TOPOS_TEST_PASSWORD").unwrap_or_default(), &settings, hooks)
}

fn rdp_with(port: u16, size: (u16, u16), password: &str, settings: &SettingsData, hooks: Hooks) -> Client {
    rdp_as(&env("TOPOS_TEST_USER", "tester"), port, size, password, settings, hooks)
}

fn rdp_as(user: &str, port: u16, (width, height): (u16, u16), password: &str, settings: &SettingsData, hooks: Hooks) -> Client {
    let (host, user) = (env("TOPOS_TEST_HOST", "127.0.0.1"), user.to_owned());
    let login = super::rdp::Login { host, port, user, password: password.to_owned(), width, height, gateway: None };
    let events = super::rdp::connect_and_subscribe(login, settings.into(), None, None, hooks);
    Client::new(events, width.into(), height.into())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "실제 RDP 서버가 필요합니다"]
async fn rdp_draws_and_accepts_input() {
    rdp_session("rdp-gfx", rdp_on(true, direct())).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "실제 RDP와 SSH 서버가 필요합니다"]
async fn rdp_goes_through_a_gateway() {
    rdp_session("rdp-gateway", rdp_on(true, through_ssh())).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "실제 RDP 서버가 필요합니다"]
async fn rdp_draws_without_the_graphics_pipeline() {
    rdp_session("rdp", rdp_on(false, direct())).await;
}

fn rdp_on(graphics_pipeline: bool, hooks: Hooks) -> Client {
    rdp(port("TOPOS_TEST_RDP_PORT", "33890"), 1280, 720, graphics_pipeline, hooks)
}

/// 시험용 게이트웨이에 웹 로그인해 `server`에 접속할 파일을 받습니다.
fn web_login(server: &str) -> RdpFile {
    let distro = env("TOPOS_TEST_DISTRO", "topos-rdp-test");
    let out = std::process::Command::new("wsl").args(["-d", &distro, "-u", "root", "--", "rdgw-file", server]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    rdp_file::parse(&String::from_utf8(out.stdout).unwrap()).unwrap()
}

/// 게이트웨이를 거쳐 접속합니다. `secret`은 게이트웨이의 토큰이나 비밀번호입니다.
fn rdp_behind(target: &Target, secret: &str, password: &str, settings: &SettingsData, hooks: Hooks) -> Client {
    let Target::Rdp { host, port, user, gateway: Some(gateway), .. } = target.clone() else { panic!("{target:?}") };
    let gateway = Some((gateway, Secrets::password(secret.to_owned()).into()).into());
    let login = super::rdp::Login { host, port, user, password: password.to_owned(), width: 1280, height: 720, gateway };
    Client::new(super::rdp::connect_and_subscribe(login, settings.into(), None, None, hooks), 1280, 720)
}

fn ntlm(login: GatewayLogin, host: &str, port: u16) -> Target {
    let gateway = Some(Gateway { host: "localhost".into(), port: super::live_tests::port("TOPOS_TEST_RDGW_NTLM_PORT", "33444"), login });
    Target::Rdp { host: host.into(), port, user: "tester".into(), width: 0, height: 0, gateway }
}

/// 웹 로그인으로 받은 토큰으로 접속합니다. 서버의 이름은 게이트웨이가 찾고, 게이트웨이까지 SSH를 거칠 수도 있습니다.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "prototypes/wsl-server/rdgw.sh로 만든 RD Gateway가 필요합니다"]
async fn rdgw_takes_a_web_login() {
    let (password, settings) = (std::env::var("TOPOS_TEST_PASSWORD").unwrap(), SettingsData::default());
    for (name, server, hooks) in
        [("rdgw-web", "127.0.0.1:33890", direct()), ("rdgw-name", "rdp.topos:33890", direct()), ("rdgw-ssh", "rdp.topos:33890", through_ssh())]
    {
        let file = web_login(server);
        rdp_session(name, rdp_behind(&file.target, &file.token, &password, &settings, hooks)).await;
    }
}

/// 게이트웨이에만 쓰는 계정이나 RDP 서버와 같은 계정으로 로그인합니다.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "prototypes/wsl-server/rdgw.sh로 만든 RD Gateway가 필요합니다"]
async fn rdgw_takes_a_password() {
    let (password, settings) = (std::env::var("TOPOS_TEST_PASSWORD").unwrap(), SettingsData::default());
    let account = || GatewayLogin::Account { user: "tester".into() };
    for (login, secret) in [(account(), &*password), (GatewayLogin::Same, "")] {
        let target = ntlm(login, "127.0.0.1", 33890);
        rdp_session("rdgw-ntlm", rdp_behind(&target, secret, &password, &settings, direct())).await;
    }

    // 틀린 비밀번호를 거절하면 다시 묻고, 다시 접속할 때는 알게 된 값을 씁니다.
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Prompt>();
    let hooks = Hooks { prompts: Prompts::new(tx, None), ..direct() };
    let mut c = rdp_behind(&ntlm(account(), "127.0.0.1", 33890), "wrong", &password, &settings, hooks);
    let answered = tokio::spawn(async move {
        let prompt = rx.recv().await.unwrap();
        let asked = (prompt.account.clone(), prompt.error.clone());
        let _ = prompt.answer.send(Answer { values: vec![password], keep: false });
        (asked, rx.recv().await.is_none())
    });
    assert!(c.run_until(WAIT, |c| c.colors() > 4).await, "연결 실패: {:?}", c.ended);
    drop(c);
    let ((account, error), once) = answered.await.unwrap();
    assert_eq!(account, "RD Gateway tester@localhost:33444");
    assert!(once && error.is_some_and(|e| e.contains("비밀번호가 맞지 않습니다")));
}

/// 접속하지 못하는 이유를 알려야 합니다.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "prototypes/wsl-server/rdgw.sh로 만든 RD Gateway가 필요합니다"]
async fn rdgw_refusals_are_explained() {
    let (password, settings) = (std::env::var("TOPOS_TEST_PASSWORD").unwrap(), SettingsData::default());
    let web = web_login("127.0.0.1:33890");
    let moved = |host: &str, port: u16| {
        let Target::Rdp { user, gateway, .. } = web.target.clone() else { unreachable!() };
        Target::Rdp { host: host.into(), port, user, width: 0, height: 0, gateway }
    };
    let Target::Rdp { gateway: Some(mut password_only), .. } = web.target.clone() else { unreachable!() };
    password_only.login = GatewayLogin::Same;
    let password_only = Target::Rdp { host: "127.0.0.1".into(), port: 33890, user: "tester".into(), width: 0, height: 0, gateway: Some(password_only) };
    let closed = web_login("127.0.0.1:9");
    let cases = [
        (moved("127.0.0.1", 33890), "a.b.c", "웹 로그인이 만료됐거나"),
        (moved("127.0.0.1", 33890), "", "웹 로그인을 해야 합니다"),
        (moved("127.0.0.1", 33891), &*web.token, "허락하지 않았습니다"),
        (closed.target.clone(), &*closed.token, "127.0.0.1:9에 접속하지 못했습니다"),
        (password_only, "", "비밀번호로 하는 로그인을 받지 않습니다"),
        (ntlm(GatewayLogin::Web, "127.0.0.1", 33890), &*web.token, "웹 로그인을 받지 않습니다"),
        (ntlm(GatewayLogin::Same, "127.0.0.1", 9), "", "127.0.0.1:9에 접속하지 못했습니다"),
    ];
    for (target, secret, expected) in cases {
        let mut c = rdp_behind(&target, secret, &password, &settings, direct());
        c.run_until(WAIT, |_| false).await;
        println!("{target:?}: {:?}", c.ended);
        assert!(c.ended.as_ref().is_some_and(|e| e.contains(expected)), "{expected}: {:?}", c.ended);
    }
    let mut c = rdp_behind(&ntlm(GatewayLogin::Same, "127.0.0.1", 33890), "", "wrong", &settings, direct());
    c.run_until(WAIT, |_| false).await;
    assert!(c.ended.as_ref().is_some_and(|e| e.contains("비밀번호가 맞지 않습니다")), "{:?}", c.ended);
}

/// 게이트웨이의 인증서를 Windows가 믿지 않으면 한 번 묻고, 게이트웨이와 연결이 끊기면 같은 토큰으로 다시 접속합니다.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "prototypes/wsl-server/rdgw.sh로 만든 RD Gateway가 필요합니다"]
async fn rdgw_asks_about_the_certificate_once_and_reconnects() {
    let password = std::env::var("TOPOS_TEST_PASSWORD").unwrap();
    let settings = SettingsData { auto_reconnect: true, ..Default::default() };
    let web = web_login("rdp.topos:33890");
    let Target::Rdp { host, port, user, gateway: Some(gateway), .. } = web.target.clone() else { panic!() };
    let Relay { port: relay_port, cut, .. } = relay(gateway.port, None).await;
    let gateway = Some(Gateway { port: relay_port, ..gateway });
    let target = Target::Rdp { host, port, user, width: 0, height: 0, gateway };
    let file = std::env::temp_dir().join(format!("topos-rdgw-{}.json", std::process::id()));

    for agree in [false, true] {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Question>();
        let hooks = Hooks { trust: Trust::with_file(file.clone(), Some(tx)), ..direct() };
        let asked = tokio::spawn(async move {
            let mut asked = Vec::new();
            while let Some(q) = rx.recv().await {
                asked.push((q.kind, q.host, q.via));
                let _ = q.answer.send(agree);
            }
            asked
        });
        let mut c = rdp_behind(&target, &web.token, &password, &settings, hooks);
        let shown = c.run_until(WAIT, |c| c.colors() > 4).await;
        if agree {
            assert!(shown, "연결 실패: {:?}", c.ended);
            cut.notify_waiters();
            assert!(c.run_until(WAIT, |c| c.input.is_none()).await, "끊긴 것을 알리지 않음: {:?}", c.ended);
            c.screen.2.fill(0);
            assert!(c.run_until(WAIT, |c| c.input.is_some() && c.colors() > 4).await, "다시 연결 실패: {:?}", c.ended);
        } else {
            assert!(c.ended.as_ref().is_some_and(|e| e.contains("신뢰하지 않아")), "{:?}", c.ended);
        }
        drop(c);
        let gate = (Kind::Gateway, "localhost".to_owned(), String::new());
        let server = (Kind::Rdp, "rdp.topos".to_owned(), format!("localhost:{relay_port}"));
        assert_eq!(asked.await.unwrap(), if agree { vec![gate, server] } else { vec![gate] });
    }
    let _ = std::fs::remove_file(file);
}

async fn rdp_session(shot: &str, mut c: Client) {
    assert!(c.run_until(WAIT, |c| c.input.is_some()).await, "연결 실패: {:?}", c.ended);
    c.run_until(Duration::from_secs(4), |_| false).await;
    c.shot(&format!("{shot}-1"));
    assert!(c.colors() > 4, "화면이 비어 있음: 색 {}개, 갱신 {}회, {:?}", c.colors(), c.frames, c.ended);

    // 시험끼리 같은 세션을 이어받으므로 입력 창에 포커스를 줍니다.
    c.click(400, 250);
    c.run_until(Duration::from_secs(1), |_| false).await;
    let before = c.screen.2.clone();
    for code in [0x1E, 0x30, 0x2E] {
        c.key(code, false); // a b c
    }
    c.key(0x38, true); // 한/영
    c.key(0x1D, true); // 한자
    c.run_until(Duration::from_secs(2), |_| false).await;
    c.shot(&format!("{shot}-2"));
    assert_eq!(c.ended, None);
    // 깜빡이는 커서는 글자보다 작습니다.
    let changed = c.screen.2.as_chunks::<4>().0.iter().zip(before.as_chunks::<4>().0).filter(|(a, b)| a != b).count();
    assert!(changed > 200, "입력 후 화면이 바뀌지 않음: {changed}픽셀");
}

/// 서버로 가는 연결을 이어 주면서 받은 양을 셉니다. `cut`으로 이어진 연결을 끊습니다.
struct Relay {
    port: u16,
    bytes: std::sync::Arc<std::sync::atomic::AtomicU64>,
    cut: std::sync::Arc<tokio::sync::Notify>,
}

/// `rate`가 있으면 1초에 그만큼(바이트)만 받습니다.
async fn relay(port: u16, rate: Option<u64>) -> Relay {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let own = listener.local_addr().unwrap().port();
    let (bytes, cut) = (std::sync::Arc::<std::sync::atomic::AtomicU64>::default(), std::sync::Arc::<tokio::sync::Notify>::default());
    let (counted, cutting) = (bytes.clone(), cut.clone());
    tokio::spawn(async move {
        while let Ok((client, _)) = listener.accept().await {
            let (counted, cutting) = (counted.clone(), cutting.clone());
            tokio::spawn(async move {
                let server = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
                let (mut from_server, mut to_server) = server.into_split();
                let (mut from_client, mut to_client) = client.into_split();
                let down = async {
                    let mut buffer = vec![0; rate.map_or(1 << 18, |rate| rate as usize / 50)];
                    while let Ok(n @ 1..) = from_server.read(&mut buffer).await {
                        let sent = tokio::time::Instant::now();
                        counted.fetch_add(n as u64, std::sync::atomic::Ordering::Relaxed);
                        if to_client.write_all(&buffer[..n]).await.is_err() {
                            break;
                        }
                        if let Some(rate) = rate {
                            tokio::time::sleep_until(sent + Duration::from_secs_f64(n as f64 / rate as f64)).await;
                        }
                    }
                };
                tokio::select! {
                    _ = down => {}
                    _ = tokio::io::copy(&mut from_client, &mut to_server) => {}
                    _ = cutting.notified() => {}
                }
            });
        }
    });
    Relay { port: own, bytes, cut }
}

/// 이 프로세스가 지금 스피커로 내보내는 소리의 크기입니다(0~1).
fn loudness() -> windows::core::Result<f32> {
    use windows::Win32::Media::Audio::{Endpoints::IAudioMeterInformation, *};
    use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
    use windows::core::Interface as _;
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let speaker = devices.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let sessions = speaker.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)?.GetSessionEnumerator()?;
        let mut peak = 0f32;
        for i in 0..sessions.GetCount()? {
            let session: IAudioSessionControl2 = sessions.GetSession(i)?.cast()?;
            if session.GetProcessId()? == std::process::id() {
                peak = peak.max(session.cast::<IAudioMeterInformation>()?.GetPeakValue()?);
            }
        }
        Ok(peak)
    }
}

/// 서버에서 낸 작은 소리가 이 PC의 스피커까지 가야 합니다. 소리를 끄면 나지 않습니다.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "실제 RDP와 SSH 서버가 필요합니다"]
async fn rdp_plays_sound() {
    const TONE: &str = "unset PULSE_SERVER; export XDG_RUNTIME_DIR=/run/user/$(id -u); \
        python3 -c 'import math,sys; sys.stdout.buffer.write(b\"\".join(int(400*math.sin(i*440*2*math.pi/44100)).to_bytes(2,\"little\",signed=True)*2 for i in range(44100*3)))' \
        | pacat --format=s16le --rate=44100 --channels=2; echo PLAYED-$((1+1))\n";
    let password = std::env::var("TOPOS_TEST_PASSWORD").unwrap();
    // 소리를 끈 접속 때문에 서버의 소리 프로그램이 죽지 않았는지도 봅니다.
    for rdp_enable_audio in [true, false, true] {
        let settings = SettingsData { rdp_enable_audio, ..Default::default() };
        let mut c = rdp_with(port("TOPOS_TEST_RDP_PORT", "33890"), (1280, 720), &password, &settings, direct());
        assert!(c.run_until(WAIT, |c| c.colors() > 4).await, "연결 실패: {:?}", c.ended);
        c.run_until(Duration::from_secs(3), |_| false).await;
        let mut shell = ssh(&env("TOPOS_TEST_USER", "tester"), &password);
        assert!(shell.run_until(WAIT, |c| c.input.is_some()).await, "연결 실패: {:?}", shell.ended);
        shell.send(ConnectionInput::Data(TONE.into()));
        let mut levels = Vec::new();
        for _ in 0..50 {
            tokio::join!(c.run_until(Duration::from_millis(100), |_| false), shell.run_until(Duration::from_millis(100), |_| false));
            levels.push(loudness().unwrap());
        }
        let heard = levels.iter().filter(|level| **level > 0.004).count();
        println!("소리 {rdp_enable_audio}: 0.1초마다 잰 50번 가운데 {heard}번, 가장 큰 값 {:.4}", levels.iter().fold(0f32, |a, b| a.max(*b)));
        assert!(shell.text.contains("PLAYED-2"), "{}", shell.text);
        assert!(if rdp_enable_audio { heard > 20 } else { heard == 0 }, "{levels:?}");
    }
}

/// 이 프로세스가 지금까지 쓴 CPU 시간(초)입니다.
fn cpu_seconds() -> f64 {
    use windows::Win32::{Foundation::FILETIME, System::Threading::{GetCurrentProcess, GetProcessTimes}};
    let (mut kernel, mut user, mut unused) = (FILETIME::default(), FILETIME::default(), [FILETIME::default(); 2]);
    let [created, ended] = &mut unused;
    unsafe { GetProcessTimes(GetCurrentProcess(), created, ended, &mut kernel, &mut user).unwrap() };
    let ticks = |t: FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
    (ticks(kernel) + ticks(user)) as f64 / 1e7
}

/// FreeRDP 서버의 같은 화면을 H.264로 받을 때와 아닐 때 비슷해야 합니다. NLA에서 도메인도 확인합니다.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "prototypes/wsl-server/h264.sh로 만든 서버가 필요합니다"]
async fn rdp_h264_shows_the_same_picture() {
    use crate::h264::DECODED;
    let password = std::env::var("TOPOS_TEST_PASSWORD").unwrap();
    let mut screens = Vec::new();
    for rdp_h264 in [false, true] {
        let before = DECODED.load(std::sync::atomic::Ordering::Relaxed);
        let settings = SettingsData { rdp_h264, ..Default::default() };
        let mut c = rdp_as(r"CORP\tester", port("TOPOS_TEST_SHADOW_PORT", "33891"), (1280, 720), &password, &settings, direct());
        assert!(c.run_until(WAIT, |c| c.colors() > 4).await, "연결 실패: {:?}", c.ended);
        c.run_until(Duration::from_secs(4), |_| false).await;
        c.shot(&format!("rdp-h264-{rdp_h264}"));
        assert_eq!(c.ended, None);
        let decoded = DECODED.load(std::sync::atomic::Ordering::Relaxed) - before;
        assert_eq!(decoded > 0, rdp_h264, "H.264 {decoded}장");
        screens.push(c.screen.clone());
    }
    let [(w, h, a), (w2, h2, b)] = &screens[..] else { unreachable!() };
    assert_eq!((w, h), (w2, h2));
    let difference: u64 = a.iter().zip(b).map(|(a, b)| u64::from(a.abs_diff(*b))).sum();
    let average = difference as f64 / (w * h * 3) as f64;
    println!("평균 차이 {average:.2}");
    assert!(average < 3., "평균 차이 {average}");
}

/// 끊긴 뒤 다시 접속해 화면과 입력이 이어져야 합니다. 설정을 끄면 오류로 끝납니다.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "실제 RDP 서버가 필요합니다"]
async fn rdp_reconnects_when_the_network_drops() {
    let password = std::env::var("TOPOS_TEST_PASSWORD").unwrap_or_default();
    let Relay { port, cut, .. } = relay(port("TOPOS_TEST_RDP_PORT", "33890"), None).await;
    for auto_reconnect in [true, false] {
        let settings = SettingsData { auto_reconnect, ..Default::default() };
        let mut c = rdp_with(port, (1280, 720), &password, &settings, direct());
        assert!(c.run_until(WAIT, |c| c.input.is_some() && c.colors() > 4).await, "연결 실패: {:?}", c.ended);
        // 바꾼 크기는 다시 접속한 뒤에도 이어집니다.
        c.send(ConnectionInput::Resize { cols: 1000, rows: 640 });
        assert!(c.run_until(WAIT, |c| c.screen.0 == 1000).await, "크기가 바뀌지 않음: {:?}", c.ended);
        c.run_until(Duration::from_secs(2), |_| false).await;
        cut.notify_waiters();
        if !auto_reconnect {
            c.run_until(WAIT, |_| false).await;
            assert!(c.ended.as_ref().is_some_and(|e| e.starts_with("서버와 연결이 끊겼습니다.")), "{:?}", c.ended);
            break;
        }
        assert!(c.run_until(WAIT, |c| c.input.is_none()).await, "끊긴 것을 알리지 않음");
        c.screen.2.fill(0);
        assert!(c.run_until(WAIT, |c| c.input.is_some() && c.colors() > 4).await, "다시 연결 실패: {:?}", c.ended);
        c.run_until(Duration::from_secs(2), |_| false).await;
        c.shot("rdp-reconnected");
        assert_eq!((c.screen.0, c.screen.1, &c.ended), (1000, 640, &None));
        c.send(ConnectionInput::Resize { cols: 1280, rows: 720 });
        assert!(c.run_until(WAIT, |c| c.screen.0 == 1280).await, "입력이 이어지지 않음: {:?}", c.ended);
    }
}

/// 글이 계속 올라가는 화면을 받는 속도를 잽니다. `--release`로 실행합니다.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "prototypes/wsl-server/h264.sh로 만든 서버가 필요합니다"]
async fn rdp_speed() {
    let password = std::env::var("TOPOS_TEST_PASSWORD").unwrap();
    for size in [(1920, 1080), (3840, 2160)] {
        // 이 xrdp는 GFX로 쓰던 세션에 GFX 없이 다시 접속하면 연결을 끊으므로 GFX 안에서만 비교합니다.
        for (name, rdp_h264) in [("H.264 켬", true), ("H.264 끔", false)] {
            let settings = SettingsData { rdp_h264, ..Default::default() };
            let Relay { port, bytes, .. } = relay(port("TOPOS_TEST_XRDP_H264_PORT", "33892"), None).await;
            let mut c = rdp_with(port, size, &password, &settings, direct());
            // H.264의 첫 그림을 보내지 않는 서버(xrdp 0.10의 4K)에서는 H.264 없이 다시 접속할 때까지 기다립니다.
            assert!(c.run_until(WAIT * 3, |c| c.colors() > 4).await, "화면이 비어 있음: {:?}", c.ended);
            c.run_until(Duration::from_secs(5), |_| false).await;
            let count = |c: &Client| (c.frames, bytes.load(std::sync::atomic::Ordering::Relaxed), cpu_seconds());
            let before = count(&c);
            c.run_until(Duration::from_secs(10), |_| false).await;
            let after = count(&c);
            c.shot(&format!("rdp-speed-{}-{name}", size.0));
            println!(
                "{}x{} {name}: 초당 {:.1}번 갱신, {:.1} Mbit/s, CPU {:.0}% ({:?})",
                size.0, size.1, (after.0 - before.0) as f64 / 10., (after.1 - before.1) as f64 * 8. / 1e7,
                (after.2 - before.2) * 10., c.ended,
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "실제 RDP 서버가 필요합니다"]
async fn rdp_repeated_sessions() {
    for i in 0..5 {
        let mut c = rdp(port("TOPOS_TEST_RDP_PORT", "33890"), 1024, 768, i % 2 == 0, direct());
        assert!(c.run_until(WAIT, |c| c.frames > 0).await, "{i}번째 연결 실패: {:?}", c.ended);
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "실제 VNC 서버가 필요합니다"]
async fn vnc_draws_and_accepts_input() {
    vnc_session("vnc", direct()).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "실제 VNC와 SSH 서버가 필요합니다"]
async fn vnc_goes_through_a_gateway() {
    vnc_session("vnc-gateway", through_ssh()).await;
}

fn vnc(settings: SettingsData, hooks: Hooks) -> Client {
    let password = std::env::var("TOPOS_TEST_PASSWORD").ok().filter(|p| !p.is_empty());
    let (host, port) = (env("TOPOS_TEST_HOST", "127.0.0.1"), port("TOPOS_TEST_VNC_PORT", "35920"));
    let events = super::vnc::connect_and_subscribe(host, port, password, crate::vnc_options(&settings), hooks);
    Client::new(events, 1280, 720)
}

async fn vnc_session(shot: &str, hooks: Hooks) {
    let mut c = vnc(SettingsData { vnc_remote_cursor: false, vnc_use_copyrect: true, ..Default::default() }, hooks);
    assert!(c.run_until(WAIT, |c| c.input.is_some() && c.frames > 0).await, "연결 실패: {:?}", c.ended);
    c.run_until(Duration::from_secs(2), |_| false).await;
    c.shot(&format!("{shot}-1"));
    assert!(c.colors() > 4, "화면이 비어 있음: 색 {}개", c.colors());

    c.click(300, 250); // 입력 창에 포커스를 줍니다.
    c.run_until(Duration::from_secs(1), |_| false).await;
    let before = c.screen.2.clone();
    for code in [0x1E, 0x30, 0x2E] {
        c.key(code, false);
    }
    c.run_until(Duration::from_secs(2), |_| false).await;
    c.shot(&format!("{shot}-2"));
    assert_eq!(c.ended, None);
    assert!(c.screen.2 != before, "입력 후 화면이 바뀌지 않음");
}

/// 이쪽에서 보낸 글을 서버의 입력 창에 두 번 붙여넣고, 거기서 복사한 글을 받습니다.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "실제 VNC 서버가 필요합니다"]
async fn vnc_shares_the_clipboard() {
    let mut c = vnc(SettingsData::default(), direct());
    assert!(c.run_until(WAIT, |c| c.input.is_some() && c.colors() > 4).await, "연결 실패: {:?}", c.ended);
    c.run_until(Duration::from_secs(2), |_| false).await;
    c.click(300, 250);
    for (round, text) in ["한글 é 😀 ", "두 번째 "].into_iter().enumerate() {
        c.send(ConnectionInput::Clipboard(text.into()));
        // Ctrl+A, V, V, A, C
        for code in [0x1e, 0x2f, 0x2f, 0x1e, 0x2e] {
            c.send(ConnectionInput::RemoteInput(RemoteInput::KeyboardScancode { code: 0x1d, extended: false, down: true }));
            c.key(code, false);
            c.send(ConnectionInput::RemoteInput(RemoteInput::KeyboardScancode { code: 0x1d, extended: false, down: false }));
            c.run_until(Duration::from_millis(500), |_| false).await;
        }
        let expected = text.repeat(2);
        c.run_until(Duration::from_secs(5), |c| c.clipboard.as_ref() == Some(&expected)).await;
        c.shot(&format!("vnc-clipboard-{round}"));
        assert_eq!(c.clipboard, Some(expected), "{:?}", c.ended);
    }
}

/// 접속한 뒤 크기를 바꾸면 서버의 화면도 바뀌고 새 자리까지 그려져야 합니다. `last`는 다음 시험을 위한 크기입니다.
async fn resize_session(c: &mut Client, shot: &str, last: (u16, u16)) {
    assert!(c.run_until(WAIT, |c| c.input.is_some() && c.colors() > 4).await, "연결 실패: {:?}", c.ended);
    c.run_until(Duration::from_secs(3), |_| false).await;
    // 창을 끄는 것처럼 이어서 바꾸면 마지막 크기만 요청해야 합니다.
    for (cols, rows) in [(1100, 700), (1300, 800), (1500, 900)] {
        c.send(ConnectionInput::Resize { cols, rows });
    }
    for (cols, rows) in [(1500, 900), last] {
        c.send(ConnectionInput::Resize { cols, rows });
        let size = (usize::from(cols), usize::from(rows));
        assert!(c.run_until(WAIT, |c| (c.screen.0, c.screen.1) == size).await, "{:?} {:?}", (c.screen.0, c.screen.1), c.ended);
        c.run_until(Duration::from_secs(3), |_| false).await;
        c.shot(&format!("{shot}-{cols}"));
        // 오른쪽 아래 끝까지 배경이 그려졌는지 봅니다.
        let corner = &c.screen.2[c.screen.2.len() - 4..];
        assert!(c.colors() > 4 && corner[..3] != [0, 0, 0], "색 {}개, 끝 {corner:?}", c.colors());
    }
    assert_eq!(c.ended, None);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "실제 RDP 서버가 필요합니다"]
async fn rdp_resizes_while_connected() {
    for (shot, gfx) in [("rdp-size-gfx", true), ("rdp-size", false)] {
        let mut c = rdp(port("TOPOS_TEST_RDP_PORT", "33890"), 1280, 720, gfx, direct());
        resize_session(&mut c, shot, (1280, 720)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "실제 VNC 서버가 필요합니다"]
async fn vnc_resizes_while_connected() {
    let mut c = vnc(SettingsData { vnc_follow_size: true, ..Default::default() }, direct());
    resize_session(&mut c, "vnc-size", (1280, 720)).await;
}

/// 앱의 기본 설정으로 접속해 첫 화면이 모두 채워지는 데 걸린 시간을 잽니다.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "실제 VNC 서버가 필요합니다"]
async fn vnc_first_screen_is_filled_quickly() {
    let password = std::env::var("TOPOS_TEST_PASSWORD").ok().filter(|p| !p.is_empty());
    let host = env("TOPOS_TEST_HOST", "127.0.0.1");
    let request =
        topos_core::connection::ConnectRequest::Vnc { host, port: port("TOPOS_TEST_VNC_PORT", "35920"), password };
    let mut events = crate::connect(1, request, &Default::default(), Default::default());
    let (mut start, mut filled) = (None, None);
    let (mut left, mut width, mut covered) = (usize::MAX, 0, Vec::new());
    let (mut batches, mut pixels) = (0, 0);
    let end = tokio::time::Instant::now() + Duration::from_secs(7);
    while let Ok(event) = tokio::time::timeout_at(end, events.next()).await {
        match event.expect("연결이 끝남") {
            ConnectionEvent::Connected(tx) => start = Some((tokio::time::Instant::now(), tx)),
            ConnectionEvent::Error(e) => panic!("{e}"),
            ConnectionEvent::Frames(frames, _) => {
                batches += 1;
                for frame in frames {
                    match frame {
                        // 크기를 알릴 때 오는 빈 화면은 세지 않습니다.
                        FrameUpdate::Full { width: w, height: h, rgba } if rgba.iter().all(|b| *b == 0) => {
                            left = usize::from(w) * usize::from(h);
                            (width, covered) = (usize::from(w), vec![false; left]);
                        }
                        FrameUpdate::Full { rgba, .. } => (left, pixels) = (0, pixels + rgba.len() / 4),
                        FrameUpdate::Rect { x, y, width: w, height: h, rgba } => {
                            pixels += rgba.len() / 4;
                            for row in usize::from(y)..usize::from(y) + usize::from(h) {
                                let at = row * width + usize::from(x);
                                for seen in &mut covered[at..at + usize::from(w)] {
                                    left -= usize::from(!std::mem::replace(seen, true));
                                }
                            }
                        }
                    }
                }
                if left == 0 && filled.is_none() {
                    filled = Some((start.as_ref().unwrap().0.elapsed(), batches));
                }
            }
            _ => {}
        }
    }
    let (time, parts) = filled.expect("첫 화면이 다 채워지지 않음");
    println!("첫 화면 {time:?}, {parts}번에 나눠 표시. 7초 동안 {batches}번, {pixels}픽셀");
    assert!(time < Duration::from_millis(500), "첫 화면이 {time:?} 만에 채워졌습니다.");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "NLA를 요구하는 RDP 서버가 필요합니다"]
async fn nla_login_and_wrong_password() {
    let connect = |password: String| {
        let settings = SettingsData { rdp_enable_audio: false, ..Default::default() };
        rdp_with(port("TOPOS_TEST_NLA_PORT", "33990"), (1280, 720), &password, &settings, direct())
    };
    let mut c = connect(std::env::var("TOPOS_TEST_PASSWORD").unwrap());
    assert!(c.run_until(WAIT, |c| c.frames > 10).await, "연결 실패: {:?}", c.ended);
    assert!(c.colors() > 4);
    c.key(0x38, true); // 한/영
    c.key(0x1D, true); // 한자
    c.run_until(Duration::from_millis(500), |_| false).await;

    let mut c = connect("wrong-password".to_owned());
    c.run_until(WAIT, |_| false).await;
    assert!(c.input.is_none(), "틀린 비밀번호로 연결됨");
    println!("NLA 시험 서버: {:?}", c.ended);
    assert!(c.ended.is_some_and(|e| e != "disconnected"), "실패 이유가 표시되지 않음");
}

/// Windows처럼 거부한 이유를 코드로 보내는 서버입니다. 화면에는 영문 오류 대신 안내가 나와야 합니다.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "prototypes/wsl-server/h264.sh로 만든 서버가 필요합니다"]
async fn rdp_h264_server_rejects_a_wrong_password() {
    let port = port("TOPOS_TEST_SHADOW_PORT", "33891");
    let mut c = rdp_as(r"CORP\tester", port, (1280, 720), "wrong-password", &SettingsData::default(), direct());
    c.run_until(WAIT, |_| false).await;
    assert!(c.input.is_none(), "틀린 비밀번호로 연결됨");
    assert_eq!(c.ended.as_deref(), Some("사용자 이름이나 비밀번호가 맞지 않습니다."));
}
