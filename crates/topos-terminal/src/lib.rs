// SPDX-License-Identifier: MIT OR Apache-2.0

//! `alacritty_terminal`을 감싼 터미널 상태입니다. UI 라이브러리에 의존하지 않습니다.
//!
//! 화면 쪽은 받은 바이트를 [`Terminal::advance`]에 넣고 [`Terminal::cells`]로 그립니다.
//! 행과 열은 모두 지금 보이는 화면의 왼쪽 위를 0으로 셉니다.

mod color;
pub mod input;
mod link;
mod search;
mod transcript;

use std::sync::{Arc, Mutex};
use std::time::Instant;

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Direction, Line, Point};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, MIN_COLUMNS, MIN_SCREEN_LINES, Osc52, Term, TermMode};
use alacritty_terminal::vte::ansi::Processor;

pub use alacritty_terminal::vte::ansi::CursorShape;
pub use color::{Palette, Rgb};
pub use link::Link;
pub use search::Found;
pub use transcript::Transcript;
use input::{Key, Modifiers, MouseAction, MouseButton};

const HISTORY_LINES: usize = 10_000;
const WHEEL_LINES: i32 = 3;
/// 프로그램이 정한 제목의 글자 수와, 클립보드에 넣을 글의 크기 제한입니다.
const MAX_TITLE: usize = 200;
const MAX_COPY: usize = 1 << 20;

struct Size {
    rows: usize,
    cols: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

#[derive(Clone, Default)]
struct Events(Arc<Mutex<Vec<Event>>>);

impl EventListener for Events {
    fn send_event(&self, event: Event) {
        self.0.lock().unwrap().push(event);
    }
}

/// 화면에 그릴 셀입니다. 폭이 2인 글자는 앞 셀 하나만 나옵니다.
#[derive(Clone, Debug, PartialEq)]
pub struct Cell<'a> {
    pub row: usize,
    pub col: usize,
    pub c: char,
    /// 앞 글자에 겹쳐 그릴 결합 문자입니다.
    pub zerowidth: &'a [char],
    /// 차지하는 열 수입니다. 1 또는 2입니다.
    pub width: usize,
    pub fg: Rgb,
    pub bg: Rgb,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikeout: bool,
    pub selected: bool,
    /// 찾은 글입니다.
    pub found: bool,
}

/// 프로그램이 화면 밖의 일을 요청한 것입니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    Bell,
    /// 클립보드에 넣어 달라는 글입니다(OSC 52). 읽기 요청은 받지 않습니다.
    Copy(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub row: usize,
    pub col: usize,
    /// 프로그램이 커서를 숨기면 `Hidden`입니다. 조합 중인 글자의 위치에는 숨긴 커서도 사용합니다.
    pub shape: CursorShape,
}

pub struct Terminal {
    term: Term<Events>,
    parser: Processor,
    events: Events,
    palette: Palette,
    revision: u64,
    title: Option<String>,
    notices: Vec<Notice>,
    search: search::Search,
}

impl Terminal {
    pub fn new(rows: usize, cols: usize) -> Self {
        // 클립보드에 쓰는 요청은 앱이 허용할지 정합니다. 읽는 요청은 내용이 서버로 새므로 받지 않습니다.
        let config = Config { scrolling_history: HISTORY_LINES, osc52: Osc52::OnlyCopy, ..Config::default() };
        let events = Events::default();
        Self {
            term: Term::new(config, &Self::size(rows, cols), events.clone()),
            parser: Processor::new(),
            events,
            palette: Palette::default(),
            revision: 0,
            title: None,
            notices: Vec::new(),
            search: search::Search::default(),
        }
    }

    fn size(rows: usize, cols: usize) -> Size {
        Size { rows: rows.max(MIN_SCREEN_LINES), cols: cols.max(MIN_COLUMNS) }
    }

    pub fn rows(&self) -> usize {
        self.term.screen_lines()
    }

    pub fn cols(&self) -> usize {
        self.term.columns()
    }

