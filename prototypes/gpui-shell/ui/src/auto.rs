//! 자동 시험. 키와 마우스는 SendInput이 아니라 이 프로그램의 창에만 메시지를 게시해 넣습니다.
//! 따라서 키보드 드라이버와 IME를 거치는 실제 입력을 대신하지는 못합니다.

use crate::app::{self, AppState};
use crate::session_panel::PaintLogs;
use crate::{arg, procstat};
use gpui::{prelude::*, *};
use gpui_component::ActiveTheme as _;
use gpui_component::dock::{DockPlacement, InsertTarget, PaneRef};
use gpui_component::{Placement, Theme};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};
use topos_proto_core::Status;
use windows_sys::Win32::UI::Input::Ime::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

type Cx = AsyncWindowContext;

pub fn start(name: String, window: &mut Window, cx: &mut App) {
    window
        .spawn(cx, async move |cx| {
            let r = match name.as_str() {
                "bench" => bench(cx).await,
                "e2e" => e2e(cx).await,
                "restore" => restore(cx).await,
                "flood" => flood(cx).await,
                "ime" => ime(cx).await,
                other => Err(anyhow::anyhow!("모르는 시험 {other}")),
            };
            if let Err(e) = &r {
                println!("{}", json!({ "test": name, "error": format!("{e:#}") }));
            }
            std::process::exit(r.is_err() as i32);
        })
        .detach();
}

async fn sleep(ms: u64, cx: &Cx) {
    cx.background_executor().timer(Duration::from_millis(ms)).await;
}

/// 조건이 맞을 때까지 기다리고 걸린 시간(ms)을 돌려줍니다.
async fn until(limit_ms: u64, cx: &mut Cx, mut f: impl FnMut(&mut Window, &mut App) -> bool) -> Option<f64> {
    let t = Instant::now();
    loop {
        if cx.update(|w, cx| f(w, cx)).unwrap_or(false) {
            return Some(t.elapsed().as_secs_f64() * 1e3);
        }
        if t.elapsed().as_millis() as u64 > limit_ms {
            return None;
        }
        sleep(1, cx).await;
    }
}

fn round(v: f64) -> f64 {
    (v * 10.).round() / 10.
}

/// 이후 구간만 재도록 기록을 비웁니다.
fn reset_logs(cx: &mut Cx) {
    let _ = cx.update(|_, cx| {
        for l in cx.default_global::<PaintLogs>().0.values_mut() {
            l.fresh.clear();
            l.latency.clear();
            l.cost.clear();
            l.paints = 0;
        }
    });
}

/// 한 세션의 화면 흐름 요약: 새 화면 수/초, 가장 긴 공백, 지연.
fn flow(id: &str, secs: f64, cx: &mut Cx) -> Value {
    cx.update(|_, cx| {
        let Some(l) = cx.default_global::<PaintLogs>().0.get_mut(id) else { return Value::Null };
        let gap = l.fresh.windows(2).map(|w| (w[1] - w[0]).as_secs_f64() * 1e3).fold(0., f64::max);
        json!({
            "fps": round(l.fresh.len() as f64 / secs), "paints_s": round(l.paints as f64 / secs), "max_gap_ms": round(gap),
            "lat_p50": procstat::percentile(&mut l.latency, 0.5), "lat_p95": procstat::percentile(&mut l.latency, 0.95),
            "paint_ms_p50": round(procstat::percentile(&mut l.cost, 0.5)), "paint_ms_p95": round(procstat::percentile(&mut l.cost, 0.95)),
        })
    })
    .unwrap_or(Value::Null)
}

fn connects(cx: &mut Cx) -> Value {
    cx.update(|_, cx| {
        let m = &cx.global::<AppState>().manager;
        m.list().iter().map(|s| json!([s.id, format!("{:?}", s.status()), s.metrics.connects.load(Relaxed)])).collect()
    })
    .unwrap_or(Value::Null)
}

fn hwnd(cx: &mut Cx) -> isize {
    cx.update(|w, _| app::hwnd(w)).unwrap_or(0)
}

