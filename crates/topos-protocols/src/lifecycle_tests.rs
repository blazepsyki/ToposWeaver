// SPDX-License-Identifier: MIT OR Apache-2.0

//! 연결이 끝나거나 접속 중에 닫을 때의 동작을 127.0.0.1의 가짜 서버로 확인합니다.

use std::time::{Duration, Instant};

use futures::StreamExt;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::UnboundedSender;
use tokio::time::timeout;
use topos_core::connection::{ConnectRequest, ConnectionEvent, ConnectionInput, Secrets};
#[cfg(windows)]
use topos_core::local_shell::LocalShellOption;
use topos_core::display::FrameUpdate;
use topos_core::settings::SettingsData;

use crate::{Hooks, connect};

const HOST: &str = "127.0.0.1";
const LONG: Duration = Duration::from_secs(10);

async fn listen() -> (TcpListener, u16) {
    let listener = TcpListener::bind((HOST, 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    (listener, port)
}

/// Windows 콘솔은 커서 위치를 답해야 셸을 시작합니다. 앱에서는 터미널이 답합니다.
fn answer_console(data: &[u8], input: &Option<UnboundedSender<ConnectionInput>>) {
    if let Some(input) = input && data.windows(4).any(|w| w == b"\x1b[6n") {
        let _ = input.send(ConnectionInput::Data(b"\x1b[1;1R".to_vec()));
    }
}

/// stream이 끝날 때까지 읽어 이벤트와 받은 글을 반환합니다.
async fn drain(request: ConnectRequest) -> (Vec<String>, String) {
    let mut stream = connect(1, request, &SettingsData::default(), Hooks::default());
    let (mut seen, mut text) = (Vec::new(), String::new());
    let mut input: Option<UnboundedSender<ConnectionInput>> = None;
    let ended = timeout(LONG, async {
        while let Some(event) = stream.next().await {
            match event {
                ConnectionEvent::Data(data) => {
                    answer_console(&data, &input);
                    text.push_str(&String::from_utf8_lossy(&data));
                }
                ConnectionEvent::Error(_) => seen.push("Error".to_owned()),
                ConnectionEvent::Connected(tx) => {
                    input = Some(tx);
                    seen.push("Connected".to_owned());
                }
                other => seen.push(format!("{other:?}")),
            }
        }
    });
    assert!(ended.await.is_ok(), "stream이 끝나지 않습니다: {seen:?}");
    (seen, text)
}

fn vnc(port: u16) -> ConnectRequest {
    ConnectRequest::Vnc { host: HOST.into(), port, password: None }
}

/// 상대가 연결을 끊을 때까지 읽습니다.
async fn closed(tcp: &mut TcpStream, limit: Duration) -> bool {
    let mut buf = [0; 4096];
    let read = async { while matches!(tcp.read(&mut buf).await, Ok(1..)) {} };
    timeout(limit, read).await.is_ok()
}

/// 클라이언트가 보낸 메시지 하나를 읽습니다. 화면을 요청한 것이면 바뀐 곳만인지 반환합니다.
async fn vnc_request(tcp: &mut TcpStream) -> std::io::Result<Option<bool>> {
    let kind = tcp.read_u8().await?;
    let mut rest = vec![0; match kind { 0 => 19, 2 => 3, 3 => 9, 4 => 7, 5 => 5, 6 => 7, _ => panic!("모르는 메시지 {kind}") }];
    tcp.read_exact(&mut rest).await?;
    if kind == 2 {
        let count = usize::from(u16::from_be_bytes([rest[1], rest[2]]));
        tcp.read_exact(&mut vec![0; count * 4]).await?;
    }
    Ok((kind == 3).then(|| rest[0] == 1))
}

/// 인증이 없는 VNC 서버로 응답합니다. 화면의 가로와 세로는 255 이하입니다.
async fn serve_vnc(tcp: &mut TcpStream, w: u8, h: u8) -> std::io::Result<()> {
    let mut buf = [0u8; 12];
    tcp.write_all(b"RFB 003.008\n").await?;
    tcp.read_exact(&mut buf).await?;
    tcp.write_all(&[1, 1]).await?;
    tcp.read_exact(&mut buf[..1]).await?;
    tcp.write_all(&[0; 4]).await?;
    tcp.read_exact(&mut buf[..1]).await?;
    tcp.write_all(&[0, w, 0, h, 32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 0, 8, 16, 0, 0, 0, 0, 0, 0, 1, b'x']).await
}

#[tokio::test]
async fn telnet_ends_when_the_server_closes_and_does_not_reconnect() {
    let (listener, port) = listen().await;
    let server = tokio::spawn(async move {
        listener.accept().await.unwrap().0.write_all(b"one\r\ntwo\r\n").await.unwrap();
        timeout(Duration::from_millis(500), listener.accept()).await.is_ok()
    });
    let (seen, text) = drain(ConnectRequest::Telnet { host: HOST.into(), port }).await;
    assert_eq!((seen.as_slice(), text.as_str()), (["Connected".to_owned(), "Disconnected".to_owned()].as_slice(), "one\r\ntwo\r\n"));
    assert!(!server.await.unwrap(), "다시 접속했습니다.");
}

#[tokio::test]
async fn failing_to_open_is_reported_once() {
    let (listener, port) = listen().await;
    drop(listener);
    let telnet = drain(ConnectRequest::Telnet { host: HOST.into(), port });
    let serial = drain(ConnectRequest::Serial { port_name: "COM250".into(), baud: 9600 });
    // 자동으로 다시 연결하도록 설정해도 처음 접속에 실패하면 바로 알립니다.
    let settings = SettingsData { auto_reconnect: true, ..SettingsData::default() };
    let refused = connect(1, vnc(port), &settings, Hooks::default()).map(|e| format!("{e:?}")).collect::<Vec<_>>();
    let (telnet, serial, vnc) = tokio::join!(telnet, serial, timeout(LONG, refused));
    assert_eq!((telnet.0, serial.0), (vec!["Error".to_owned()], vec!["Error".to_owned()]));
    let vnc = vnc.unwrap();
    assert!(vnc.len() == 1 && vnc[0].starts_with("Error"), "{vnc:?}");
}

/// 서버가 읽지 않아도 받기가 이어지는지, 화면 크기와 255가 규칙대로 나가는지 봅니다.
#[tokio::test]
async fn telnet_sends_and_receives_at_the_same_time() {
    const BIG: usize = 8 << 20;
    let (listener, port) = listen().await;
    let mut stream = connect(1, ConnectRequest::Telnet { host: HOST.into(), port }, &SettingsData::default(), Hooks::default());
    let (accepted, first) = tokio::join!(listener.accept(), stream.next());
    let (Ok((mut tcp, _)), Some(ConnectionEvent::Connected(tx))) = (accepted, first) else { panic!() };
    let screen = tokio::spawn(async move {
        let mut received = 0;
        while let Some(event) = stream.next().await {
            if let ConnectionEvent::Data(data) = event {
                received += data.len();
            }
        }
        received
    });
    // 서버가 echo와 한 글자씩 받기를 맡고 화면 크기를 묻습니다.
    tcp.write_all(&[255, 251, 1, 255, 251, 3, 255, 253, 31]).await.unwrap();
    let mut offers = [0; 21];
    tcp.read_exact(&mut offers).await.unwrap();
    assert_eq!(offers[12..], [255, 250, 31, 0, 80, 0, 24, 255, 240]);
    tx.send(ConnectionInput::Resize { cols: 132, rows: 43 }).unwrap();
    tx.send(ConnectionInput::Data(vec![1, 255, 2])).unwrap();
    tx.send(ConnectionInput::Data(vec![b'x'; BIG])).unwrap();
    let mut head = [0; 13];
    tcp.read_exact(&mut head).await.unwrap();
    assert_eq!(head, [255, 250, 31, 0, 132, 0, 43, 255, 240, 1, 255, 255, 2]);
    // 서버는 아직 큰 입력을 읽지 않았습니다. 클라이언트가 받기를 멈추면 여기서 막힙니다.
    timeout(LONG, tcp.write_all(&vec![b'y'; BIG])).await.expect("받기가 멈췄습니다.").unwrap();
    timeout(LONG, tcp.read_exact(&mut vec![0; BIG])).await.unwrap().unwrap();
    drop(tcp);
    assert_eq!(timeout(LONG, screen).await.unwrap().unwrap(), BIG);
}

#[tokio::test(flavor = "multi_thread")]
async fn closing_while_connecting_drops_the_connection() {
    let (host, user, password) = (HOST.to_owned(), "u".to_owned(), "p".to_owned());
    // SSH는 인사말을 받은 뒤 키를 교환하는 중에도 확인합니다.
    type Request<'a> = Box<dyn Fn(u16) -> ConnectRequest + 'a>;
    let cases: [(&str, &[u8], Request); 4] = [
        ("ssh", b"", Box::new(|port| ConnectRequest::Ssh { host: host.clone(), port, user: user.clone(), secrets: Secrets::password(password.clone()).into() })),
        ("ssh kex", b"SSH-2.0-test\r\n", Box::new(|port| ConnectRequest::Ssh { host: host.clone(), port, user: user.clone(), secrets: Secrets::password(password.clone()).into() })),
        ("rdp", b"", Box::new(|port| ConnectRequest::Rdp { host: host.clone(), port, user: user.clone(), password: password.clone(), width: 800, height: 600, gateway: None })),
        ("vnc", b"", Box::new(vnc)),
    ];
    for (name, hello, request) in cases {
        let (listener, port) = listen().await;
        let mut stream = connect(1, request(port), &SettingsData::default(), Hooks::default());
        let reading = tokio::spawn(async move { while stream.next().await.is_some() {} });
        let (mut tcp, _) = listener.accept().await.unwrap();
        tcp.write_all(hello).await.unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        reading.abort();
        assert!(closed(&mut tcp, Duration::from_secs(3)).await, "{name}: 연결이 남아 있습니다.");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_silent_vnc_server_times_out() {
    let (listener, port) = listen().await;
    let settings = SettingsData { vnc_timeout: "1".into(), ..SettingsData::default() };
    let start = Instant::now();
    let events = connect(1, vnc(port), &settings, Hooks::default()).map(|e| format!("{e:?}")).collect::<Vec<_>>();
    let (_tcp, events) = tokio::join!(listener.accept(), timeout(LONG, events));
    let events = events.unwrap();
    assert!(events.len() == 1 && events[0].contains("1초 안에"), "{events:?}");
    assert!(start.elapsed() < Duration::from_secs(4));
}

#[tokio::test(flavor = "multi_thread")]
async fn vnc_reconnects_only_after_it_was_connected_and_stops_when_closed() {
    let (listener, port) = listen().await;
    let settings = SettingsData { auto_reconnect: true, ..SettingsData::default() };
    let mut stream = connect(1, vnc(port), &settings, Hooks::default());
    let (seen_tx, mut seen) = tokio::sync::mpsc::unbounded_channel();
    // 화면처럼 새로 받은 통로만 보관합니다.
    let reading = tokio::spawn(async move {
        let mut _input = None;
        while let Some(event) = stream.next().await {
            let _ = seen_tx.send(format!("{event:?}"));
            if let ConnectionEvent::Connected(tx) = event {
                _input = Some(tx);
            }
        }
    });
    let mut wait = async |what: &str| {
        let found = async { while !seen.recv().await.unwrap().starts_with(what) {} };
        timeout(LONG, found).await.unwrap_or_else(|_| panic!("{what} 이벤트가 오지 않습니다."));
    };
    let (mut tcp, _) = listener.accept().await.unwrap();
    serve_vnc(&mut tcp, 1, 1).await.unwrap();
    wait("Connected").await;
    drop(tcp);
    wait("Reconnecting").await;
    let (mut tcp, _) = timeout(LONG, listener.accept()).await.unwrap().unwrap();
    serve_vnc(&mut tcp, 1, 1).await.unwrap();
    wait("Connected").await;
    drop(tcp);
    wait("Reconnecting").await;
    // 다시 연결하기를 기다리는 중에 닫으면 더 시도하지 않습니다.
    reading.abort();
    assert!(timeout(Duration::from_secs(4), listener.accept()).await.is_err(), "닫은 뒤에 다시 접속했습니다.");
}

/// 풀지 못하는 JPEG가 섞여도 연결이 이어지고 나머지 영역이 제자리에 제 색으로 그려져야 합니다.
#[tokio::test(flavor = "multi_thread")]
async fn vnc_draws_jpeg_rectangles() {
    const COLOR: &[u8] = include_bytes!("../testdata/color.jpg"); // 왼쪽 빨강, 오른쪽 파랑
    const GRAY: &[u8] = include_bytes!("../testdata/gray.jpg"); // 왼쪽 64, 오른쪽 192
    let (listener, port) = listen().await;
    let mut stream = connect(1, vnc(port), &SettingsData::default(), Hooks::default());
    let server = tokio::spawn(async move {
        let (mut tcp, _) = listener.accept().await.unwrap();
        serve_vnc(&mut tcp, 32, 48).await.unwrap();
        // 마지막 영역은 그림의 크기가 영역과 다릅니다.
        let mut update = vec![0, 0, 0, 3];
        for (y, h, jpeg) in [(0, 16, COLOR), (16, 16, GRAY), (32, 8, COLOR)] {
            update.extend([0, 0, 0, y, 0, 32, 0, h, 0, 0, 0, 7, 0x90]);
            update.extend([(jpeg.len() & 0x7f) as u8 | 0x80, (jpeg.len() >> 7) as u8]);
            update.extend(jpeg);
        }
        tcp.write_all(&update).await.unwrap();
        // 처음에 전체를 한 번 요청하고, 풀지 못한 영역이 있으면 한 번 더 요청합니다. 그 뒤로는 바뀐 곳만 요청합니다.
        let mut full = Vec::new();
        let start = tokio::time::Instant::now();
        while let Ok(request) = timeout(Duration::from_secs(5).saturating_sub(start.elapsed()), vnc_request(&mut tcp)).await {
            if request.unwrap() == Some(false) {
                full.push(start.elapsed().as_secs());
            }
        }
        full
    });
    let mut screen = vec![0; 32 * 48 * 4];
    let mut _input = None;
    let drawn = async {
        while screen[(24 * 32 + 24) * 4] == 0 {
            match stream.next().await.expect("연결이 끝났습니다.") {
                ConnectionEvent::Connected(tx) => _input = Some(tx),
                ConnectionEvent::Frames(frames, _) => for frame in frames {
                    match frame {
                        FrameUpdate::Full { rgba, .. } => screen = rgba,
                        FrameUpdate::Rect { x, y, width, rgba, .. } => {
                            for (row, line) in rgba.chunks_exact(usize::from(width) * 4).enumerate() {
                                let at = ((usize::from(y) + row) * 32 + usize::from(x)) * 4;
                                screen[at..at + line.len()].copy_from_slice(line);
                            }
                        }
                    }
                },
                ConnectionEvent::Data(_) => {}
                other => panic!("{other:?}"),
            }
        }
    };
    timeout(LONG, drawn).await.expect("JPEG 영역이 그려지지 않습니다.");
    for (x, y, color) in [(4, 4, [255, 0, 0]), (28, 12, [0, 0, 255]), (4, 20, [64; 3]), (28, 28, [192; 3]), (4, 34, [0; 3])] {
        let at = (y * 32 + x) * 4;
        let near = screen[at..at + 3].iter().zip(color).all(|(got, want)| got.abs_diff(want) <= 4);
        assert!(near, "({x}, {y}) {:?} != {color:?}", &screen[at..at + 4]);
    }
    let rest = async { while stream.next().await.is_some() {} };
    let full = tokio::select! { full = server => full.unwrap(), _ = rest => panic!("연결이 끝났습니다.") };
    assert_eq!(full, [0, 2], "화면 전체를 요청한 시각(초)");
}

/// 화면이 갱신을 그리지 않는 동안에는 새 화면을 요청하지도 보내지도 않고, 그린 뒤에는 밀린 영역을 한 번에 보내야 합니다.
#[tokio::test(flavor = "multi_thread")]
async fn vnc_waits_for_the_screen_to_be_drawn() {
    const WAIT: Duration = Duration::from_millis(500);
    let (listener, port) = listen().await;
    let mut stream = connect(1, vnc(port), &SettingsData::default(), Hooks::default());
    let rect = |x: u8, y: u8, color: u8| [&[0, x, 0, y, 0, 4, 0, 4, 0, 0, 0, 0][..], &[color; 4 * 4 * 4]].concat();
    let (behind, mut wait) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        let (mut tcp, _) = listener.accept().await.unwrap();
        serve_vnc(&mut tcp, 32, 48).await.unwrap();
        // 요청할 때마다 화면을 보내면 화면이 받지 않을 때 요청이 멈춥니다.
        while let Ok(request) = timeout(WAIT, vnc_request(&mut tcp)).await {
            if request.unwrap().is_some() {
                tcp.write_all(&[vec![0, 0, 0, 1], rect(0, 0, 1)].concat()).await.unwrap();
            }
        }
        for (x, y, color) in [(4, 8, 7), (20, 40, 9)] {
            tcp.write_all(&[vec![0, 0, 0, 1], rect(x, y, color)].concat()).await.unwrap();
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        behind.send(()).unwrap();
        while vnc_request(&mut tcp).await.is_ok() {}
    });
    let (mut _input, mut held) = (None, Vec::new());
    let stalled = async {
        loop {
            tokio::select! {
                _ = &mut wait => return,
                event = stream.next() => match event.expect("연결이 끝났습니다.") {
                    ConnectionEvent::Connected(tx) => _input = Some(tx),
                    ConnectionEvent::Frames(_, turn) => held.push(turn),
                    ConnectionEvent::Data(_) => {}
                    other => panic!("{other:?}"),
                },
            }
        }
    };
    timeout(LONG, stalled).await.expect("화면이 받지 않아도 계속 요청합니다.");
    assert_eq!(held.len(), 2, "그리지 않은 갱신의 수");
    held.clear();
    let Ok(Some(ConnectionEvent::Frames(frames, _))) = timeout(LONG, stream.next()).await else { panic!() };
    let Some(FrameUpdate::Rect { x, y, width, height, rgba }) = frames.into_iter().next() else { panic!() };
    // 요청이 멈추기 직전에 받은 (0, 0)도 밀린 영역에 들어 있을 수 있습니다.
    assert_eq!((x + width, y + height), (24, 44));
    let at = |px: u16, py: u16| rgba[(usize::from(py - y) * usize::from(width) + usize::from(px - x)) * 4];
    assert_eq!((at(5, 9), at(21, 41), at(12, 20)), (7, 9, 0));
    drop((_input, stream));
    server.await.unwrap();
}

#[cfg(windows)]
fn cmd(command: &str) -> ConnectRequest {
    ConnectRequest::Local(LocalShellOption {
        name: "cmd".into(),
        program: "cmd.exe".into(),
        args: vec!["/d".into(), "/c".into(), command.into()],
    })
}

#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn a_local_shell_ends_with_all_of_its_output() {
    let (seen, text) = drain(cmd("for /l %i in (1,1,2000) do @echo line%i")).await;
    assert_eq!(seen, ["Connected", "Disconnected"]);
    assert!(text.contains("line1999") && text.contains("line2000"), "{:?}", &text[text.len().saturating_sub(200)..]);

    let missing = LocalShellOption { name: String::new(), program: "topos-missing.exe".into(), args: vec![] };
    assert_eq!(drain(ConnectRequest::Local(missing)).await.0, ["Error"]);
}

/// 셸이 연 파일은 셸이 끝나야 지울 수 있습니다.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn closing_a_local_shell_ends_its_programs() {
    let file = std::env::temp_dir().join(format!("topos-shell-{}.txt", std::process::id()));
    let mut stream = connect(1, cmd(&format!("ping -t 127.0.0.1 > {}", file.display())), &SettingsData::default(), Hooks::default());
    let reading = tokio::spawn(async move {
        let mut input = None;
        while let Some(event) = stream.next().await {
            match event {
                ConnectionEvent::Connected(tx) => input = Some(tx),
                ConnectionEvent::Data(data) => answer_console(&data, &input),
                _ => {}
            }
        }
    });
    let wait = async |done: &dyn Fn() -> bool| {
        for _ in 0..100 {
            if done() {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        false
    };
    assert!(wait(&|| std::fs::metadata(&file).is_ok_and(|m| m.len() > 0)).await, "셸이 시작되지 않았습니다.");
    assert!(std::fs::remove_file(&file).is_err());
    reading.abort();
    assert!(wait(&|| std::fs::remove_file(&file).is_ok()).await, "셸이 끝나지 않았습니다.");
}