    /// 화면 내용이 바뀔 때마다 달라지는 값입니다. 다시 그릴지 판단할 때 사용합니다.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// 받은 출력을 처리하고, 프로그램에 돌려보낼 응답을 반환합니다.
    #[must_use = "커서 위치 보고 같은 응답을 연결로 보내야 합니다"]
    pub fn advance(&mut self, bytes: &[u8]) -> Vec<u8> {
        let mut response = self.flush_expired_sync();
        self.parser.advance(&mut self.term, bytes);
        response.extend(self.after_output());
        response
    }

    /// 프로그램이 화면 갱신을 묶어 보내는 중이면, 끝 표시가 오지 않아도 화면에 반영할 시각입니다.
    /// 그 시각이 지나면 [`Self::flush_expired_sync`]를 호출합니다.
    pub fn sync_deadline(&self) -> Option<Instant> {
        self.parser.sync_timeout().sync_timeout()
    }

    #[must_use = "커서 위치 보고 같은 응답을 연결로 보내야 합니다"]
    pub fn flush_expired_sync(&mut self) -> Vec<u8> {
        if self.sync_deadline().is_none_or(|at| Instant::now() < at) {
            return Vec::new();
        }
        self.parser.stop_sync(&mut self.term);
        self.after_output()
    }

    fn after_output(&mut self) -> Vec<u8> {
        self.clear_split_wide_chars();
        self.revision += 1;
        let mut response = Vec::new();
        for event in std::mem::take(&mut *self.events.0.lock().unwrap()) {
            match event {
                Event::PtyWrite(text) => response.extend(text.into_bytes()),
                Event::ColorRequest(index, format) => {
                    let color = self.term.colors()[index].unwrap_or_else(|| self.palette.index(index));
                    response.extend(format(color).into_bytes());
                }
                Event::Title(title) => {
                    let title: String = title.chars().filter(|c| !c.is_control()).take(MAX_TITLE).collect();
                    self.title = Some(title.trim().to_owned()).filter(|t| !t.is_empty());
                }
                Event::ResetTitle => self.title = None,
                // 연달아 울려도 한 번만 알립니다.
                Event::Bell if !self.notices.contains(&Notice::Bell) => self.notices.push(Notice::Bell),
                Event::ClipboardStore(_, text) if text.len() <= MAX_COPY => self.notices.push(Notice::Copy(text)),
                _ => {}
            }
        }
        response
    }

    /// 프로그램이 정한 제목입니다.
    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    pub fn take_notices(&mut self) -> Vec<Notice> {
        std::mem::take(&mut self.notices)
    }

    /// core는 폭이 2인 글자의 한쪽 셀만 지우면 다른 쪽을 남깁니다. 남은 반쪽을 공백으로 바꿉니다.
    fn clear_split_wide_chars(&mut self) {
        let (rows, cols) = (self.rows(), self.cols());
        let grid = self.term.grid_mut();
        for row in 0..rows {
            let line = Line(row as i32);
            for col in 0..cols {
                let flags = grid[line][Column(col)].flags;
                if flags.contains(Flags::WIDE_CHAR) {
                    if col + 1 == cols || !grid[line][Column(col + 1)].flags.contains(Flags::WIDE_CHAR_SPACER) {
                        grid[line][Column(col)].clear_wide();
                    }
                } else if flags.contains(Flags::WIDE_CHAR_SPACER)
                    && (col == 0 || !grid[line][Column(col - 1)].flags.contains(Flags::WIDE_CHAR))
                {
                    grid[line][Column(col)].flags.remove(Flags::WIDE_CHAR_SPACER);
                }
            }
        }
    }

    /// 크기를 바꿉니다. 실제로 바뀌었으면 `true`입니다.
    pub fn resize(&mut self, rows: usize, cols: usize) -> bool {
        let size = Self::size(rows, cols);
        if (size.rows, size.cols) == (self.rows(), self.cols()) {
            return false;
        }
        self.term.resize(size);
        self.revision += 1;
        true
    }

