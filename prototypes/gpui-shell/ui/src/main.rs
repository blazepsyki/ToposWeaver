//! ToposWeaver GPUI 시제품.
//!
//!   topos-proto-ui [--rdp-port N --vnc-port N --size WxH]   손으로 써 보기
//!   topos-proto-ui --rdp 주소:포트:사용자                   실제 서버(비밀번호는 TOPOS_RDP_PASSWORD)
//!   topos-proto-ui --vnc 주소:포트                          실제 서버(비밀번호는 TOPOS_VNC_PASSWORD)
//!   topos-proto-ui --auto bench|e2e|restore|flood|ime       자동 시험(결과는 표준 출력 JSON)

mod app;
mod auto;
mod keyhook;
mod keylog;
mod procstat;
mod session_panel;

use gpui::{prelude::*, *};
use gpui_component::Root;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use topos_proto_core::{SessionManager, Spec, scene::Mode};

pub fn arg(k: &str) -> Option<String> {
    let a: Vec<String> = std::env::args().collect();
    a.iter().position(|x| x == k).and_then(|i| a.get(i + 1)).cloned()
}

fn specs() -> anyhow::Result<BTreeMap<String, Spec>> {
    let mut m = BTreeMap::new();
    let size = arg("--size").unwrap_or("1920x1080".into());
    let (w, h) = size.split_once('x').unwrap_or(("1920", "1080"));
    let auto = arg("--auto");
    if auto.as_deref() == Some("bench") {
        let mode = if arg("--mode").as_deref() == Some("full") { Mode::Full } else { Mode::Partial };
        let fps = arg("--fps").unwrap_or("60".into()).parse()?;
        m.insert("synthetic".into(), Spec::Synthetic { w: w.parse()?, h: h.parse()?, mode, fps });
        return Ok(m);
    }
    let cmd = |args: &[&str]| Spec::Terminal { program: "cmd.exe".into(), args: args.iter().map(|s| s.to_string()).collect() };
    m.insert("터미널".into(), cmd(&["/Q", "/K", "chcp 65001>nul & prompt $G"]));
    if auto.as_deref() == Some("flood") {
        let me = std::env::current_exe()?.to_string_lossy().to_string();
        m.insert("대량출력".into(), Spec::Terminal { program: me, args: vec!["--spew".into(), "20".into()] });
    }
    if let Some(p) = arg("--rdp-port") {
        m.insert("rdp".into(), Spec::Rdp { host: "127.0.0.1".into(), port: p.parse()?, user: "t".into(), password: "t".into(), w: w.parse()?, h: h.parse()? });
    }
    if let Some(p) = arg("--vnc-port") {
        m.insert("vnc".into(), Spec::Vnc { host: "127.0.0.1".into(), port: p.parse()?, password: String::new() });
    }
    if let Some(a) = arg("--rdp") {
        let v: Vec<&str> = a.splitn(3, ':').collect();
        anyhow::ensure!(v.len() == 3, "--rdp 주소:포트:사용자");
        let password = std::env::var("TOPOS_RDP_PASSWORD").unwrap_or_default();
        m.insert("rdp".into(), Spec::Rdp { host: v[0].into(), port: v[1].parse()?, user: v[2].into(), password, w: w.parse()?, h: h.parse()? });
    }
    if let Some((h, p)) = arg("--vnc").as_deref().and_then(|a| a.split_once(':')) {
        let password = std::env::var("TOPOS_VNC_PASSWORD").unwrap_or_default();
        m.insert("vnc".into(), Spec::Vnc { host: h.into(), port: p.parse()?, password });
    }
    Ok(m)
}

/// 대량 출력 시험용: n초 동안 표준 출력에 줄을 쏟아냅니다.
fn spew(secs: f64) {
    use std::io::Write as _;
    let mut out = std::io::BufWriter::with_capacity(1 << 16, std::io::stdout());
    let t = std::time::Instant::now();
    let mut n = 0u64;
    while t.elapsed().as_secs_f64() < secs {
        for _ in 0..200 {
            n += 1;
            let _ = writeln!(out, "\x1b[3{}m{n:>10}\x1b[0m 대량 출력 시험 The quick brown fox jumps over the lazy dog 0123456789", n % 7 + 1);
        }
    }
    let _ = writeln!(out, "SPEW-END {n}");
}

fn main() -> anyhow::Result<()> {
    if let Some(s) = arg("--spew") {
        spew(s.parse()?);
        return Ok(());
    }
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn,topos_proto_ui=info,topos_proto_core=info")).init();
    let specs = specs()?;
    let auto = arg("--auto");
    let manager = Arc::new(SessionManager::new()?);
    let skins = arg("--skins").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../skins"));
    let layout_file = arg("--layout").map(PathBuf::from).unwrap_or_else(|| std::env::temp_dir().join("topos-proto-layout.json"));
    if let Some(t) = arg("--tile") {
        topos_proto_core::screen::set_tile(t.parse()?);
    }
    gpui_platform::application().with_assets(gpui_kit_assets::Assets).run(move |cx| {
        gpui_component::init(cx);
        keyhook::install();
        cx.set_global(app::AppState { manager, specs, workspace: None, detached: Default::default(), skins, layout_file });
        app::register(cx);
        app::watch_themes(cx);
        if let Some(p) = arg("--key-log") {
            keylog::watch(p.into(), cx);
        }
        let bounds = Bounds::new(point(px(60.), px(60.)), size(px(1600.), px(900.)));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions { title: Some("ToposWeaver GPUI 시제품".into()), ..Default::default() }),
            // 자동 시험 중에는 사용자가 쓰던 창의 포커스를 빼앗지 않습니다.
            focus: auto.is_none() && !std::env::args().any(|a| a == "--no-focus"),
            // 기본값은 비활성 창을 약 30fps로 제한합니다. 옆에 띄워 둔 원격 화면이 끊기므로 끕니다.
            inactive_frame_interval: None,
            ..Default::default()
        };
        let bench = auto.as_deref() == Some("bench");
        let task = cx.open_window(options, move |window, cx| {
            let view: AnyView = if bench {
                app::session_panel("synthetic", window, cx).unwrap().into()
            } else {
                cx.new(|cx| app::Workspace::new(window, cx)).into()
            };
            if let Some(name) = auto {
                auto::start(name, window, cx);
            }
            cx.new(|cx| Root::new(view, window, cx))
        });
        cx.spawn(async move |_| {
            if let Err(e) = task.await {
                eprintln!("창을 열지 못했습니다: {e:#}");
                std::process::exit(1);
            }
        })
        .detach();
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
    });
    Ok(())
}