fn post(h: isize, msg: u32, w: usize, l: isize) {
    unsafe { PostMessageW(h as _, msg, w, l) };
}

fn post_key(h: isize, vk: u16, scan: u8, ext: bool, down: bool, sys: bool) {
    let mut l = 1 | (scan as isize) << 16 | (ext as isize) << 24 | (sys as isize) << 29;
    if !down {
        l |= 3 << 30;
    }
    let msg = match (down, sys) {
        (true, false) => WM_KEYDOWN,
        (false, false) => WM_KEYUP,
        (true, true) => WM_SYSKEYDOWN,
        (false, true) => WM_SYSKEYUP,
    };
    post(h, msg, vk as usize, l);
}

fn focus(id: &str, cx: &mut Cx) {
    let id = id.to_string();
    let _ = cx.update(|window, cx| {
        let Some((ws, _)) = cx.global::<AppState>().workspace.clone() else { return };
        let Some(ws) = ws.upgrade() else { return };
        if let Some(p) = ws.read(cx).find(&id, cx) {
            let dock = ws.read(cx).dock.clone();
            dock.update(cx, |d, cx| d.select_panel(p, window, cx));
        }
        if let Some(e) = ws.read(cx).entity(&id, cx) {
            window.focus(&e.read(cx).focus_handle(cx), cx);
        }
    });
}

async fn wait_connected(ids: &[&str], cx: &mut Cx) -> anyhow::Result<()> {
    let ids: Vec<String> = ids.iter().map(|s| s.to_string()).collect();
    until(10_000, cx, |_, cx| {
        ids.iter().all(|id| app::session(id, cx).is_some_and(|s| s.status() == Status::Connected))
    })
    .await
    .ok_or_else(|| anyhow::anyhow!("연결되지 않은 세션이 있습니다"))?;
    Ok(())
}

async fn bench(cx: &mut Cx) -> anyhow::Result<()> {
    let secs: f64 = arg("--secs").unwrap_or("8".into()).parse()?;
    sleep(2000, cx).await;
    reset_logs(cx);
    let frames = record_frames(cx);
    let (t, cpu) = (Instant::now(), procstat::cpu_seconds());
    sleep((secs * 1000.) as u64, cx).await;
    let el = t.elapsed().as_secs_f64();
    let cpu = (procstat::cpu_seconds() - cpu) / el * 100.;
    let (p, ws) = procstat::memory_mb();
    let frames = frame_stats(&frames);
    let mut v = flow("synthetic", el, cx);
    let o = v.as_object_mut().unwrap();
    o.insert("ui".into(), json!("gpui"));
    o.insert("frame_ms".into(), frames);
    o.insert("size".into(), json!(arg("--size")));
    o.insert("mode".into(), json!(arg("--mode")));
    o.insert("src_fps".into(), json!(arg("--fps")));
    o.insert("tile".into(), json!(arg("--tile").unwrap_or("256".into())));
    o.insert("cpu_core_pct".into(), json!(cpu.round()));
    o.insert("private_mb".into(), json!(p.round()));
    o.insert("ws_mb".into(), json!(ws.round()));
    println!("{v}");
    Ok(())
}

