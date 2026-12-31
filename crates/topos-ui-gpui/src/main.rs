// SPDX-License-Identifier: MIT OR Apache-2.0
#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

//! GPUI로 만든 ToposWeaver 화면입니다.
//!
//! - `--data-dir 폴더`: 설정과 세션 목록을 둘 폴더를 정합니다. 기본값은 `topos_core::files::data_dir`에
//!   있습니다.
//! - `--background`: 창을 띄울 때 다른 프로그램의 포커스를 가져오지 않습니다.
//! - 그 밖의 인자는 열 원격 데스크톱 연결 파일(`.rdp`)입니다. 앱이 이미 실행 중이면 그 앱에 넘기고 끝냅니다.

mod commands;
mod dialogs;
mod editor;
mod edits;
mod files;
mod files_tab;
mod find;
mod handoff;
mod home;
mod info;
mod keyhook;
mod layouts;
mod live;
mod local_files;
mod menu_bar;
mod options;
mod paint;
mod pane;
mod quick_open;
mod remote;
mod session_panel;
mod settings_view;
mod sidebar;
mod status;
mod store;
mod theme;
mod transfer;
mod tunnels;
mod web_login;
mod workspace;

use futures::StreamExt as _;
use gpui::{App, AppContext as _, Bounds, WindowBounds, WindowOptions, px, size};
use gpui_component::{Root, TitleBar};

use crate::store::{Store, store};
use crate::workspace::Workspace;

/// 테마와 글자 설정을 화면과 열린 터미널에 적용합니다.
fn apply_look(cx: &mut App) {
    let name = store(cx).prefs.theme.clone();
    theme::apply(&name, cx);
    let lives: Vec<_> = store(cx).lives.iter().map(|(_, live)| live.clone()).collect();
    for live in lives {
        live.update(cx, |live, cx| {
            live.set_palette(cx);
            cx.notify();
        });
    }
}

fn main() -> anyhow::Result<()> {
    let (mut background, mut file) = (false, None);
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--data-dir") => {
                if let Some(dir) = args.next() {
                    topos_core::files::set_data_dir(dir.into());
                }
            }
            Some("--background") => background = true,
            _ => file = std::path::absolute(arg).ok(),
        }
    }
    if file.as_ref().is_some_and(|file| handoff::send(file)) {
        return Ok(());
    }
    let writable = topos_core::logging::init();
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;

    gpui_platform::application().with_assets(gpui_kit_assets::AllAssets).run(move |cx| {
        gpui_component::init(cx);
        gpui_component::set_locale("ko");
        let font = include_bytes!("../../../assets/fonts/D2Coding.ttf").as_slice();
        if let Err(e) = cx.text_system().add_fonts(vec![font.into()]) {
            log::error!("터미널 글꼴을 불러오지 못했습니다: {e:#}");
        }
        theme::init(cx);
        let mut full_screen = keyhook::install();
        cx.spawn(async move |cx| {
            while let Some(hwnd) = full_screen.next().await {
                cx.update(|cx| workspace::toggle_full_in(hwnd, cx));
            }
        })
        .detach();
        workspace::bind_keys(cx);
        menu_bar::bind_keys(cx);
        quick_open::bind_keys(cx);
        let store = Store::load(rt, background, writable, cx);
        cx.set_global(store);
        apply_look(cx);
        // 기록하던 출력을 끝까지 쓰고, 편집하려고 받은 파일을 지웁니다.
        cx.on_app_quit(|cx| {
            crate::store::store(cx).edits.clone().update(cx, |edits, _| edits.close());
            for (_, live) in crate::store::store(cx).lives.clone() {
                live.update(cx, |live, _| live.session.stop_recording());
            }
            async {}
        })
        .detach();

        let area = crate::store::store(cx).layouts.data().window;
        let bounds = area.and_then(|area| layouts::bounds(area, cx));
        let bounds = bounds
            .unwrap_or_else(|| WindowBounds::Windowed(Bounds::centered(None, size(px(1320.), px(840.)), cx)));
        let options = WindowOptions {
            window_bounds: Some(bounds),
            window_min_size: Some(size(px(400.), px(480.))),
            focus: !background,
            // 기본값은 비활성 창을 약 30fps로 제한해 옆에 띄워 둔 원격 화면이 끊깁니다.
            inactive_frame_interval: None,
            ..TitleBar::window_options()
        };
        let window = cx.open_window(options, |window, cx| {
            window.set_window_title("ToposWeaver");
            let view = cx.new(|cx| Workspace::new(window, cx));
            cx.defer(tunnels::start_saved);
            cx.defer(layouts::restore);
            cx.defer(handoff::listen);
            if let Some(file) = file {
                cx.defer(move |cx| web_login::open_file(&file, cx));
            }
            cx.new(|cx| Root::new(view, window, cx))
        });
        cx.spawn(async move |_| {
            if let Err(e) = window.await {
                log::error!("창을 열지 못했습니다: {e:#}");
                std::process::exit(1);
            }
        })
        .detach();
    });
    Ok(())
}