    // ── 스크롤 ──────────────────────────────────────────────────────────

    /// 화면 위로 밀려난 줄 수입니다.
    pub fn history_len(&self) -> usize {
        self.term.history_size()
    }

    /// 맨 아래에서 위로 올라간 줄 수입니다.
    pub fn scroll_offset(&self) -> usize {
        self.term.grid().display_offset()
    }

    pub fn scroll_to(&mut self, offset: usize) {
        let delta = offset.min(self.history_len()) as i32 - self.scroll_offset() as i32;
        self.scroll_by(delta);
    }

    /// 양수이면 이전 내용 쪽으로 움직입니다.
    pub fn scroll_by(&mut self, lines: i32) {
        if lines != 0 {
            self.term.scroll_display(Scroll::Delta(lines));
            self.revision += 1;
        }
    }

    // ── 선택 ────────────────────────────────────────────────────────────

    fn point(&self, row: usize, col: usize) -> Point {
        let row = row.min(self.rows() - 1) as i32 - self.scroll_offset() as i32;
        Point::new(Line(row), Column(col.min(self.cols() - 1)))
    }

    /// `right_half`는 셀의 오른쪽 절반을 눌렀는지입니다.
    pub fn select_start(&mut self, row: usize, col: usize, right_half: bool) {
        self.term.selection = Some(Selection::new(SelectionType::Simple, self.point(row, col), side(right_half)));
        self.revision += 1;
    }

    pub fn select_update(&mut self, row: usize, col: usize, right_half: bool) {
        let point = self.point(row, col);
        if let Some(selection) = &mut self.term.selection {
            selection.update(point, side(right_half));
            self.revision += 1;
        }
    }

    pub fn clear_selection(&mut self) {
        if self.term.selection.take().is_some() {
            self.revision += 1;
        }
    }

    /// 선택한 글입니다. 자동 줄바꿈된 줄은 이어 붙입니다.
    pub fn selected_text(&self) -> Option<String> {
        self.term.selection_to_string().filter(|text| !text.is_empty())
    }

    // ── 그리기 ──────────────────────────────────────────────────────────

    pub fn palette(&self) -> &Palette {
        &self.palette
    }

    pub fn set_palette(&mut self, palette: Palette) {
        self.palette = palette;
        self.revision += 1;
    }