async fn e2e(cx: &mut Cx) -> anyhow::Result<()> {
    wait_connected(&["터미널", "rdp", "vnc"], cx).await?;
    let h = hwnd(cx);
    // RDP와 VNC를 나란히 놓아 둘 다 그려지게 합니다.
    split("vnc", "rdp", Placement::Bottom, cx);
    sleep(1500, cx).await;
    reset_logs(cx);
    sleep(3000, cx).await;
    println!("{}", json!({ "test": "두 원격 화면 동시 표시", "rdp": flow("rdp", 3., cx), "vnc": flow("vnc", 3., cx), "sessions": connects(cx) }));

    // 1. 원격 키 전달. 시험 서버의 기록과 대조합니다.
    let keys: [(u16, u8, bool, bool); 9] = [
        (0x15, 0x72, false, false), // 한/영 전용 키
        (0x19, 0x71, false, false), // 한자 전용 키
        (0x15, 0x38, true, false),  // 오른쪽 Alt 자리 한/영
        (0x19, 0x1D, true, false),  // 오른쪽 Ctrl 자리 한자
        (0x47, 0x22, false, false), // g
        (0x4B, 0x25, false, false), // k
        (0x0D, 0x1C, false, false), // Enter
        (0x25, 0x4B, true, false),  // 왼쪽 화살표
        (0x73, 0x3E, false, true),  // Alt를 누른 F4(WM_SYSKEYDOWN)
    ];
    for id in ["rdp", "vnc"] {
        focus(id, cx);
        sleep(200, cx).await;
        for (vk, sc, ext, sys) in keys {
            for down in [true, false] {
                post_key(h, vk, sc, ext, down, sys);
            }
        }
        sleep(300, cx).await;
        // 누른 채 포커스를 잃으면 떼는 신호가 가야 합니다.
        post_key(h, 0x10, 0x2A, false, true, false);
        sleep(100, cx).await;
        focus("터미널", cx);
        sleep(200, cx).await;
    }
    // Alt+F4를 원격으로 보냈으므로 이 창은 살아 있어야 하고, 터미널에는 글자가 새지 않아야 합니다.
    let leaked = cx.update(|_, cx| cx.default_global::<PaintLogs>().0["터미널"].text.contains("gk"))?;
    println!("{}", json!({ "test": "원격 키", "terminal_leak": leaked, "window_alive": true }));

    // 로컬 IME가 원격 화면에서는 꺼지고 터미널에서는 켜지는지.
    let mut imc = vec![];
    for id in ["rdp", "터미널", "vnc", "터미널"] {
        focus(id, cx);
        sleep(300, cx).await;
        let on = unsafe {
            let c = ImmGetContext(h as _);
            let on = !c.is_null();
            if on {
                ImmReleaseContext(h as _, c);
            }
            on
        };
        imc.push(json!([id, on]));
    }
    println!("{}", json!({ "test": "로컬 IME 연결 여부", "state": imc }));

    // 2. 연결 중 배치 변경 60회
    reset_logs(cx);
    let t = Instant::now();
    let places = [Placement::Left, Placement::Right, Placement::Top, Placement::Bottom];
    let ids = ["rdp", "vnc", "터미널"];
    for n in 0..60 {
        let (a, b) = (ids[n % 3], ids[(n + 1 + n / 3 % 2) % 3]);
        if n % 7 == 6 { merge(a, b, cx) } else { split(a, b, places[n * 5 % 4], cx) }
        sleep(50, cx).await;
    }
    // 마지막에는 둘 다 보이도록 놓습니다.
    split("vnc", "rdp", Placement::Bottom, cx);
    split("터미널", "rdp", Placement::Left, cx);
    sleep(300, cx).await;
    let el = t.elapsed().as_secs_f64();
    println!("{}", json!({ "test": "배치 변경 60회", "rdp": flow("rdp", el, cx), "vnc": flow("vnc", el, cx), "sessions": connects(cx), "panels": panel_ids(cx) }));

    // 3. 분할선 끌기: 실제 마우스 메시지 경로
    drag_splitter(h, cx).await?;

    // 4. 탭을 끌어 다른 패널 옆에 놓기
    drag_tab(h, cx).await?;

    // 5. 배치 저장 -> 기본 배치 -> 저장한 배치 다시 적용(패널이 새로 만들어짐)
    let file = cx.update(|_, cx| cx.global::<AppState>().layout_file.clone())?;
    let with = |cx: &mut Cx, f: &mut dyn FnMut(&mut app::Workspace, &mut Window, &mut Context<app::Workspace>)| {
        let _ = cx.update(|w, cx| {
            let ws = cx.global::<AppState>().workspace.clone().unwrap().0.upgrade().unwrap();
            ws.update(cx, |ws, cx| f(ws, w, cx));
        });
    };
    let mut res = Ok(());
    with(cx, &mut |ws, _, cx| res = ws.save(&file, cx));
    res?;
    reset_logs(cx);
    let t = Instant::now();
    with(cx, &mut |ws, w, cx| ws.reset(w, cx));
    sleep(1000, cx).await;
    let mut res = Ok(());
    with(cx, &mut |ws, w, cx| res = ws.load(&file, w, cx));
    res?;
    sleep(1000, cx).await;
    println!("{}", json!({ "test": "배치 파일 교체", "rdp": flow("rdp", t.elapsed().as_secs_f64(), cx), "sessions": connects(cx), "panels": panel_ids(cx) }));

    // 6. 별도 창 분리와 재결합
    cx.update(|_, cx| cx.defer(|cx| app::detach("rdp", cx)))?;
    sleep(1200, cx).await;
    reset_logs(cx);
    sleep(2000, cx).await;
    let inside = panel_ids(cx);
    let windows = cx.update(|_, cx| cx.windows().len())?;
    println!("{}", json!({ "test": "별도 창", "windows": windows, "docked": inside, "rdp": flow("rdp", 2., cx), "sessions": connects(cx) }));
    cx.update(|_, cx| cx.defer(|cx| app::attach("rdp", cx)))?;
    sleep(800, cx).await;
    reset_logs(cx);
    sleep(1500, cx).await;
    let windows = cx.update(|_, cx| cx.windows().len())?;
    println!("{}", json!({ "test": "재결합", "windows": windows, "docked": panel_ids(cx), "rdp": flow("rdp", 1.5, cx), "sessions": connects(cx) }));

    // 7. 실행 중 테마 파일 수정. 복사본 폴더(--skins)를 준 경우에만 파일을 고칩니다.
    if arg("--skins").is_some() {
        let dir = cx.update(|_, cx| cx.global::<AppState>().skins.join("themes/topos.json"))?;
        let before = cx.update(|_, cx| (cx.theme().theme_name().to_string(), cx.theme().background))?;
        let src = std::fs::read_to_string(&dir)?;
        let new: Hsla = rgb(0x203040).into();
        std::fs::write(&dir, src.replace("#1b1f24", "#203040"))?;
        let took = until(5000, cx, |_, cx| cx.theme().background == new).await;
        // 깨진 파일을 넣어도 쓰던 테마가 유지돼야 합니다.
        std::fs::write(&dir, "{ 깨진 JSON")?;
        sleep(1500, cx).await;
        let kept = cx.update(|_, cx| cx.theme().background == new)?;
        std::fs::write(&dir, &src)?;
        until(5000, cx, |_, cx| gpui_component::ThemeRegistry::global(cx).themes().contains_key("Topos 밝게")).await;
        let t = Instant::now();
        let switched = cx.update(|_, cx| app::apply_theme("Topos 밝게", cx))?;
        let light = cx.update(|_, cx| !Theme::global(cx).is_dark())?;
        println!("{}", json!({ "test": "테마", "before": format!("{before:?}"), "file_edit_ms": took.map(round), "kept_on_broken_file": kept,
            "switched": switched && light, "switch_ms": round(t.elapsed().as_secs_f64() * 1e3), "sessions": connects(cx) }));
    }
    let mut res = Ok(());
    with(cx, &mut |ws, _, cx| res = ws.save(&file, cx));
    res
}

