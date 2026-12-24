// SPDX-License-Identifier: MIT OR Apache-2.0

//! 터미널과 원격 화면을 그립니다. 탭과 미리보기가 함께 씁니다.

use gpui::{prelude::*, *};
use gpui_component::{ActiveTheme as _, StyledExt as _};
use topos_core::session::Screen;
use topos_terminal::{Cell, CursorShape, Rgb, Terminal};

use crate::live::Live;
use crate::remote::Fit;
use crate::store::store;
use crate::theme::color;

pub const FONT: &str = "D2Coding";

#[derive(Clone)]
pub struct Metrics {
    pub font: Font,
    pub size: Pixels,
    pub cell: Size<Pixels>,
}

impl Metrics {
    /// 설정한 터미널 글꼴로 그립니다. 고른 글꼴에 없는 글자는 앱에 들어 있는 글꼴로 그립니다.
    pub fn new(size: Pixels, window: &Window, cx: &App) -> Self {
        let name = store(cx).prefs.terminal_font.clone().map_or(FONT.into(), SharedString::from);
        let fallbacks = FontFallbacks::from_fonts(vec![FONT.into(), "Consolas".into(), "Malgun Gothic".into()]);
        let font = Font { fallbacks: Some(fallbacks), ..font(name) };
        let text = window.text_system();
        let advance = text.ch_advance(text.resolve_font(&font), size).unwrap_or(size / 2.);
        Self { font, size, cell: gpui::size(advance, (size * 1.3).round()) }
    }

    pub fn grid(&self, area: Size<Pixels>) -> (usize, usize) {
        let count = |total: Pixels, one: Pixels, min: usize| ((total / one) as usize).max(min);
        (count(area.height, self.cell.height, 1), count(area.width, self.cell.width, 2))
    }

    pub fn at(&self, origin: Point<Pixels>, row: usize, col: usize) -> Point<Pixels> {
        origin + point(self.cell.width * col as f32, self.cell.height * row as f32)
    }
}

#[derive(PartialEq)]
struct Style {
    fg: Rgb,
    bg: Rgb,
    width: usize,
    bold: bool,
    italic: bool,
    underline: bool,
    strikeout: bool,
    selected: bool,
    found: bool,
}

fn style(c: &Cell) -> Style {
    let Cell { fg, bg, width, bold, italic, underline, strikeout, selected, found, .. } = *c;
    Style { fg, bg, width, bold, italic, underline, strikeout, selected, found }
}

/// 배경색이 기본값인 칸은 칠하지 않습니다. 뒤의 배경 이미지가 보이게 하기 위해서입니다.
pub fn terminal(t: &Terminal, origin: Point<Pixels>, m: &Metrics, window: &mut Window, cx: &mut App) {
    let background = t.palette().background;
    let (selection, mark) = (cx.theme().selection, cx.theme().warning);
    let mut cells = t.cells().peekable();
    while let Some(first) = cells.next() {
        let look = style(&first);
        let (row, start) = (first.row, first.col);
        let mut end = start + first.width;
        let mut text = String::from(first.c);
        text.extend(first.zerowidth);
        // 모양이 같은 칸을 묶어 한 번에 그립니다. 결합 문자가 있는 칸은 폭 계산이 달라 따로 그립니다.
        if first.zerowidth.is_empty() {
            while let Some(next) = cells.next_if(|c| {
                c.row == row && c.col == end && c.zerowidth.is_empty() && style(c) == look
            }) {
                text.push(next.c);
                end += next.width;
            }
        }
        let at = m.at(origin, row, start);
        let area = Bounds::new(at, size(m.cell.width * (end - start) as f32, m.cell.height));
        if look.bg != background {
            window.paint_quad(fill(area, color(look.bg)));
        }
        if look.found {
            // 여러 결과 가운데 지금 가리키는 것을 진하게 칠합니다.
            window.paint_quad(fill(area, mark.opacity(if look.selected { 0.65 } else { 0.3 })));
        } else if look.selected {
            window.paint_quad(fill(area, selection));
        }
        if text.trim().is_empty() && !look.underline && !look.strikeout {
            continue;
        }
        let line = |on: bool| on.then_some(px(1.));
        let run = TextRun {
            len: text.len(),
            font: Font {
                weight: if look.bold { FontWeight::BOLD } else { FontWeight::NORMAL },
                style: if look.italic { FontStyle::Italic } else { FontStyle::Normal },
                ..m.font.clone()
            },
            color: color(look.fg),
            background_color: None,
            underline: line(look.underline).map(|thickness| UnderlineStyle { thickness, color: None, wavy: false }),
            strikethrough: line(look.strikeout).map(|thickness| StrikethroughStyle { thickness, color: None }),
        };
        let step = first.zerowidth.is_empty().then_some(m.cell.width * look.width as f32);
        let shaped = window.text_system().shape_line(text.into(), m.size, &[run], step);
        let _ = shaped.paint(at, m.cell.height, TextAlign::Left, None, window, cx);
    }
}

