// SPDX-License-Identifier: MIT OR Apache-2.0

//! 파일 전송, 터널, 상태 감시, 서버 키 확인을 실제 SSH 서버에서 시험합니다.
//! 실행 방법은 live_tests.rs와 같습니다.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

use futures::StreamExt;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use topos_core::connection::{ConnectionEvent, ConnectionInput, Secrets};
use topos_core::profile::ProxyKind;
use topos_core::tunnel::{Tunnel, TunnelKind};

use crate::live_tests::{env, login, port, through_ssh, trust};
use crate::Hooks;
use crate::edit::Saved;
use crate::route::{Hop, Proxy, Route};
use crate::ssh_auth::Prompts;
use crate::sftp::{CANCELLED, Progress, RemotePath, Sftp, join};
use crate::ssh::{Client, Login, connect_and_subscribe};
use crate::trust::{Question, Trust};
use crate::tunnel::{Traffic, run};
use crate::monitor;

fn account() -> Login {
    login(&env("TOPOS_TEST_USER", "tester"), &std::env::var("TOPOS_TEST_PASSWORD").unwrap())
}

async fn client() -> Client {
    Client::connect(account(), Route::default(), trust(), Prompts::default()).await.unwrap()
}

/// 시험이 끝나면 지우는 로컬 폴더입니다.
struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("topos-live-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "실제 SSH 서버가 필요합니다"]
async fn terminal_shares_its_connection() {
    let (tx, mut shared) = tokio::sync::mpsc::unbounded_channel();
    let mut events = connect_and_subscribe(account(), "xterm".into(), Hooks { trust: trust(), ssh: Some(tx), ..Default::default() });
    let input = loop {
        match events.next().await.unwrap() {
            ConnectionEvent::Connected(input) => break input,
            ConnectionEvent::Error(e) => panic!("{e}"),
            _ => {}
        }
    };
    let client = shared.recv().await.unwrap();
    let first = monitor::read(&client).await.unwrap().expect("Linux 값을 읽지 못함");
    tokio::time::sleep(Duration::from_millis(300)).await;
    let second = monitor::read(&client).await.unwrap().unwrap();
    assert!(first.mem_total > 0 && first.mem_used < first.mem_total && first.cores > 0 && !first.disks.is_empty(), "{first:?}");
    assert!(second.cpu_since(&first).is_some_and(|cpu| (0. ..=1.).contains(&cpu)));

    // 터미널을 닫으면 함께 쓰던 연결도 끝나야 합니다.
    input.send(ConnectionInput::Shutdown).unwrap();
    while events.next().await.is_some() {}
    for _ in 0..50 {
        if client.is_closed() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("연결이 남아 있음");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "실제 SSH 서버가 필요합니다"]
async fn sftp_moves_folders_both_ways() {
    sftp_session("direct", client().await).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "실제 SSH 서버가 필요합니다"]
async fn sftp_goes_through_a_gateway() {
    // 같은 서버를 한 번 거쳐 자기 자신에게 접속합니다.
    let client = Client::connect(account(), through_ssh().route, trust(), Prompts::default()).await.unwrap();
    sftp_session("gateway", client).await;
}

/// SFTP가 없는 서버입니다. BusyBox의 명령만 있는 쪽은 `busybox`입니다.
async fn without_sftp(user: &str, busybox: bool) -> Client {
    let password = std::env::var("TOPOS_TEST_PASSWORD").unwrap();
    let login = Login { port: if busybox { 33826 } else { 33825 }, ..login(user, &password) };
    Client::connect(login, Route::default(), trust(), Prompts::default()).await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "실제 SSH 서버가 필요합니다"]
async fn scp_moves_folders_both_ways() {
    sftp_session("scp", without_sftp("tester", false).await).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "실제 SSH 서버가 필요합니다"]
async fn scp_works_with_busybox() {
    let client = without_sftp("tester", true).await;
    assert!(client.exec("ls --help 2>&1").await.unwrap().contains("BusyBox"));
    sftp_session("busybox", client).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "실제 SSH 서버가 필요합니다"]
async fn scp_ignores_the_greeting_of_another_shell() {
    let client = without_sftp("noisy", false).await;
    assert!(client.exec("true").await.unwrap().contains("Welcome"));
    let sftp = Sftp::open(&client).await.unwrap();
    assert!(sftp.is_scp());
    let home = sftp.canonicalize(".".to_owned()).await.unwrap();
    assert_eq!(home.to_string_lossy(), "/home/noisy");
    let path = join(&home, "it's $HOME `ls` 한글!");
    sftp.save(&path, None, b"1").await.unwrap();
    assert_eq!(sftp.read(&path).await.unwrap(), b"1");
    let entry = sftp.list(&home).await.unwrap().into_iter().find(|e| e.path == path).expect("파일이 목록에 없음");
    sftp.remove(&entry).await.unwrap();
    assert!(sftp.list(&home).await.unwrap().iter().all(|e| e.path != path));
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "실제 SSH 서버가 필요합니다"]
async fn edited_files_are_saved() {
    for (name, client) in
        [("sftp", client().await), ("scp", without_sftp("tester", false).await), ("busybox", without_sftp("tester", true).await)]
    {
        println!("{name}");
        edit_session(name, client).await;
    }
}

async fn edit_session(name: &str, client: Client) {
    let sftp = Sftp::open(&client).await.unwrap();
    assert_eq!(sftp.is_scp(), name != "sftp");
    let run = async |command: &str| client.exec(command).await.unwrap();
    let base = format!("/home/tester/topos-edit-{name}-{}", std::process::id());
    let at = |file: &str| RemotePath::from(format!("{base}/{file}"));
    run(&format!("mkdir -p '{base}/닫힌 폴더'; cd '{base}'; printf old > '설정 파일'; chmod 4751 '설정 파일'; ln -s '설정 파일' link; \
                  printf old > '닫힌 폴더/a'; chmod 555 '닫힌 폴더'")).await;

    // 링크로 열어도 링크는 남고 가리키는 파일이 바뀝니다. 권한도 그대로입니다.
    let old = sftp.read(&at("link")).await.unwrap();
    assert_eq!(old, b"old");
    assert_eq!(sftp.save(&at("link"), Some(&old), "새 내용\n".as_bytes()).await, Ok(Saved::Done));
    let look = format!("cd '{base}'; cat '설정 파일'; stat -c '%a %U' '설정 파일'; readlink link; ls -A | wc -l");
    // 그냥 쓰면 커널이 setuid를 지웁니다.
    let mode = if sftp.is_scp() { "751" } else { "4751" };
    assert_eq!(run(&look).await, format!("새 내용\n{mode} tester\n설정 파일\n3\n"));

    // 새 파일을 만들 수 없는 폴더에 있는 파일도 고칩니다.
    assert_eq!(sftp.save(&at("닫힌 폴더/a"), Some(b"old"), b"").await, Ok(Saved::Done));
    assert_eq!(sftp.read(&at("닫힌 폴더/a")).await.unwrap(), b"");
    // 소유자가 다른 파일은 소유자가 그대로 남습니다.
    let shared = RemotePath::from("/srv/topos/shared".to_owned());
    assert_eq!(sftp.save(&shared, None, name.as_bytes()).await, Ok(Saved::Done));
    assert_eq!(run("cat /srv/topos/shared; stat -c ' %a %U' /srv/topos/shared; ls -A /srv/topos").await, format!("{name} 666 root\nshared\n"));

    // 서버에서 바뀌었거나 없어졌으면 저장하지 않습니다.
    run(&format!("printf theirs > '{base}/설정 파일'")).await;
    assert_eq!(sftp.save(&at("설정 파일"), Some("새 내용\n".as_bytes()), b"mine").await, Ok(Saved::Changed));
    assert_eq!(sftp.read(&at("설정 파일")).await.unwrap(), b"theirs");
    assert_eq!(sftp.save(&at("없음"), Some(b"x"), b"y").await, Ok(Saved::Missing));
    assert_eq!(sftp.save(&at("없음"), None, b"y").await, Ok(Saved::Done));
    assert_eq!(sftp.read(&at("없음")).await.unwrap(), b"y");
    let denied = sftp.save(&RemotePath::from("/etc/hostname".to_owned()), None, b"").await;
    assert_eq!(denied.unwrap_err(), "권한이 없습니다.");
    sftp.save(&at("닫힌 폴더"), None, b"").await.unwrap_err();
    assert!(sftp.read(&RemotePath::from("/dev/zero".to_owned())).await.unwrap_err().contains("보통 파일"));

    // 저장하는 도중에 끊겨도 원본이 남습니다.
    let cut = Login { port: match name { "sftp" => account().port, "scp" => 33825, _ => 33826 }, ..account() };
    let cut = Client::connect(cut, Route::default(), trust(), Prompts::default()).await.unwrap();
    let other = Sftp::open(&cut).await.unwrap();
    let (big, path) = (vec![b'x'; 200_000_000], at("설정 파일"));
    let (saved, ()) = tokio::join!(other.save(&path, None, &big), async {
        tokio::time::sleep(Duration::from_millis(150)).await;
        cut.close().await;
    });
    println!("저장하다가 끊김: {}", saved.unwrap_err());
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(sftp.read(&path).await.unwrap(), b"theirs");
    run(&format!("chmod 755 '{base}/닫힌 폴더'; rm -rf '{base}'")).await;
}

/// 이 컴퓨터에서 바로 닿지 않는 서버에 실제 프록시와 SSH 서버를 거쳐 접속합니다.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "실제 SSH 서버와 프록시가 필요합니다"]
async fn hidden_server_is_reached_through_real_proxies() {
    let inner = |host: &str| Login { host: host.into(), port: 2222, ..account() };
    let proxy = |kind, port, password: &str| {
        let (host, user) = (env("TOPOS_TEST_HOST", "127.0.0.1"), env("TOPOS_TEST_USER", "tester"));
        Hop::Proxy(Proxy { kind, host, port, user, secrets: Secrets::password(password.to_owned()).into() })
    };
    let password = std::env::var("TOPOS_TEST_PASSWORD").unwrap();
    let ssh = || Hop::Ssh(Box::new(account()));
    let connect = async |host, hops| Client::connect(inner(host), Route(hops), trust(), Prompts::default()).await;

    for (host, hops) in [
        ("inner.topos", vec![ssh()]),
        ("inner.topos", vec![proxy(ProxyKind::Http, 33128, &password)]),
        ("inner.topos", vec![proxy(ProxyKind::Socks5, 33180, &password)]),
        ("inner.topos", vec![proxy(ProxyKind::Http, 33128, &password), ssh()]),
        ("10.77.0.2", vec![proxy(ProxyKind::Socks5, 33180, &password), ssh()]),
    ] {
        let label = Route(hops.clone()).label();
        let client = connect(host, hops).await.unwrap_or_else(|e| panic!("{label}: {e}"));
        assert!(monitor::read(&client).await.unwrap().is_some(), "{label}");
    }
    // 바로 접속하거나 프록시의 비밀번호가 틀리면 닿지 않아야 합니다.
    let direct = tokio::time::timeout(Duration::from_secs(5), connect("10.77.0.2", vec![])).await;
    assert!(!matches!(direct, Ok(Ok(_))), "바로 닿는 서버입니다");
    for (kind, port) in [(ProxyKind::Http, 33128), (ProxyKind::Socks5, 33180)] {
        let error = connect("inner.topos", vec![proxy(kind, port, "wrong")]).await.err().expect("틀린 비밀번호로 접속됨");
        assert!(error.to_string().contains("맞지 않습니다"), "{error}");
    }
}

async fn sftp_session(name: &str, client: Client) {
    let sftp = Sftp::open(&client).await.unwrap();
    assert_eq!(sftp.is_scp(), matches!(name, "scp" | "busybox"));
    let home = sftp.canonicalize(".".to_owned()).await.unwrap();
    let base = join(&home, format!("topos-live-{name}-{}", std::process::id()));
    client.exec(&format!("rm -rf '{base}'")).await.unwrap();
    sftp.create_dir(&base).await.unwrap();

    let local = Temp::new(&format!("sftp-{name}"));
    let tree = local.0.join("보낼 폴더");
    std::fs::create_dir_all(tree.join("안쪽/빈 폴더")).unwrap();
    let big: Vec<u8> = (0..20_000_000u32).map(|i| (i ^ (i >> 9)) as u8).collect();
    std::fs::write(tree.join("큰 파일.bin"), &big).unwrap();
    std::fs::write(tree.join("안쪽/빈 파일"), "").unwrap();
    std::fs::write(tree.join("안쪽/a.txt"), "가나다").unwrap();

    let progress = Progress::default();
    let start = std::time::Instant::now();
    sftp.upload(&tree, &base, &progress).await.unwrap();
    println!("보내기 {:?}", start.elapsed());
    assert_eq!((progress.done.load(Relaxed), progress.total.load(Relaxed)), (20_000_009, 20_000_009));

    // 폴더를 가리키는 링크, 이름이 UTF-8이 아닌 파일, 대소문자만 다른 파일을 더합니다.
    client
        .exec(&format!(
            "cd '{base}'; mkdir outside; echo keep > outside/keep; cd '보낼 폴더'; ln -s ../outside link; \
             ln -s nowhere broken; printf cp949 > \"$(printf '\\260\\241.txt')\"; echo 1 > same; echo 2 > SAME"
        ))
        .await
        .unwrap();
    let entries = sftp.list(&base).await.unwrap();
    assert_eq!(entries.iter().map(|e| (e.name.as_str(), e.dir)).collect::<Vec<_>>(), [("outside", true), ("보낼 폴더", true)]);
    let folder = entries[1].clone();
    let inside = sftp.list(&folder.path).await.unwrap();
    let find = |name: &str| inside.iter().find(|e| e.name == name).unwrap_or_else(|| panic!("{name} 없음: {inside:?}")).clone();
    assert!(find("link").dir && find("link").link && !find("broken").dir);
    assert_eq!(find("큰 파일.bin").size, big.len() as u64);

    // 끊어진 링크는 받을 수 없으므로 먼저 지웁니다.
    sftp.remove(&find("broken")).await.unwrap();
    let progress = Progress::default();
    let start = std::time::Instant::now();
    sftp.download(&folder, &local.0.join("받은 곳"), &progress).await.unwrap();
    println!("받기 {:?}", start.elapsed());
    let got = local.0.join("받은 곳/보낼 폴더");
    assert!(std::fs::read(got.join("큰 파일.bin")).unwrap() == big, "받은 내용이 다름");
    assert_eq!(std::fs::read_to_string(got.join("안쪽/a.txt")).unwrap(), "가나다");
    assert_eq!(std::fs::read(got.join("안쪽/빈 파일")).unwrap(), b"");
    assert!(got.join("안쪽/빈 폴더").is_dir());
    assert_eq!(std::fs::read(got.join("\u{fffd}\u{fffd}.txt")).unwrap(), b"cp949");
    let mut both = [std::fs::read(got.join("same")), std::fs::read(got.join("same (2)")).or_else(|_| std::fs::read(got.join("SAME (2)")))]
        .map(|r| r.unwrap());
    both.sort();
    assert_eq!(both, [b"1\n".to_vec(), b"2\n".to_vec()]);
    assert_eq!(progress.skipped().len(), 1, "{:?}", progress.skipped());

    // 이름 변경은 있는 파일을 덮어쓰지 않습니다.
    let to = |name: &str| join(&folder.path, name);
    assert!(sftp.rename(&to("same"), &to("SAME")).await.is_err());
    sftp.rename(&to("same"), &to("새 이름")).await.unwrap();

    // 취소하면 받던 파일이 남고, 버리기로 하면 지워야 합니다.
    let progress = Arc::new(Progress::default());
    let cancel = progress.clone();
    let stopper = tokio::spawn(async move {
        while cancel.done.load(Relaxed) == 0 {
            tokio::task::yield_now().await;
        }
        cancel.cancel();
    });
    let dir = local.0.join("취소");
    std::fs::create_dir(&dir).unwrap();
    assert_eq!(sftp.download(&find("큰 파일.bin"), &dir, &progress).await.unwrap_err(), CANCELLED);
    stopper.await.unwrap();
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    progress.discard();
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);

    // 권한을 바꿉니다. 실행할 수 없던 파일에는 실행 권한을 주지 않습니다.
    sftp.set_mode(&folder, 0o750, true).await.unwrap();
    let modes = client.exec(&format!("cd '{base}'; stat -c %a '보낼 폴더' '보낼 폴더/안쪽' '보낼 폴더/안쪽/a.txt' outside/keep")).await;
    let modes: Vec<String> = modes.unwrap().lines().map(str::to_owned).collect();
    assert_eq!(modes[..3], ["750", "750", "640"]);
    assert_ne!(modes[3], "640", "링크가 가리키는 폴더까지 바꿈");

    // 지울 때 링크가 가리키는 폴더의 내용은 남아야 합니다.
    sftp.remove(&folder).await.unwrap();
    assert_eq!(client.exec(&format!("cat '{base}/outside/keep'; ls '{base}'")).await.unwrap(), "keep\noutside\n");
    let denied = sftp.create_dir(&RemotePath::from("/etc/topos-live".to_owned())).await;
    assert_eq!(denied.unwrap_err(), "권한이 없습니다.");
    client.exec(&format!("rm -rf '{base}'")).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "실제 SSH 서버가 필요합니다"]
async fn sftp_continues_after_the_connection_is_cut() {
    let control = client().await;
    let first = client().await;
    let sftp = Sftp::open(&first).await.unwrap();
    let home = sftp.canonicalize(".".to_owned()).await.unwrap();
    let base = join(&home, format!("topos-live-cut-{}", std::process::id()));
    control.exec(&format!("rm -rf '{base}'")).await.unwrap();
    sftp.create_dir(&base).await.unwrap();
    let local = Temp::new("sftp-cut");
    let big: Vec<u8> = (0..60_000_000u32).map(|i| (i ^ (i >> 9)) as u8).collect();
    let file = local.0.join("큰 파일.bin");
    std::fs::write(&file, &big).unwrap();

    // 옮긴 양이 늘어난 뒤에 연결을 끊습니다.
    async fn cut(client: Client, progress: Arc<Progress>) {
        while progress.moved.load(Relaxed) < 10_000_000 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        client.close().await;
    }
    let progress = Arc::new(Progress::default());
    let (sent, ()) = tokio::join!(sftp.upload(&file, &base, &progress), cut(first, progress.clone()));
    println!("보내다가 끊김: {}", sent.unwrap_err());
    let second = client().await;
    let sftp = Sftp::open(&second).await.unwrap();
    let progress = progress.again();
    sftp.upload(&file, &base, &progress).await.unwrap();
    assert!(progress.moved.load(Relaxed) < big.len() as u64, "처음부터 다시 보냄");
    let entry = sftp.list(&base).await.unwrap().remove(0);
    let sum = control.exec(&format!("sha256sum < '{base}/큰 파일.bin'")).await.unwrap();

    let into = local.0.join("받은 곳");
    std::fs::create_dir(&into).unwrap();
    let progress = Arc::new(Progress::default());
    let (got, ()) = tokio::join!(sftp.download(&entry, &into, &progress), cut(second, progress.clone()));
    println!("받다가 끊김: {}", got.unwrap_err());
    let third = client().await;
    let sftp = Sftp::open(&third).await.unwrap();
    let progress = progress.again();
    sftp.download(&entry, &into, &progress).await.unwrap();
    assert!(progress.moved.load(Relaxed) < big.len() as u64, "처음부터 다시 받음");
    assert!(std::fs::read(into.join("큰 파일.bin")).unwrap() == big, "받은 내용이 다름");
    let expected: String = <sha2::Sha256 as sha2::Digest>::digest(&big).iter().map(|b| format!("{b:02x}")).collect();
    assert!(sum.starts_with(&expected), "보낸 내용이 다름");
    control.exec(&format!("rm -rf '{base}'")).await.unwrap();
}

struct Running(tokio::task::JoinHandle<String>, Arc<Traffic>);

async fn start(client: &Client, kind: TunnelKind, listen_port: u16, target_port: u16) -> Running {
    let tunnel = Tunnel {
        id: 1,
        name: String::new(),
        session: 1,
        kind,
        listen_host: "127.0.0.1".into(),
        listen_port,
        target_host: "127.0.0.1".into(),
        target_port,
        auto_start: false,
    };
    let (ready, is_ready) = tokio::sync::oneshot::channel();
    let traffic = Arc::new(Traffic::default());
    let task = tokio::spawn(run(client.clone(), tunnel, traffic.clone(), move || ready.send(()).unwrap()));
    if is_ready.await.is_err() {
        panic!("터널이 시작되지 않음: {}", task.await.unwrap());
    }
    Running(task, traffic)
}

async fn banner(tcp: &mut TcpStream) -> String {
    let mut bytes = [0; 8];
    tcp.read_exact(&mut bytes).await.unwrap();
    String::from_utf8_lossy(&bytes).into_owned()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "실제 SSH 서버가 필요합니다"]
async fn tunnels_in_three_directions() {
    let client = client().await;
    // 서버에서 보는 SSH 포트입니다. WSL에서는 같은 번호입니다.
    let ssh_port = port("TOPOS_TEST_SSH_PORT", "33822");
    let free = TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap().port();

    let local = start(&client, TunnelKind::Local, free, ssh_port).await;
    let mut tcp = TcpStream::connect(("127.0.0.1", free)).await.unwrap();
    assert_eq!(banner(&mut tcp).await, "SSH-2.0-");
    assert_eq!((local.1.open.load(Relaxed), local.1.total.load(Relaxed)), (1, 1));
    // 같은 포트를 또 열면 이유를 알려야 합니다.
    let tunnel = Tunnel { id: 2, name: String::new(), session: 1, kind: TunnelKind::Dynamic, listen_host: "127.0.0.1".into(), listen_port: free, target_host: String::new(), target_port: 0, auto_start: false };
    let reason = run(client.clone(), tunnel, Default::default(), || panic!("열리면 안 됨")).await;
    assert!(reason.contains("다른 프로그램"), "{reason}");
    // 멈추면 이미 맺은 연결도 끊어져야 합니다.
    local.0.abort();
    let _ = local.0.await;
    let mut rest = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), tcp.read_to_end(&mut rest)).await.expect("연결이 남아 있음");
    assert_eq!(local.1.open.load(Relaxed), 0);

    let dynamic = start(&client, TunnelKind::Dynamic, free, 0).await;
    let mut tcp = TcpStream::connect(("127.0.0.1", free)).await.unwrap();
    let mut request = b"\x05\x01\x00\x05\x01\x00\x03\x09localhost".to_vec();
    request.extend(ssh_port.to_be_bytes());
    tcp.write_all(&request).await.unwrap();
    let mut reply = [0; 12];
    tcp.read_exact(&mut reply).await.unwrap();
    assert_eq!(reply[..4], [5, 0, 5, 0]);
    assert_eq!(banner(&mut tcp).await, "SSH-2.0-");
    dynamic.0.abort();

    let here = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let remote_port = 34_567;
    let _remote = start(&client, TunnelKind::Remote, remote_port, here.local_addr().unwrap().port()).await;
    let answer = tokio::spawn(async move {
        let (mut tcp, _) = here.accept().await.unwrap();
        let mut line = [0; 5];
        tcp.read_exact(&mut line).await.unwrap();
        tcp.write_all(&line).await.unwrap();
        tcp.write_all(b"back\n").await.unwrap();
    });
    let command = format!("bash -c 'exec 3<>/dev/tcp/127.0.0.1/{remote_port}; echo ping >&3; head -n 2 <&3'");
    assert_eq!(client.exec(&command).await.unwrap(), "ping\nback\n");
    answer.await.unwrap();
    // SSH 연결이 끊기면 터널도 끝나야 합니다.
    client.close().await;
    let ended = tokio::time::timeout(Duration::from_secs(5), _remote.0).await.expect("터널이 남아 있음");
    assert!(ended.unwrap().contains("끊겼습니다"));
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "실제 SSH 서버가 필요합니다"]
async fn unknown_server_is_asked_before_the_password_is_sent() {
    let dir = Temp::new("trust");
    let (tx, mut questions) = tokio::sync::mpsc::unbounded_channel::<Question>();
    let trust = Trust::with_file(dir.0.join("trusted.json"), Some(tx));
    let asked = tokio::spawn(async move {
        let mut seen = Vec::new();
        while let Some(q) = questions.recv().await {
            seen.push(q.fingerprint.clone());
            // 처음에는 거절하고 다음에는 허락합니다.
            let _ = q.answer.send(seen.len() > 1);
        }
        seen
    });
    let refused = Client::connect(account(), Route::default(), trust.clone(), Prompts::default()).await.err().unwrap();
    assert!(refused.contains("신뢰하지 않아"), "{refused}");
    Client::connect(account(), Route::default(), trust.clone(), Prompts::default()).await.unwrap();
    Client::connect(account(), Route::default(), trust.clone(), Prompts::default()).await.unwrap();
    drop(trust);
    let seen = asked.await.unwrap();
    assert!(seen.len() == 2 && seen[0] == seen[1] && seen[0].starts_with("SHA256:"), "{seen:?}");
}