/// 두 번째 실행: 저장된 배치가 그대로 복원되는지 비교합니다.
async fn restore(cx: &mut Cx) -> anyhow::Result<()> {
    wait_connected(&["터미널", "rdp", "vnc"], cx).await?;
    sleep(800, cx).await;
    let file = cx.update(|_, cx| cx.global::<AppState>().layout_file.clone())?;
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&file)?)?;
    let now = cx.update(|_, cx| {
        let ws = cx.global::<AppState>().workspace.clone().unwrap().0.upgrade().unwrap();
        serde_json::to_value(ws.read(cx).dock.read(cx).dump(cx)).unwrap()
    })?;
    let text = std::fs::read_to_string(&file)?;
    println!("{}", json!({ "test": "재시작 복원", "same": near(&saved, &now), "secret_in_file": text.contains("127.0.0.1") || text.contains("password"), "bytes": text.len(), "panels": panel_ids(cx), "sessions": connects(cx) }));
    if !near(&saved, &now) {
        println!("{}", json!({ "saved": saved, "now": now }));
    }
    Ok(())
}

/// 숫자는 1픽셀까지 같은 값으로 봅니다.
fn near(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => (a.as_f64().unwrap() - b.as_f64().unwrap()).abs() <= 1.0,
        (Value::Array(a), Value::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| near(a, b)),
        (Value::Object(a), Value::Object(b)) => a.len() == b.len() && a.iter().all(|(k, v)| b.get(k).is_some_and(|w| near(v, w))),
        _ => a == b,
    }
}