    /// 지금 보이는 화면의 셀입니다.
    pub fn cells(&self) -> impl Iterator<Item = Cell<'_>> {
        let content = self.term.renderable_content();
        let (colors, selection) = (content.colors, content.selection);
        let offset = content.display_offset as i32;
        // 칸과 찾은 결과가 모두 위에서부터 나오므로 나란히 따라갑니다.
        let mut matches = self.visible_matches().iter().peekable();
        content.display_iter.filter(|cell| !cell.flags.contains(Flags::WIDE_CHAR_SPACER)).map(move |indexed| {
            let (point, cell) = (indexed.point, indexed.cell);
            let mut fg = self.palette.resolve(cell.fg, colors);
            let mut bg = self.palette.resolve(cell.bg, colors);
            if cell.flags.contains(Flags::DIM) {
                fg = Rgb { r: fg.r / 3 * 2, g: fg.g / 3 * 2, b: fg.b / 3 * 2 };
            }
            if cell.flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg);
            }
            if cell.flags.contains(Flags::HIDDEN) {
                fg = bg;
            }
            let width = if cell.flags.contains(Flags::WIDE_CHAR) { 2 } else { 1 };
            let last = Point::new(point.line, point.column + (width - 1));
            while matches.next_if(|m| *m.end() < point).is_some() {}
            Cell {
                row: (point.line.0 + offset) as usize,
                col: point.column.0,
                // 탭은 이동한 자리에 제어 문자로 저장됩니다.
                c: if cell.c.is_control() { ' ' } else { cell.c },
                zerowidth: cell.zerowidth().unwrap_or_default(),
                width,
                fg,
                bg,
                bold: cell.flags.contains(Flags::BOLD),
                italic: cell.flags.contains(Flags::ITALIC),
                underline: cell.flags.intersects(Flags::ALL_UNDERLINES),
                strikeout: cell.flags.contains(Flags::STRIKEOUT),
                selected: selection.is_some_and(|s| s.contains(point) || s.contains(last)),
                found: matches.peek().is_some_and(|m| *m.start() <= last),
            }
        })
    }

    /// 커서 위치입니다. 스크롤해서 화면 밖에 있으면 `None`입니다.
    pub fn cursor(&self) -> Option<Cursor> {
        let content = self.term.renderable_content();
        let row = content.cursor.point.line.0 + content.display_offset as i32;
        let row = usize::try_from(row).ok().filter(|row| *row < self.rows())?;
        Some(Cursor { row, col: content.cursor.point.column.0, shape: content.cursor.shape })
    }

    /// 지금 보이는 화면의 글입니다. 줄 끝의 공백은 뺍니다.
    pub fn screen_text(&self) -> String {
        let mut lines = vec![String::new(); self.rows()];
        for cell in self.cells() {
            lines[cell.row].push(cell.c);
            lines[cell.row].extend(cell.zerowidth);
        }
        lines.iter().map(|line| line.trim_end()).collect::<Vec<_>>().join("\n")
    }

    // ── 입력 ────────────────────────────────────────────────────────────

    /// 키를 연결로 보낼 바이트로 바꿉니다. 보낼 것이 없으면 비어 있습니다.
    pub fn encode_key(&self, key: &Key, mods: Modifiers) -> Vec<u8> {
        input::key(key, mods, *self.term.mode())
    }

    /// 붙여넣은 줄을 바로 실행하지 않는 프로그램인지입니다(bracketed paste).
    pub fn holds_paste(&self) -> bool {
        self.term.mode().contains(TermMode::BRACKETED_PASTE)
    }

    pub fn encode_paste(&self, text: &str) -> Vec<u8> {
        input::paste(text, *self.term.mode())
    }

    /// 프로그램이 창 포커스를 알려 달라고 요청했을 때만 값이 있습니다.
    pub fn encode_focus(&self, focused: bool) -> Option<Vec<u8>> {
        let bytes = if focused { b"\x1b[I" } else { b"\x1b[O" };
        self.term.mode().contains(TermMode::FOCUS_IN_OUT).then(|| bytes.to_vec())
    }

    /// 프로그램이 마우스를 직접 처리하는지입니다. 이때는 선택 대신 마우스 입력을 보냅니다.
    pub fn wants_mouse(&self) -> bool {
        self.term.mode().intersects(TermMode::MOUSE_MODE)
    }

    pub fn encode_mouse(&self, action: MouseAction, row: usize, col: usize, mods: Modifiers) -> Option<Vec<u8>> {
        input::mouse(action, row, col, mods, *self.term.mode())
    }

    /// 휠을 처리합니다. 프로그램이 마우스를 쓰거나 전체 화면이면 보낼 바이트를 반환하고,
    /// 아니면 이전 출력으로 스크롤합니다.
    pub fn wheel(&mut self, up: bool, row: usize, col: usize, mods: Modifiers) -> Option<Vec<u8>> {
        let mode = *self.term.mode();
        let button = if up { MouseButton::WheelUp } else { MouseButton::WheelDown };
        if !mods.shift && self.wants_mouse() {
            return self.encode_mouse(MouseAction::Press(button), row, col, mods);
        }
        if !mods.shift && mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
            let key = if up { Key::Up } else { Key::Down };
            return Some(self.encode_key(&key, Modifiers::default()).repeat(WHEEL_LINES as usize));
        }
        self.scroll_by(if up { WHEEL_LINES } else { -WHEEL_LINES });
        None
    }
}

fn side(right_half: bool) -> Direction {
    if right_half { Direction::Right } else { Direction::Left }
}

#[cfg(test)]
mod tests;
