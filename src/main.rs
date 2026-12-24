// SPDX-License-Identifier: MIT OR Apache-2.0
#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use iced::{window, Task};

mod app;
mod remote_display;
mod terminal;
mod ui;

use app::{Message, State};

pub(crate) const RDP_RESOLUTION_PRESETS: &[(u16, u16)] = &[
    (1024, 768),
    (1280, 720),
    (1280, 1024),
    (1366, 768),
    (1600, 900),
    (1920, 1080),
    (2560, 1440),
];

pub fn main() -> iced::Result {
    let _ = topos_core::logging::init();

    iced::application(
        || {
            let font_task =
                iced::font::load(include_bytes!("../assets/fonts/D2Coding.ttf")).map(Message::FontLoaded);
            let win_id_task = window::oldest()
                .map(|opt_id| Message::WindowIdCaptured(opt_id.expect("No window found")));
            let state = State {
                settings: topos_core::settings::load_settings().0,
                ..State::default()
            };
            (state, Task::batch(vec![font_task, win_id_task]))
        },
        app::update::update,
        ui::view::view,
    )
    .window(window::Settings {
        decorations: false,
        ..Default::default()
    })
    .subscription(app::subscription::subscription)
    .title("ToposWeaver")
    .run()
}