fn panel_ids(cx: &mut Cx) -> Vec<String> {
    cx.update(|_, cx| {
        let ws = cx.global::<AppState>().workspace.clone().unwrap().0.upgrade().unwrap();
        ws.read(cx).panels(cx).into_iter().map(|p| p.0).collect()
    })
    .unwrap_or_default()
}

fn move_to(id: &str, near: &str, cx: &mut Cx, target: impl FnOnce(gpui_component::dock::NodeId) -> InsertTarget) {
    let (id, near) = (id.to_string(), near.to_string());
    let _ = cx.update(|window, cx| {
        let ws = cx.global::<AppState>().workspace.clone().unwrap().0.upgrade().unwrap();
        let (a, b, dock) = {
            let w = ws.read(cx);
            (w.find(&id, cx), w.find(&near, cx), w.dock.clone())
        };
        let (Some(a), Some(b)) = (a, b) else { return };
        let node = dock.read(cx).layout(DockPlacement::Center).and_then(|t| t.find_panel_node(b));
        if let Some(node) = node {
            dock.update(cx, |d, cx| d.move_panel(a, target(node), window, cx));
        }
    });
}

fn split(id: &str, near: &str, placement: Placement, cx: &mut Cx) {
    move_to(id, near, cx, |node| InsertTarget::Split { node, placement, size: None });
}

fn merge(id: &str, near: &str, cx: &mut Cx) {
    move_to(id, near, cx, |node| InsertTarget::Tabs { node, ix: None, activate: true });
}

fn mouse_l(p: Point<Pixels>, scale: f32) -> isize {
    let (x, y) = ((f32::from(p.x) * scale).round() as i32, (f32::from(p.y) * scale).round() as i32);
    ((y as u16 as u32) << 16 | x as u16 as u32) as isize
}

/// 매 프레임 시각을 기록합니다.
fn record_frames(cx: &mut Cx) -> Rc<RefCell<Vec<Instant>>> {
    fn next(v: Rc<RefCell<Vec<Instant>>>, w: &mut Window) {
        w.on_next_frame(move |w, _| {
            v.borrow_mut().push(Instant::now());
            if Rc::strong_count(&v) > 1 {
                next(v.clone(), w);
                // on_next_frame이 새 참조를 갖게 되므로 이 참조는 여기서 버려집니다.
            }
        });
    }
    let v = Rc::new(RefCell::new(vec![]));
    let _ = cx.update(|w, _| next(v.clone(), w));
    v
}

fn frame_stats(v: &Rc<RefCell<Vec<Instant>>>) -> Value {
    let v = v.borrow();
    let mut d: Vec<f64> = v.windows(2).map(|w| (w[1] - w[0]).as_secs_f64() * 1e3).collect();
    json!({ "frames": d.len(), "p50": round(procstat::percentile(&mut d, 0.5)), "p95": round(procstat::percentile(&mut d, 0.95)), "max": round(procstat::percentile(&mut d, 1.0)) })
}

fn bounds_of(id: &str, cx: &mut Cx) -> Bounds<Pixels> {
    cx.update(|_, cx| cx.default_global::<PaintLogs>().0.get(id).map(|l| l.bounds).unwrap_or_default()).unwrap_or_default()
}

