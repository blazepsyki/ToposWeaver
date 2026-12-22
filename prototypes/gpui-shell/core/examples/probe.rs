//! UI 없이 프로토콜 경로만 확인합니다. 사용법: probe rdp|vnc 포트 WxH 초
use std::time::{Duration, Instant};
use topos_proto_core::{Input, SessionManager, Spec, Status, scene};

fn main() {
    env_logger::init();
    let a: Vec<String> = std::env::args().collect();
    let (w, h) = a[3].split_once('x').unwrap();
    let port = a[2].parse().unwrap();
    let host = "127.0.0.1".to_string();
    let spec = match a[1].as_str() {
        "rdp" => Spec::Rdp { host, port, user: "t".into(), password: "t".into(), w: w.parse().unwrap(), h: h.parse().unwrap() },
        _ => Spec::Vnc { host, port, password: String::new() },
    };
    let m = SessionManager::new().unwrap();
    let s = m.open("probe", spec);
    let t0 = Instant::now();
    while s.status() == Status::Connecting && t0.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(10));
    }
    println!("{:?} ({:?})", s.status(), t0.elapsed());
    // 한/영, 한자: 101키 A형(오른쪽 Alt/Ctrl 자리)과 전용 키 두 배열
    for (sc, ext, vk) in [(0x72, false, 0x15), (0x71, false, 0x19), (0x38, true, 0x15), (0x1D, true, 0x19), (0x1E, false, 0x41)] {
        for down in [true, false] {
            s.send(Input::Key { scancode: sc, extended: ext, vk, down });
        }
    }
    let (mut lat, mut last, mut bad) = (vec![], 0, 0);
    let t = Instant::now();
    let secs: u64 = a[4].parse().unwrap();
    while t.elapsed() < Duration::from_secs(secs) {
        {
            let scr = s.screen.lock().unwrap();
            match scene::read_clock(&scr.data, scr.w) {
                Some(c) if c != last => {
                    last = c;
                    lat.push(scene::now_ms().wrapping_sub(c));
                }
                None => bad += 1,
                _ => {}
            }
        }
        std::thread::sleep(Duration::from_micros(500));
    }
    lat.remove(0);
    lat.sort();
    let n = lat.len();
    println!("{} 새 화면 {:.1}/s, 지연 ms 중앙 {} p95 {} 최대 {}, 시각 판독 실패 {bad}, {:?}", a[1], n as f64 / secs as f64, lat[n / 2], lat[n * 95 / 100], lat[n - 1], s.status());
}