/// 서버의 `ssh-keygen`과 `puttygen`이 만든 키로 로그인합니다. 키와 사용자는 setup.sh가 만듭니다.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "실제 SSH 서버가 필요합니다"]
async fn real_key_files_and_mfa() {
    use crate::ssh_auth_tests::{File, answering};
    let client = client().await;
    for name in ["ed25519", "rsa.pem", "ecdsa", "ed25519.ppk", "rsa.ppk"] {
        let file = File::new(&client.exec(&format!("cat keys/{name}")).await.unwrap());
        let login = Login { key_file: file.path(), user: "keyonly".into(), ..account() };
        let (prompts, asked) = answering(&["wrong", "test-key"]);
        let key = Client::connect(login.clone(), Route::default(), trust(), prompts).await.unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(key.exec("whoami").await.unwrap(), "keyonly\n", "{name}");
        assert_eq!(asked.await.unwrap().len(), if name == "ecdsa" { 0 } else { 2 }, "{name}");
        // 같은 값으로 다시 연결하면 묻지 않으며, 파일 전송도 됩니다.
        let again = Client::connect(login, Route::default(), trust(), Prompts::default()).await.unwrap();
        Sftp::open(&again).await.unwrap();
    }
    // 개인키와 서버의 질문을 모두 통과해야 하는 사용자입니다. 틀린 비밀번호 뒤에 다시 묻습니다.
    let file = File::new(&client.exec("cat keys/ecdsa").await.unwrap());
    let password: &'static str = std::env::var("TOPOS_TEST_PASSWORD").unwrap().leak();
    let answers: &'static [&'static str] = Box::leak(Box::new(["wrong", password]));
    let login = Login { key_file: file.path(), user: "mfa".into(), secrets: Default::default(), ..account() };
    let (prompts, asked) = answering(answers);
    let mfa = Client::connect(login, Route::default(), trust(), prompts).await.unwrap();
    assert_eq!(mfa.exec("whoami").await.unwrap(), "mfa\n");
    assert_eq!(asked.await.unwrap().len(), 2);
    // 키가 없으면 이유를 알립니다.
    let login = Login { user: "keyonly".into(), ..account() };
    let refused = Client::connect(login, Route::default(), trust(), Prompts::default()).await.err().unwrap();
    assert!(refused.contains("개인키 로그인만 허용합니다"), "{refused}");
}

#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "실제 SSH 서버가 필요합니다"]
async fn agent_is_forwarded_to_a_real_shell() {
    use crate::ssh_auth_tests::{agent, new_key};
    let agent = agent(true, &[&new_key()]).await;
    for (forward_agent, expected) in [(true, "(ED25519)"), (false, "Could not open a connection")] {
        let login = Login { agent: agent.clone(), forward_agent, ..account() };
        let mut events = connect_and_subscribe(login, "xterm".into(), Hooks { trust: trust(), ..Default::default() });
        let (mut text, mut input) = (String::new(), None);
        let found = async {
            while let Some(event) = events.next().await {
                match event {
                    ConnectionEvent::Connected(tx) => {
                        tx.send(ConnectionInput::Data(b"ssh-add -l\n".to_vec())).unwrap();
                        input = Some(tx);
                    }
                    ConnectionEvent::Data(data) => text.push_str(&String::from_utf8_lossy(&data)),
                    other => panic!("{other:?}"),
                }
                if text.contains(expected) {
                    return true;
                }
            }
            false
        };
        let found = tokio::time::timeout(Duration::from_secs(10), found).await;
        assert_eq!(found, Ok(true), "{text}");
        drop(input);
    }
}