async fn drag_splitter(h: isize, cx: &mut Cx) -> anyhow::Result<()> {
    let scale = cx.update(|w, _| w.scale_factor())?;
    let b0 = bounds_of("rdp", cx);
    let y = b0.origin.y + b0.size.height / 2.;
    // 경계 막대의 정확한 자리는 스킨에 따라 달라 몇 픽셀을 훑어 봅니다.
    for off in [-1., 0., -2., -3., 1., -4.] {
        let x = b0.left() + px(off);
        post(h, WM_MOUSEMOVE, 0, mouse_l(point(x, y), scale));
        sleep(60, cx).await;
        post(h, WM_LBUTTONDOWN, 1, mouse_l(point(x, y), scale));
        sleep(60, cx).await;
        reset_logs(cx);
        let frames = record_frames(cx);
        let t = Instant::now();
        let mut follow = vec![];
        while t.elapsed() < Duration::from_millis(2500) {
            let dx = (t.elapsed().as_secs_f32() * 3.).sin() * 200.;
            post(h, WM_MOUSEMOVE, 1, mouse_l(point(x + px(dx), y), scale));
            // 끌기 위치가 화면에 반영되기까지의 시간
            let want = b0.left() + px(dx);
            if let Some(ms) = until(100, cx, |_, cx| {
                cx.default_global::<PaintLogs>().0.get("rdp").is_some_and(|l| (l.bounds.left() - want).abs() < px(3.))
            })
            .await
            {
                follow.push(ms);
            }
            sleep(4, cx).await;
        }
        post(h, WM_LBUTTONUP, 0, mouse_l(point(x, y), scale));
        sleep(100, cx).await;
        if follow.is_empty() {
            continue;
        }
        let v = json!({ "test": "분할선 끌기", "handle_offset": off, "moves": follow.len(), "follow_ms_p50": round(procstat::percentile(&mut follow, 0.5)),
            "follow_ms_p95": round(procstat::percentile(&mut follow, 0.95)), "follow_ms_max": round(procstat::percentile(&mut follow, 1.0)),
            "frame_ms": frame_stats(&frames), "rdp": flow("rdp", 2.5, cx) });
        println!("{v}");
        return Ok(());
    }
    println!("{}", json!({ "test": "분할선 끌기", "result": "경계를 잡지 못함", "bounds": format!("{b0:?}") }));
    Ok(())
}

fn tree(cx: &mut Cx) -> String {
    cx.update(|_, cx| {
        let ws = cx.global::<AppState>().workspace.clone().unwrap().0.upgrade().unwrap();
        let ws = ws.read(cx);
        let names = ws.panels(cx);
        fn walk(n: &gpui_component::dock::PaneNode, names: &[(String, gpui_component::dock::PanelId)]) -> String {
            match n.kind() {
                PaneRef::Tabs { panels, .. } => {
                    let v: Vec<_> = panels.iter().filter_map(|p| names.iter().find(|n| n.1 == *p)).map(|n| n.0.as_str()).collect();
                    format!("[{}]", v.join(","))
                }
                PaneRef::Split { children, axis, .. } => {
                    let v: Vec<_> = children.iter().map(|c| walk(c, names)).collect();
                    format!("{}({})", if axis == Axis::Horizontal { "가로" } else { "세로" }, v.join(" "))
                }
            }
        }
        ws.dock.read(cx).layout(DockPlacement::Center).map(|t| walk(t.root(), &names)).unwrap_or_default()
    })
    .unwrap_or_default()
}

