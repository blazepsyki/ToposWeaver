//! 제품의 iced 렌더러 비교 측정. 사용법: topos-iced-bench 1920x1080 full|partial fps 초
#![allow(dead_code)]

#[path = "../../gpui-shell/ui/src/procstat.rs"]
mod procstat;
#[path = "../../../src/remote_display/mod.rs"]
mod remote_display;
#[path = "../../gpui-shell/core/src/scene.rs"]
mod scene;

use futures::{SinkExt as _, Stream};
use iced::widget::shader;
use iced::{Element, Length, Rectangle, Subscription, Task, mouse, window};
use remote_display::renderer::{RemoteDisplayFrame, RemoteDisplayProgram};
use remote_display::{FrameUpdate, RemoteDisplayState};
use std::sync::Mutex;
use std::time::{Duration, Instant};

struct Args {
    w: usize,
    h: usize,
    mode: scene::Mode,
    fps: u32,
    secs: f64,
}

fn args() -> Args {
    let a: Vec<String> = std::env::args().collect();
    let (w, h) = a[1].split_once('x').unwrap();
    Args {
        w: w.parse().unwrap(),
        h: h.parse().unwrap(),
        mode: if a[2] == "full" { scene::Mode::Full } else { scene::Mode::Partial },
        fps: a[3].parse().unwrap(),
        secs: a[4].parse().unwrap(),
    }
}

/// 그린 프레임: (마지막 frame_seq, 새 화면을 그린 횟수, 지연 ms)
static DRAWN: Mutex<(u64, u64, Vec<f64>)> = Mutex::new((0, 0, Vec::new()));

struct Counted(RemoteDisplayProgram);
impl<M> shader::Program<M> for Counted {
    type State = ();
    type Primitive = RemoteDisplayFrame;
    fn draw(&self, s: &(), c: mouse::Cursor, b: Rectangle) -> RemoteDisplayFrame {
        let mut d = DRAWN.lock().unwrap();
        if d.0 != self.0.frame_seq {
            d.0 = self.0.frame_seq;
            d.1 += 1;
            if let Some(t) = scene::read_clock(&self.0.frame, self.0.tex_width as usize) {
                d.2.push(scene::now_ms().wrapping_sub(t) as f64);
            }
        }
        <RemoteDisplayProgram as shader::Program<M>>::draw(&self.0, s, c, b)
    }
}

#[derive(Debug, Clone)]
enum Msg {
    Frames(Vec<FrameUpdate>),
    Tick,
}

struct App {
    display: RemoteDisplayState,
    start: Instant,
    base: Option<(Instant, f64, u64)>,
}

/// 제품의 RDP worker처럼 바뀐 영역을 Vec으로 복사해 채널로 보내고, 밀린 묶음은 합칩니다.
fn frames() -> impl Stream<Item = Msg> {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Vec<FrameUpdate>>();
    std::thread::spawn(move || {
        let a = args();
        let mut sc = scene::Scene::new(a.w, a.h, a.mode);
        let period = Duration::from_secs(1) / a.fps;
        let mut next = Instant::now();
        let mut first = true;
        loop {
            let mut rects = sc.advance();
            if std::mem::take(&mut first) {
                rects = vec![scene::Rect { x: 0, y: 0, w: a.w, h: a.h }];
            }
            let ups = rects
                .into_iter()
                .map(|r| {
                    let rgba = sc.extract(r);
                    if r.w == a.w && r.h == a.h {
                        FrameUpdate::Full { width: a.w as u16, height: a.h as u16, rgba }
                    } else {
                        FrameUpdate::Rect { x: r.x as u16, y: r.y as u16, width: r.w as u16, height: r.h as u16, rgba }
                    }
                })
                .collect();
            if tx.send(ups).is_err() {
                return;
            }
            next += period;
            let now = Instant::now();
            if next > now { std::thread::sleep(next - now) } else { next = now }
        }
    });
    iced::stream::channel(1, async move |mut out: futures::channel::mpsc::Sender<Msg>| {
        while let Some(mut m) = rx.recv().await {
            while let Ok(more) = rx.try_recv() {
                m.extend(more);
            }
            let _ = out.send(Msg::Frames(m)).await;
        }
    })
}

impl App {
    fn update(&mut self, m: Msg) -> Task<Msg> {
        match m {
            Msg::Frames(f) => {
                self.display.apply_batch(f);
            }
            Msg::Tick => {
                let a = args();
                let now = Instant::now();
                if self.base.is_none() && self.start.elapsed().as_secs_f64() > 2.0 {
                    let mut d = DRAWN.lock().unwrap();
                    d.2.clear();
                    self.base = Some((now, procstat::cpu_seconds(), d.1));
                }
                if let Some((t, cpu, n)) = self.base
                    && t.elapsed().as_secs_f64() >= a.secs
                {
                    let el = t.elapsed().as_secs_f64();
                    let mut d = DRAWN.lock().unwrap();
                    let (p, ws) = procstat::memory_mb();
                    let (fps, cpu) = ((d.1 - n) as f64 / el, (procstat::cpu_seconds() - cpu) / el * 100.0);
                    let l = &mut d.2;
                    println!(
                        r#"{{"ui":"iced","size":"{}x{}","mode":"{:?}","src_fps":{},"drawn_fps":{fps:.1},"cpu_core_pct":{cpu:.0},"private_mb":{p:.0},"ws_mb":{ws:.0},"lat_p50":{:.0},"lat_p95":{:.0},"lat_max":{:.0}}}"#,
                        a.w, a.h, a.mode, a.fps,
                        procstat::percentile(l, 0.5), procstat::percentile(l, 0.95), procstat::percentile(l, 1.0)
                    );
                    return iced::exit();
                }
            }
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Msg> {
        let d = &self.display;
        shader(Counted(RemoteDisplayProgram {
            frame: d.rgba.clone(),
            tex_width: d.width as u32,
            tex_height: d.height as u32,
            dirty_rects: d.dirty_rects.clone(),
            full_upload: d.full_upload,
            frame_seq: d.frame_seq,
            source_id: d.source_id,
        }))
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }

    fn subscription(&self) -> Subscription<Msg> {
        Subscription::batch([
            Subscription::run(frames),
            iced::time::every(Duration::from_millis(100)).map(|_| Msg::Tick),
        ])
    }
}

fn main() -> iced::Result {
    iced::application(
        || {
            let a = args();
            App { display: RemoteDisplayState::new(a.w as u16, a.h as u16), start: Instant::now(), base: None }
        },
        App::update,
        App::view,
    )
    .subscription(App::subscription)
    .title("ToposWeaver iced 비교 측정")
    .window(window::Settings { size: iced::Size::new(1600.0, 900.0), ..Default::default() })
    .run()
}
