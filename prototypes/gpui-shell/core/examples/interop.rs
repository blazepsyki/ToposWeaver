//! 실제 RDP·VNC 서버에 접속해 키를 보내고 화면을 저장합니다(창 없음).
//! 사용법: interop rdp|vnc 주소:포트 WxH 사용자 명령...   비밀번호는 TOPOS_PASSWORD
//! 명령: 소문자·숫자 한 글자, hangul, hanja(101키 A형 자리), hangul2, hanja2(전용 키 자리),
//!       enter, space, esc, back, down, click:X,Y, wait:ms, shot:파일.ppm
use std::io::Write as _;
use std::time::{Duration, Instant};
use topos_proto_core::{Input, MouseButton, Session, SessionManager, Spec, Status};

const ROWS: [(&str, u8); 4] = [("1234567890", 0x02), ("qwertyuiop", 0x10), ("asdfghjkl", 0x1E), ("zxcvbnm", 0x2C)];

fn key(name: &str) -> Option<(u8, bool, u16)> {
    Some(match name {
        "hangul" => (0x38, true, 0x15),
        "hanja" => (0x1D, true, 0x19),
        "hangul2" => (0x72, false, 0x15),
        "hanja2" => (0x71, false, 0x19),
        "enter" => (0x1C, false, 0x0D),
        "space" => (0x39, false, 0x20),
        "esc" => (0x01, false, 0x1B),
        "back" => (0x0E, false, 0x08),
        "down" => (0x50, true, 0x28),
        _ => {
            let c = name.chars().next().filter(|_| name.len() == 1)?;
            let (at, base) = ROWS.iter().find_map(|(r, b)| r.find(c).map(|i| (i, *b)))?;
            (base + at as u8, false, c.to_ascii_uppercase() as u16)
        }
    })
}

fn shot(s: &Session, path: &str) -> std::io::Result<()> {
    let scr = s.screen.lock().unwrap();
    let mut out = format!("P6 {} {} 255\n", scr.w, scr.h).into_bytes();
    out.extend(scr.data.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0]]));
    std::fs::File::create(path)?.write_all(&out)
}

fn main() -> anyhow::Result<()> {
    env_logger::init();
    let a: Vec<String> = std::env::args().collect();
    anyhow::ensure!(a.len() > 4, "interop rdp|vnc 주소:포트 WxH 사용자 명령...");
    let (host, port) = a[2].rsplit_once(':').unwrap();
    let (host, port) = (host.to_string(), port.parse()?);
    let (w, h) = a[3].split_once('x').unwrap();
    let password = std::env::var("TOPOS_PASSWORD").unwrap_or_default();
    let spec = match a[1].as_str() {
        "rdp" => Spec::Rdp { host, port, user: a[4].clone(), password, w: w.parse()?, h: h.parse()? },
        _ => Spec::Vnc { host, port, password },
    };
    let s = SessionManager::new()?;
    let s = (s.open("interop", spec), s);
    let (s, _manager) = (&s.0, &s.1);
    let t = Instant::now();
    while s.status() == Status::Connecting && t.elapsed() < Duration::from_secs(15) {
        std::thread::sleep(Duration::from_millis(10));
    }
    println!("{:?} {:?}", s.status(), t.elapsed());
    for c in &a[5..] {
        match c.split_once(':') {
            Some(("wait", ms)) => std::thread::sleep(Duration::from_millis(ms.parse()?)),
            Some(("shot", path)) => shot(s, path)?,
            Some(("click", at)) => {
                let (x, y) = at.split_once(',').unwrap();
                s.send(Input::MouseMove { x: x.parse()?, y: y.parse()? });
                for down in [true, false] {
                    s.send(Input::MouseButton { button: MouseButton::Left, down });
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
            _ => {
                let (scancode, extended, vk) = key(c).ok_or_else(|| anyhow::anyhow!("모르는 명령: {c}"))?;
                for down in [true, false] {
                    s.send(Input::Key { scancode, extended, vk, down });
                    std::thread::sleep(Duration::from_millis(40));
                }
            }
        }
    }
    let scr = s.screen.lock().unwrap();
    println!("{:?} 화면 {}x{} 갱신 {} 수신 {}바이트", s.status(), scr.w, scr.h, s.metrics.updates.load(std::sync::atomic::Ordering::Relaxed), s.metrics.bytes.load(std::sync::atomic::Ordering::Relaxed));
    Ok(())
}