async fn drag_tab(h: isize, cx: &mut Cx) -> anyhow::Result<()> {
    let scale = cx.update(|w, _| w.scale_factor())?;
    let (term, rdp) = (bounds_of("터미널", cx), bounds_of("rdp", cx));
    let before = tree(cx);
    let from = point(term.left() + px(30.), term.top() - px(14.));
    let to = point(rdp.right() - px(30.), rdp.top() + rdp.size.height / 2.);
    post(h, WM_MOUSEMOVE, 0, mouse_l(from, scale));
    sleep(80, cx).await;
    post(h, WM_LBUTTONDOWN, 1, mouse_l(from, scale));
    for i in 1..=20 {
        sleep(16, cx).await;
        let k = i as f32 / 20.;
        post(h, WM_MOUSEMOVE, 1, mouse_l(point(from.x + (to.x - from.x) * k, from.y + (to.y - from.y) * k), scale));
    }
    sleep(150, cx).await;
    post(h, WM_LBUTTONUP, 0, mouse_l(to, scale));
    sleep(400, cx).await;
    println!("{}", json!({ "test": "탭 끌어 놓기", "before": before, "after": tree(cx), "sessions": connects(cx) }));
    Ok(())
}

/// 대량 출력 중 다른 터미널의 키 입력이 화면에 나타날 때까지의 시간.
async fn flood(cx: &mut Cx) -> anyhow::Result<()> {
    wait_connected(&["터미널", "대량출력"], cx).await?;
    split("대량출력", "터미널", Placement::Right, cx);
    sleep(1500, cx).await;
    focus("터미널", cx);
    let h = hwnd(cx);
    let mut out = vec![];
    for phase in ["대량 출력 중", "출력 끝난 뒤"] {
        if phase == "출력 끝난 뒤" {
            until(30_000, cx, |_, cx| cx.default_global::<PaintLogs>().0["대량출력"].text.contains("SPEW-END")).await;
            sleep(500, cx).await;
        }
        let bytes = |cx: &mut Cx| cx.update(|_, cx| app::session("대량출력", cx).unwrap().metrics.bytes.load(Relaxed)).unwrap();
        let (b0, t0, cpu) = (bytes(cx), Instant::now(), procstat::cpu_seconds());
        reset_logs(cx);
        let frames = record_frames(cx);
        let mut lat = vec![];
        for i in 0..100u16 {
            let line = |cx: &mut App| cx.default_global::<PaintLogs>().0["터미널"].text.trim_end().lines().last().unwrap_or("").to_string();
            let before = cx.update(|_, cx| line(cx))?;
            let c = (b'a' + (i % 26) as u8) as char;
            let vk = 0x41 + i % 26;
            let sc = unsafe { MapVirtualKeyW(vk as u32, 0) } as u8;
            post_key(h, vk, sc, false, true, false);
            post_key(h, vk, sc, false, false, false);
            let want = format!("{before}{c}");
            if let Some(ms) = until(1000, cx, |_, cx| line(cx) == want).await {
                lat.push(ms);
            }
            sleep(40, cx).await;
            if i % 40 == 39 {
                post_key(h, 0x0D, 0x1C, false, true, false);
                sleep(400, cx).await;
            }
        }
        let el = t0.elapsed().as_secs_f64();
        out.push(json!({ "phase": phase, "n": lat.len(), "p50": round(procstat::percentile(&mut lat, 0.5)), "p95": round(procstat::percentile(&mut lat, 0.95)),
            "max": round(procstat::percentile(&mut lat, 1.0)), "flood_mb_s": round((bytes(cx) - b0) as f64 / el / 1e6), "cpu_core_pct": ((procstat::cpu_seconds() - cpu) / el * 100.).round(), "frame_ms": frame_stats(&frames) }));
    }
    println!("{}", json!({ "test": "대량 출력 중 입력", "result": out }));
    Ok(())
}

use windows_sys::Win32::UI::Input::KeyboardAndMouse::MapVirtualKeyW;

