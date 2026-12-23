// SPDX-License-Identifier: MIT OR Apache-2.0

use alacritty_terminal::term::color::Colors;
use alacritty_terminal::vte::ansi::{Color, NamedColor};

pub use alacritty_terminal::vte::ansi::Rgb;

/// 터미널 색상표입니다. 프로그램이 OSC로 바꾼 색은 이 값보다 우선합니다.
#[derive(Clone, Debug, PartialEq)]
pub struct Palette {
    pub foreground: Rgb,
    pub background: Rgb,
    pub cursor: Rgb,
    /// 기본 8색과 밝은 8색입니다.
    pub ansi: [Rgb; 16],
}

const fn rgb(r: u8, g: u8, b: u8) -> Rgb {
    Rgb { r, g, b }
}

impl Default for Palette {
    fn default() -> Self {
        Self {
            foreground: rgb(255, 255, 255),
            background: rgb(0, 0, 0),
            cursor: rgb(128, 255, 128),
            ansi: [
                rgb(0, 0, 0),
                rgb(205, 0, 0),
                rgb(0, 205, 0),
                rgb(205, 205, 0),
                rgb(50, 50, 255),
                rgb(205, 0, 205),
                rgb(0, 205, 205),
                rgb(255, 255, 255),
                rgb(127, 127, 127),
                rgb(255, 0, 0),
                rgb(0, 255, 0),
                rgb(255, 255, 0),
                rgb(92, 92, 255),
                rgb(255, 0, 255),
                rgb(0, 255, 255),
                rgb(255, 255, 255),
            ],
        }
    }
}

impl Palette {
    /// 색 번호의 기본값입니다. 0~255는 xterm 256색, 그 뒤는 전경·배경·커서입니다.
    pub(crate) fn index(&self, index: usize) -> Rgb {
        match index {
            0..=15 => self.ansi[index],
            16..=231 => {
                let i = index - 16;
                let level = |v: usize| if v == 0 { 0 } else { (v * 40 + 55) as u8 };
                rgb(level(i / 36), level(i / 6 % 6), level(i % 6))
            }
            232..=255 => {
                let gray = ((index - 232) * 10 + 8) as u8;
                rgb(gray, gray, gray)
            }
            _ if index == NamedColor::Background as usize => self.background,
            _ if index == NamedColor::Cursor as usize => self.cursor,
            _ => self.foreground,
        }
    }

    pub(crate) fn resolve(&self, color: Color, overrides: &Colors) -> Rgb {
        let index = match color {
            Color::Spec(rgb) => return rgb,
            Color::Indexed(i) => i.into(),
            Color::Named(name) => name as usize,
        };
        overrides[index].unwrap_or_else(|| self.index(index))
    }
}
