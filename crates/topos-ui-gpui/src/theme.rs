// SPDX-License-Identifier: MIT OR Apache-2.0

//! 테마와 터미널 색입니다. 기본 테마의 색은 MyXterm(Apache-2.0)의 색 구성을 참고했습니다.

use gpui::{App, Hsla, Rgba, SharedString, rgb};
use gpui_component::{ActiveTheme as _, Theme, ThemeRegistry};
use gpui_kit_assets::IconName;
use topos_core::profile::Protocol;
use topos_terminal::{Palette, Rgb};

pub const DARK: &str = "검정과 파랑";
pub const LIGHT: &str = "밝은 회색과 파랑";

pub fn init(cx: &mut App) {
    if let Err(e) = ThemeRegistry::global_mut(cx).load_themes_from_str(include_str!("../themes/topos.json")) {
        log::error!("기본 테마를 읽지 못했습니다: {e:#}");
    }
    // 사용자가 추가한 테마입니다. 같은 형식의 JSON 파일을 themes 폴더에 넣으면 설정에 나타납니다.
    let Ok(dir) = std::fs::read_dir(topos_core::files::data_dir().join("themes")) else { return };
    for path in dir.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "json")) {
        let loaded = std::fs::read_to_string(&path)
            .map_err(anyhow::Error::from)
            .and_then(|text| ThemeRegistry::global_mut(cx).load_themes_from_str(&text));
        if let Err(e) = loaded {
            log::error!("테마를 읽지 못했습니다: {}: {e:#}", path.display());
        }
    }
}

/// 설정에서 고를 수 있는 테마 이름입니다. GPUI Kit에 들어 있는 기본 테마는 뺍니다.
pub fn names(cx: &App) -> Vec<SharedString> {
    let registry = ThemeRegistry::global(cx);
    let builtin = [&registry.default_dark_theme().name, &registry.default_light_theme().name];
    let mut names = vec![DARK.into(), LIGHT.into()];
    let others = registry.sorted_themes().into_iter().map(|t| t.name.clone());
    names.extend(others.filter(|n| !builtin.contains(&n) && *n != DARK && *n != LIGHT));
    names
}

pub fn apply(name: &str, cx: &mut App) {
    let themes = ThemeRegistry::global(cx).themes();
    let Some(config) = themes.get(name).or_else(|| themes.get(DARK)).cloned() else { return };
    Theme::update(cx, |theme| theme.apply_config(&config));
    cx.refresh_windows();
}

pub fn protocol_icon(protocol: Protocol) -> IconName {
    match protocol {
        Protocol::Ssh => IconName::Server,
        Protocol::Rdp => IconName::Monitor,
        Protocol::Vnc => IconName::ScreenShare,
        Protocol::Telnet => IconName::Network,
        Protocol::Serial => IconName::Cable,
        Protocol::Local => IconName::SquareTerminal,
    }
}

pub fn protocol_color(protocol: Protocol, cx: &App) -> Hsla {
    let (dark, light) = match protocol {
        Protocol::Ssh => (0x8ccb6e, 0x285c19),
        Protocol::Rdp => (0x7db8fa, 0x184f8f),
        Protocol::Vnc => (0xbfa6ff, 0x5a3dae),
        Protocol::Telnet => (0xf5a06a, 0x82400d),
        Protocol::Serial => (0x35bfaa, 0x096055),
        Protocol::Local => (0xaeb8cb, 0x4a5468),
    };
    rgb(if cx.theme().is_dark() { dark } else { light }).into()
}

pub fn terminal_palette(cx: &App) -> Palette {
    let theme = cx.theme();
    let ansi = if theme.is_dark() {
        [
            0x1b1d23, 0xf2777a, 0x4cc38a, 0xf0b658, 0x7f9cff, 0xd08bf0, 0x4fc4d8, 0xc9ccd4, 0x6e727c, 0xff9a9c, 0x7ce0b0,
            0xffd080, 0xa9bcff, 0xe3b1fb, 0x8be0ee, 0xffffff,
        ]
    } else {
        // 밝은 배경에서도 흰색 글자가 보이도록 어둡게 둡니다.
        [
            0x26251f, 0xa8231b, 0x11612f, 0x744b00, 0x2f49b8, 0x7a2f98, 0x0b6070, 0x6b6862, 0x5c5953, 0xc62f35, 0x1d7a40,
            0x8f5e00, 0x3b5bdb, 0x9640b8, 0x0f7486, 0x3a3832,
        ]
    };
    let opaque = |color: Hsla| {
        let c = Rgba::from(color);
        let byte = |v: f32| (v * 255.).round() as u8;
        Rgb { r: byte(c.r), g: byte(c.g), b: byte(c.b) }
    };
    Palette {
        foreground: opaque(theme.foreground),
        background: opaque(theme.background),
        cursor: opaque(theme.caret),
        ansi: ansi.map(|c: u32| Rgb { r: (c >> 16) as u8, g: (c >> 8) as u8, b: c as u8 }),
    }
}

pub fn color(c: Rgb) -> Hsla {
    rgb((c.r as u32) << 16 | (c.g as u32) << 8 | c.b as u32).into()
}