/// IMM32 조합 메시지를 이 창에 직접 만들어 조합 경로를 확인합니다. 실제 IME 입력은 아닙니다.
async fn ime(cx: &mut Cx) -> anyhow::Result<()> {
    wait_connected(&["터미널"], cx).await?;
    sleep(1000, cx).await;
    focus("터미널", cx);
    sleep(300, cx).await;
    let h = hwnd(cx);
    let set = |s: &str, what: u32| -> bool {
        let u: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            let c = ImmGetContext(h as _);
            if c.is_null() {
                return false;
            }
            let ok = ImmSetCompositionStringW(c, what, u.as_ptr().cast(), (u.len() * 2) as u32, std::ptr::null(), 0) != 0;
            ImmReleaseContext(h as _, c);
            ok
        }
    };
    let snap = |cx: &mut Cx| {
        cx.update(|_, cx| {
            let l = &cx.default_global::<PaintLogs>().0["터미널"];
            (l.marked.clone(), l.text.trim_end().lines().last().unwrap_or("").to_string(), l.caret)
        })
    };
    let mut steps = vec![];
    for s in ["ㅎ", "하", "한"] {
        let ok = set(s, SCS_SETSTR);
        // API가 알림을 만들지 않는 환경이 있어, IME가 보내는 것과 같은 메시지를 이 창에 게시합니다.
        if steps.is_empty() {
            post(h, WM_IME_STARTCOMPOSITION, 0, 0);
        }
        post(h, WM_IME_COMPOSITION, 0, (GCS_COMPSTR | GCS_CURSORPOS) as isize);
        let held = unsafe {
            let c = ImmGetContext(h as _);
            let mut b = [0u16; 16];
            let n = ImmGetCompositionStringW(c, GCS_COMPSTR, b.as_mut_ptr().cast(), 32);
            ImmReleaseContext(h as _, c);
            String::from_utf16_lossy(&b[..(n.max(0) / 2) as usize])
        };
        sleep(150, cx).await;
        let (marked, line, caret) = snap(cx)?;
        let pos = unsafe {
            let c = ImmGetContext(h as _);
            let mut f: COMPOSITIONFORM = std::mem::zeroed();
            ImmGetCompositionWindow(c, &mut f);
            ImmReleaseContext(h as _, c);
            (f.ptCurrentPos.x, f.ptCurrentPos.y)
        };
        steps.push(json!({ "set": s, "api": ok, "held": held, "marked": marked, "line": line, "caret": caret.map(|c| (f32::from(c.left()), f32::from(c.top()))), "ime_window": pos }));
    }
    unsafe {
        let c = ImmGetContext(h as _);
        ImmNotifyIME(c, NI_COMPOSITIONSTR, CPS_COMPLETE, 0);
        ImmReleaseContext(h as _, c);
    }
    sleep(400, cx).await;
    let (marked, line, _) = snap(cx)?;
    println!("{}", json!({ "test": "IMM 조합 경로", "steps": steps, "after_commit": { "marked": marked, "line": line } }));

    // 핸들러 수준 확인: 조합 -> 다음 글자로 넘어가며 확정 -> 취소 순서를 플랫폼과 같은 호출로 재현합니다.
    cx.update(|window, cx| {
        let ws = cx.global::<AppState>().workspace.clone().unwrap().0.upgrade().unwrap();
        let e = ws.read(cx).entity("터미널", cx).unwrap();
        e.update(cx, |p, cx| {
            for s in ["ㄱ", "그", "글"] {
                p.replace_and_mark_text_in_range(None, s, Some(1..1), window, cx);
            }
            p.replace_text_in_range(None, "글", window, cx);
            p.replace_and_mark_text_in_range(None, "ㅈ", Some(1..1), window, cx);
            p.replace_and_mark_text_in_range(None, "자", Some(1..1), window, cx);
        });
    })?;
    sleep(400, cx).await;
    let mid = snap(cx)?;
    cx.update(|window, cx| {
        let ws = cx.global::<AppState>().workspace.clone().unwrap().0.upgrade().unwrap();
        let e = ws.read(cx).entity("터미널", cx).unwrap();
        e.update(cx, |p, cx| p.replace_text_in_range(None, "자", window, cx));
    })?;
    sleep(400, cx).await;
    let end = snap(cx)?;
    println!("{}", json!({ "test": "조합 처리기", "composing": { "marked": mid.0, "line": mid.1 }, "committed": { "marked": end.0, "line": end.1 } }));
    if let Some(ms) = arg("--hold") {
        sleep(ms.parse()?, cx).await;
    }
    Ok(())
}