pub fn cursor(t: &Terminal, origin: Point<Pixels>, m: &Metrics, focused: bool, window: &mut Window) {
    let Some(cursor) = t.cursor() else { return };
    let tint = color(t.palette().cursor);
    let area = Bounds::new(m.at(origin, cursor.row, cursor.col), m.cell);
    let quad = match cursor.shape {
        CursorShape::Hidden => return,
        _ if !focused => outline(area, tint.opacity(0.7), BorderStyle::Solid),
        CursorShape::HollowBlock => outline(area, tint, BorderStyle::Solid),
        CursorShape::Block => fill(area, tint.opacity(0.55)),
        CursorShape::Beam => fill(Bounds::new(area.origin, size(px(2.), area.size.height)), tint),
        CursorShape::Underline => {
            fill(Bounds::new(area.origin + point(px(0.), area.size.height - px(2.)), size(area.size.width, px(2.))), tint)
        }
    };
    window.paint_quad(quad);
}

/// 열 수 있는 주소에 밑줄을 긋습니다.
pub fn link(cells: &[(usize, usize, usize)], origin: Point<Pixels>, m: &Metrics, window: &mut Window, cx: &App) {
    for (row, col, width) in cells {
        let at = m.at(origin, *row, *col) + point(px(0.), m.cell.height - px(2.));
        window.paint_quad(fill(Bounds::new(at, size(m.cell.width * *width as f32, px(1.))), cx.theme().link));
    }
}

/// 열린 세션의 지금 화면을 줄여서 보여 줍니다.
pub fn preview(live: Entity<Live>) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, cx| {
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                live.update(cx, |live, cx| match live.session.screen() {
                    Screen::Terminal(t) => {
                        let base = Metrics::new(px(100.), window, cx);
                        let scale = |total: Pixels, count: usize, one: Pixels| total / (one * count as f32);
                        let fit = scale(bounds.size.width, t.cols(), base.cell.width)
                            .min(scale(bounds.size.height, t.rows(), base.cell.height));
                        let mut m = Metrics::new(px(100. * fit), window, cx);
                        m.cell.height = base.cell.height * fit;
                        terminal(t, bounds.origin, &m, window, cx);
                        cursor(t, bounds.origin, &m, true, window);
                    }
                    Screen::Remote { display, .. } => {
                        let fit = Fit::new(bounds, display.width as usize, display.height as usize);
                        live.tiles.paint(display, fit, window, cx);
                    }
                });
            });
        },
    )
    .size_full()
}

/// 터미널 뒤에 까는 배경 이미지입니다.
pub fn backdrop(cx: &App) -> Option<impl IntoElement + use<>> {
    let prefs = &store(cx).prefs;
    let path = prefs.background_image.clone()?;
    let strength = f32::from(prefs.background_strength.min(100)) / 100.;
    Some(img(path).absolute().inset_0().size_full().object_fit(ObjectFit::Cover).opacity(strength))
}

/// 상태 점입니다.
pub fn status_dot(live: &Live, cx: &App) -> Div {
    use crate::live::Link;
    let tint = match live.link {
        Link::Connecting | Link::Reconnecting(_) => cx.theme().warning,
        Link::Connected => cx.theme().success,
        Link::Ended(Some(_)) => cx.theme().danger,
        Link::Ended(None) => cx.theme().muted_foreground,
    };
    div().flex_none().size_2().rounded_full().bg(tint)
}

pub fn status_text(live: &Live) -> String {
    use crate::live::Link;
    let elapsed = live.since.elapsed().as_secs();
    match &live.link {
        Link::Connecting => "연결 중".into(),
        Link::Reconnecting(_) => "다시 연결 중".into(),
        Link::Connected => format!("{:02}:{:02}:{:02}", elapsed / 3600, elapsed / 60 % 60, elapsed % 60),
        Link::Ended(None) => "연결 끊김".into(),
        Link::Ended(Some(_)) => "오류로 끊김".into(),
    }
}

/// 이름과 주소를 두 줄로 보여 주는 제목입니다.
pub fn two_lines(name: impl IntoElement, detail: impl IntoElement, cx: &App) -> Div {
    div()
        .v_flex()
        .flex_1()
        .min_w_0()
        .child(div().text_sm().truncate().child(name))
        .child(div().text_xs().truncate().text_color(cx.theme().muted_foreground).child(detail))
}
