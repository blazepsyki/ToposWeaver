//! 시험용 RDP/VNC 서버. 합성 화면을 보내고, 받은 입력을 JSON 한 줄씩 기록합니다.
//! 127.0.0.1에만 엽니다. 실제 서버와의 호환성을 대신 검증하지는 않습니다.
//!
//! 사용법: topos-proto-testserver [--size 1920x1080] [--mode full|partial] [--fps 60]
//!                                [--rdp-port 33890] [--vnc-port 35900] [--log 파일]
//!                                [--nla 사용자:비밀번호]  RDP에서 NLA 인증을 요구합니다.

use anyhow::Context as _;
use ironrdp_server::*;
use std::io::Write;
use std::num::{NonZeroU16, NonZeroUsize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::Instant;
use tokio_rustls::rustls;
use topos_proto_core::scene::{Mode, Rect, Scene, now_ms};

#[derive(Clone)]
struct Opts {
    w: u16,
    h: u16,
    mode: Mode,
    period: Duration,
}

#[derive(Clone)]
struct Log(Arc<Mutex<Option<std::fs::File>>>);
impl Log {
    fn write(&self, line: String) {
        println!("{line}");
        if let Some(f) = self.0.lock().unwrap().as_mut() {
            let _ = writeln!(f, "{line}");
        }
    }
}

struct Input(Log);
impl RdpServerInputHandler for Input {
    fn keyboard(&mut self, e: KeyboardEvent) {
        let t = now_ms();
        self.0.write(match e {
            KeyboardEvent::Pressed { code, extended, .. } => {
                format!(r#"{{"t":{t},"proto":"rdp","ev":"key","code":"{code:#04x}","ext":{extended},"down":true}}"#)
            }
            KeyboardEvent::Released { code, extended, .. } => {
                format!(r#"{{"t":{t},"proto":"rdp","ev":"key","code":"{code:#04x}","ext":{extended},"down":false}}"#)
            }
            other => format!(r#"{{"t":{t},"proto":"rdp","ev":"other","detail":"{other:?}"}}"#),
        });
    }
    fn mouse(&mut self, e: MouseEvent) {
        self.0.write(format!(r#"{{"t":{},"proto":"rdp","ev":"mouse","detail":"{e:?}"}}"#, now_ms()));
    }
}

struct Display(Opts);
struct Updates {
    scene: Scene,
    period: Duration,
    next: Instant,
    queue: std::collections::VecDeque<Rect>,
}

#[async_trait::async_trait]
impl RdpServerDisplay for Display {
    async fn size(&mut self) -> DesktopSize {
        DesktopSize { width: self.0.w, height: self.0.h }
    }
    async fn updates(&mut self, _: DisplayContext) -> ServerResult<Box<dyn RdpServerDisplayUpdates>> {
        let (w, h) = (self.0.w as usize, self.0.h as usize);
        Ok(Box::new(Updates {
            scene: Scene::new(w, h, self.0.mode),
            period: self.0.period,
            next: Instant::now(),
            queue: [Rect { x: 0, y: 0, w, h }].into(),
        }))
    }
}

#[async_trait::async_trait]
impl RdpServerDisplayUpdates for Updates {
    async fn next_update(&mut self) -> ServerResult<Option<DisplayUpdate>> {
        if self.queue.is_empty() {
            tokio::time::sleep_until(self.next).await; // 취소되어도 잃는 상태가 없습니다.
            self.next = (self.next + self.period).max(Instant::now());
            self.queue.extend(self.scene.advance());
        }
        let r = self.queue.pop_front().unwrap();
        Ok(Some(DisplayUpdate::Bitmap(BitmapUpdate {
            x: r.x as u16,
            y: r.y as u16,
            width: NonZeroU16::new(r.w as u16).unwrap(),
            height: NonZeroU16::new(r.h as u16).unwrap(),
            format: PixelFormat::BgrA32,
            data: self.scene.extract(r).into(),
            stride: NonZeroUsize::new(r.w * 4).unwrap(),
        })))
    }
}

fn acceptor() -> anyhow::Result<(tokio_rustls::TlsAcceptor, Vec<u8>)> {
    let c = rcgen::generate_simple_self_signed(vec!["localhost".into()])?;
    let cert = vec![c.cert.der().clone()];
    let public_key = c.signing_key.public_key_raw().to_vec();
    let key = rustls::pki_types::PrivateKeyDer::Pkcs8(c.signing_key.serialize_der().into());
    let cfg = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(cert, key)?;
    Ok((tokio_rustls::TlsAcceptor::from(Arc::new(cfg)), public_key))
}

async fn vnc_client(stream: TcpStream, o: Opts, log: Log) -> anyhow::Result<()> {
    stream.set_nodelay(true)?;
    let (r, mut w) = stream.into_split();
    let mut r = BufReader::new(r);
    w.write_all(b"RFB 003.008\n").await?;
    let mut ver = [0u8; 12];
    r.read_exact(&mut ver).await?;
    w.write_all(&[1, 1]).await?; // 보안 방식 1개: None
    r.read_u8().await?;
    w.write_all(&0u32.to_be_bytes()).await?;
    r.read_u8().await?; // ClientInit
    let mut init = vec![];
    init.extend(o.w.to_be_bytes());
    init.extend(o.h.to_be_bytes());
    init.extend([32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0]); // BGRX 32비트
    init.extend(5u32.to_be_bytes());
    init.extend(b"topos");
    w.write_all(&init).await?;

    // 읽기 쪽은 갱신 요청만 넘기고, 쓰기 쪽이 화면을 보냅니다. 요청이 쌓이면 하나로 합칩니다.
    let (tx, mut rx) = tokio::sync::watch::channel((0u64, false));
    // 클라이언트가 RGBX를 요청했는지입니다. 요청하지 않으면 BGRX로 보냅니다.
    let rgb = Arc::new(AtomicBool::new(false));
    let wants_rgb = rgb.clone();
    let writer = tokio::spawn(async move {
        let mut scene = Scene::new(o.w as usize, o.h as usize, o.mode);
        let mut next = Instant::now();
        let mut first = true;
        while rx.changed().await.is_ok() {
            let full = !rx.borrow_and_update().1 || first;
            first = false;
            tokio::time::sleep_until(next).await;
            next = (next + o.period).max(Instant::now());
            let mut rects = scene.advance();
            if full {
                rects = vec![Rect { x: 0, y: 0, w: o.w as usize, h: o.h as usize }];
            }
            let mut msg = vec![0u8, 0];
            msg.extend((rects.len() as u16).to_be_bytes());
            for r in rects {
                for v in [r.x, r.y, r.w, r.h] {
                    msg.extend((v as u16).to_be_bytes());
                }
                msg.extend(0i32.to_be_bytes()); // Raw
                let start = msg.len();
                msg.extend(scene.extract(r));
                if wants_rgb.load(Ordering::Relaxed) {
                    msg[start..].as_chunks_mut::<4>().0.iter_mut().for_each(|p| p.swap(0, 2));
                }
            }
            w.write_all(&msg).await?;
        }
        anyhow::Ok(())
    });

    loop {
        match r.read_u8().await? {
            0 => {
                let mut b = [0u8; 19];
                r.read_exact(&mut b).await?;
                let shifts = (b[13], b[14], b[15]);
                anyhow::ensure!(b[3] == 32 && matches!(shifts, (16, 8, 0) | (0, 8, 16)), "지원하지 않는 픽셀 형식 {b:?}");
                rgb.store(shifts.0 == 0, Ordering::Relaxed);
            }
            2 => {
                r.read_u8().await?;
                let n = r.read_u16().await? as usize;
                let mut b = vec![0u8; n * 4];
                r.read_exact(&mut b).await?;
            }
            3 => {
                let incremental = r.read_u8().await? != 0;
                let mut b = [0u8; 8];
                r.read_exact(&mut b).await?;
                tx.send_modify(|v| *v = (v.0 + 1, incremental));
            }
            4 => {
                let down = r.read_u8().await? != 0;
                r.read_u16().await?;
                let k = r.read_u32().await?;
                log.write(format!(r#"{{"t":{},"proto":"vnc","ev":"key","code":"{k:#06x}","down":{down}}}"#, now_ms()));
            }
            5 => {
                let mask = r.read_u8().await?;
                let (x, y) = (r.read_u16().await?, r.read_u16().await?);
                log.write(format!(r#"{{"t":{},"proto":"vnc","ev":"mouse","mask":{mask},"x":{x},"y":{y}}}"#, now_ms()));
            }
            6 => {
                let mut b = [0u8; 3];
                r.read_exact(&mut b).await?;
                let n = r.read_u32().await? as usize;
                let mut b = vec![0u8; n.min(1 << 20)];
                r.read_exact(&mut b).await?;
            }
            t => {
                writer.abort();
                anyhow::bail!("알 수 없는 메시지 {t}");
            }
        }
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    env_logger::init();
    let args: Vec<String> = std::env::args().collect();
    let get = |k: &str, d: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1)).cloned().unwrap_or(d.into());
    let size = get("--size", "1920x1080");
    let (w, h) = size.split_once('x').context("--size WxH")?;
    let o = Opts {
        w: w.parse()?,
        h: h.parse()?,
        mode: if get("--mode", "partial") == "full" { Mode::Full } else { Mode::Partial },
        period: Duration::from_secs(1) / get("--fps", "60").parse::<u32>()?,
    };
    let path = get("--log", "");
    let log = Log(Arc::new(Mutex::new((!path.is_empty()).then(|| std::fs::File::create(&path)).transpose()?)));

    let vnc = TcpListener::bind(("127.0.0.1", get("--vnc-port", "35900").parse()?)).await?;
    let (vo, vlog) = (o.clone(), log.clone());
    tokio::spawn(async move {
        while let Ok((s, _)) = vnc.accept().await {
            let (o, log) = (vo.clone(), vlog.clone());
            tokio::spawn(async move {
                log.write(format!(r#"{{"t":{},"proto":"vnc","ev":"connect"}}"#, now_ms()));
                let r = vnc_client(s, o, log.clone()).await;
                log.write(format!(r#"{{"t":{},"proto":"vnc","ev":"disconnect","detail":"{r:?}"}}"#, now_ms()));
            });
        }
    });

    let rdp_port: u16 = get("--rdp-port", "33890").parse()?;
    let listener = TcpListener::bind(("127.0.0.1", rdp_port)).await?;
    println!("준비됨: {}x{} {:?} rdp={rdp_port}", o.w, o.h, o.mode);
    // 서버 future가 Send가 아니므로 LocalSet에서 연결마다 서버를 하나씩 돌립니다.
    let (acc, public_key) = acceptor()?;
    let nla = get("--nla", "");
    let nla = nla.split_once(':').map(|(u, p)| (u.to_string(), p.to_string()));
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async move {
            loop {
                let (s, _) = listener.accept().await?;
                s.set_nodelay(true)?;
                let (acc, o, log) = (acc.clone(), o.clone(), log.clone());
                let (public_key, nla) = (public_key.clone(), nla.clone());
                tokio::task::spawn_local(async move {
                    log.write(format!(r#"{{"t":{},"proto":"rdp","ev":"connect"}}"#, now_ms()));
                    let server = RdpServer::builder().with_addr(([127, 0, 0, 1], 0));
                    let server = if nla.is_some() { server.with_hybrid(acc, public_key) } else { server.with_tls(acc) };
                    let mut server = server
                        .with_input_handler(Input(log.clone()))
                        .with_display_handler(Display(o))
                        .build();
                    server.set_credentials(nla.map(|(username, password)| Credentials { username, password: password.into(), domain: None }));
                    let r = server.run_connection(s).await.map_err(|e| format!("{e}"));
                    log.write(format!(r#"{{"t":{},"proto":"rdp","ev":"disconnect","detail":"{r:?}"}}"#, now_ms()));
                });
            }
        })
        .await
}
