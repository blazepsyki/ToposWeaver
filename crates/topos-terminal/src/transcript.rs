// SPDX-License-Identifier: MIT OR Apache-2.0

//! 출력을 글로 기록합니다. 색과 커서 이동은 처리한 결과만 남기고, 전체 화면 프로그램의 화면은 뺍니다.

use alacritty_terminal::grid::{Dimensions, Grid};
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{Config, Osc52, Term, TermMode};
use alacritty_terminal::vte::ansi::Processor;
use std::time::Instant;

use crate::{Events, HISTORY_LINES, Terminal};

/// 한 번에 이만큼씩 처리해, 밀려난 줄을 history가 넘치기 전에 꺼냅니다.
const PIECE: usize = 1024;

/// 같은 출력을 따로 처리하면서 화면 위로 밀려난 줄을 꺼냅니다.
pub struct Transcript {
    term: Term<Events>,
    parser: Processor,
    events: Events,
}

impl Transcript {
    /// 터미널에 이미 있는 글부터 기록합니다. 전체 화면 프로그램이 실행 중이면 그것이 끝난 뒤부터입니다.
    pub fn new(terminal: &Terminal) -> Self {
        let config = Config { scrolling_history: HISTORY_LINES, osc52: Osc52::Disabled, ..Config::default() };
        let events = Events::default();
        let mut term = Term::new(config, &Terminal::size(terminal.rows(), terminal.cols()), events.clone());
        let mut parser = Processor::new();
        if terminal.term.mode().contains(TermMode::ALT_SCREEN) {
            parser.advance(&mut term, b"\x1b[?1049h");
        } else {
            *term.grid_mut() = terminal.term.grid().clone();
        }
        Self { term, parser, events }
    }

    pub fn resize(&mut self, rows: usize, cols: usize) {
        self.term.resize(Terminal::size(rows, cols));
    }

    /// 출력을 처리하고 화면 위로 밀려나 더 바뀌지 않는 글을 반환합니다.
    #[must_use = "반환한 글은 다시 꺼낼 수 없습니다"]
    pub fn advance(&mut self, bytes: &[u8]) -> String {
        let mut out = String::new();
        self.take_history(&mut out);
        if self.parser.sync_timeout().sync_timeout().is_some_and(|at| Instant::now() >= at) {
            self.parser.stop_sync(&mut self.term);
        }
        for piece in bytes.chunks(PIECE) {
            self.parser.advance(&mut self.term, piece);
            self.take_history(&mut out);
        }
        self.events.0.lock().unwrap().clear();
        out
    }

    fn take_history(&mut self, out: &mut String) {
        let history = self.term.history_size() as i32;
        if history > 0 && !self.term.mode().contains(TermMode::ALT_SCREEN) {
            text(self.term.grid(), -history..0, out);
            self.term.grid_mut().clear_history();
        }
    }

    /// 아직 화면에 있어 바뀔 수 있는 글입니다. 전체 화면 프로그램이 실행 중이면 `None`입니다.
    pub fn tail(&self) -> Option<String> {
        (!self.term.mode().contains(TermMode::ALT_SCREEN)).then(|| screen(self.term.grid()))
    }

    /// 남은 글입니다. 전체 화면 프로그램이 실행 중이면 그 전 화면의 글입니다.
    pub fn finish(mut self) -> String {
        self.parser.stop_sync(&mut self.term);
        let mut out = self.advance(b"\x1b[?1049l");
        out.push_str(&screen(self.term.grid()));
        out
    }
}

/// 화면에서 마지막 글이 있는 줄까지의 글입니다.
fn screen(grid: &Grid<Cell>) -> String {
    let mut out = String::new();
    text(grid, 0..grid.screen_lines() as i32, &mut out);
    out.truncate(out.trim_end().len());
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

/// 줄 끝의 공백은 빼고, 자동 줄바꿈된 줄은 이어 붙입니다.
fn text(grid: &Grid<Cell>, lines: std::ops::Range<i32>, out: &mut String) {
    let last = grid.last_column();
    for line in lines.map(Line) {
        let start = out.len();
        for cell in (0..=last.0).map(|c| &grid[line][Column(c)]) {
            if !cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                out.push(if cell.c.is_control() { ' ' } else { cell.c });
                out.extend(cell.zerowidth().unwrap_or_default());
            }
        }
        if !grid[line][last].flags.contains(Flags::WRAPLINE) {
            out.truncate(start + out[start..].trim_end().len());
            out.push('\n');
        }
    }
}
