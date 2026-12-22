//! 시제품 백엔드. UI 라이브러리에 의존하지 않습니다.
//! 연결은 SessionManager가 소유하고, UI 패널은 세션 ID로만 참조합니다.

pub mod rdp;
pub mod scene;
pub mod screen;
pub mod terminal;
pub mod vnc;

use screen::Screen;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use tokio::sync::{mpsc, watch};

#[derive(Debug, Clone, PartialEq)]
pub enum Spec {
    Terminal { program: String, args: Vec<String> },
    Rdp { host: String, port: u16, user: String, password: String, w: u16, h: u16 },
    Vnc { host: String, port: u16, password: String },
    /// 네트워크와 디코더 없이 UI 렌더링만 재기 위한 화면.
    Synthetic { w: usize, h: usize, mode: scene::Mode, fps: u32 },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    Connecting,
    Connected,
    Closed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
}

#[derive(Debug, Clone)]
pub enum Input {
    /// 터미널로 보낼 바이트.
    Bytes(Vec<u8>),
    /// 원격 화면으로 보낼 물리 키. scancode는 Windows set 1 값입니다.
    Key { scancode: u8, extended: bool, vk: u16, down: bool },
    MouseMove { x: u16, y: u16 },
    MouseButton { button: MouseButton, down: bool },
    Wheel { delta: i16 },
    /// 터미널 칸 수.
    Resize { cols: u16, rows: u16 },
    /// 눌린 키를 모두 뗍니다(포커스를 잃었을 때).
    ReleaseAll,
    Close,
}

#[derive(Default)]
pub struct Metrics {
    pub updates: AtomicU64,
    pub bytes: AtomicU64,
    /// 이 세션이 연결에 성공한 횟수. 배치를 바꿔도 1이어야 합니다.
    pub connects: AtomicU64,
}

pub struct Session {
    pub id: String,
    pub spec: Spec,
    pub screen: Mutex<Screen>,
    pub term: Option<Arc<terminal::TermState>>,
    pub metrics: Metrics,
    status: Mutex<Status>,
    input: mpsc::UnboundedSender<Input>,
    rev: watch::Sender<u64>,
}

impl Session {
    pub fn send(&self, input: Input) {
        let _ = self.input.send(input);
    }
    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.rev.subscribe()
    }
    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }
    pub fn is_terminal(&self) -> bool {
        self.term.is_some()
    }
    pub(crate) fn set_status(&self, s: Status) {
        if s == Status::Connected {
            self.metrics.connects.fetch_add(1, Relaxed);
        }
        log::info!("[{}] {:?}", self.id, s);
        *self.status.lock().unwrap() = s;
        self.notify();
    }
    pub(crate) fn notify(&self) {
        self.rev.send_modify(|v| *v += 1);
    }
    pub(crate) fn count(&self, bytes: usize) {
        self.metrics.updates.fetch_add(1, Relaxed);
        self.metrics.bytes.fetch_add(bytes as u64, Relaxed);
    }
}

pub struct SessionManager {
    rt: tokio::runtime::Runtime,
    sessions: Mutex<BTreeMap<String, Arc<Session>>>,
}

impl SessionManager {
    pub fn new() -> anyhow::Result<Self> {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().build()?;
        Ok(Self { rt, sessions: Mutex::default() })
    }

    /// 세션을 엽니다. 같은 ID가 이미 있으면 새로 연결하지 않고 기존 세션을 돌려줍니다.
    pub fn open(&self, id: &str, spec: Spec) -> Arc<Session> {
        let mut map = self.sessions.lock().unwrap();
        if let Some(s) = map.get(id) {
            return s.clone();
        }
        let (tx, rx) = mpsc::unbounded_channel();
        let (w, h) = match &spec {
            Spec::Rdp { w, h, .. } => (*w as usize, *h as usize),
            Spec::Synthetic { w, h, .. } => (*w, *h),
            _ => (1, 1),
        };
        let term = matches!(spec, Spec::Terminal { .. }).then(|| Arc::new(terminal::TermState::new(80, 24, tx.clone())));
        let s = Arc::new(Session {
            id: id.into(),
            spec: spec.clone(),
            screen: Mutex::new(Screen::new(w, h)),
            term,
            metrics: Metrics::default(),
            status: Mutex::new(Status::Connecting),
            input: tx,
            rev: watch::channel(0).0,
        });
        map.insert(id.into(), s.clone());
        let session = s.clone();
        match spec {
            Spec::Terminal { program, args } => {
                std::thread::spawn(move || {
                    let r = terminal::run(&session, &program, &args, rx);
                    session.set_status(closed(r));
                });
            }
            Spec::Rdp { .. } => {
                // ironrdp의 연결 future는 Send가 아니어서 전용 스레드에서 돌립니다.
                std::thread::spawn(move || {
                    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
                    let r = rt.block_on(rdp::run(&session, rx));
                    session.set_status(closed(r));
                });
            }
            Spec::Vnc { .. } => {
                self.rt.spawn(async move {
                    let r = vnc::run(&session, rx).await;
                    session.set_status(closed(r));
                });
            }
            Spec::Synthetic { w, h, mode, fps } => {
                std::thread::spawn(move || run_synthetic(&session, w, h, mode, fps, rx));
            }
        }
        s
    }

    pub fn get(&self, id: &str) -> Option<Arc<Session>> {
        self.sessions.lock().unwrap().get(id).cloned()
    }

    pub fn list(&self) -> Vec<Arc<Session>> {
        self.sessions.lock().unwrap().values().cloned().collect()
    }

    /// 사용자가 세션을 끝낼 때만 부릅니다. 패널을 닫거나 옮기는 것은 연결에 영향이 없습니다.
    pub fn close(&self, id: &str) {
        if let Some(s) = self.sessions.lock().unwrap().remove(id) {
            s.send(Input::Close);
        }
    }
}

fn closed(r: anyhow::Result<()>) -> Status {
    Status::Closed(match r {
        Ok(()) => "종료됨".into(),
        Err(e) => format!("{e:#}"),
    })
}

fn run_synthetic(s: &Session, w: usize, h: usize, mode: scene::Mode, fps: u32, mut rx: mpsc::UnboundedReceiver<Input>) {
    let mut sc = scene::Scene::new(w, h, mode);
    s.set_status(Status::Connected);
    let period = std::time::Duration::from_secs(1) / fps;
    let mut next = std::time::Instant::now();
    loop {
        match rx.try_recv() {
            Ok(Input::Close) | Err(mpsc::error::TryRecvError::Disconnected) => break,
            _ => {}
        }
        let rects = sc.advance();
        {
            let mut scr = s.screen.lock().unwrap();
            for r in &rects {
                scr.blit(&sc.data, w * 4, r.x, r.y, r.x, r.y, r.w, r.h);
                s.metrics.bytes.fetch_add((r.w * r.h * 4) as u64, Relaxed);
            }
        }
        s.metrics.updates.fetch_add(1, Relaxed);
        s.notify();
        next += period;
        let now = std::time::Instant::now();
        if next > now {
            std::thread::sleep(next - now);
        } else {
            next = now;
        }
    }
    s.set_status(Status::Closed("종료됨".into()));
}
