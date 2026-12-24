// SPDX-License-Identifier: MIT OR Apache-2.0

//! 이전 출력에서 글을 찾습니다. 지금 가리키는 곳은 선택 영역으로 나타내므로 출력이 밀려나도 따라갑니다.

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Boundary, Column, Direction, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::search::{Match, RegexIter, RegexSearch};

use crate::Terminal;

#[derive(Default)]
pub(crate) struct Search {
    regex: Option<RegexSearch>,
    /// 화면에 보이는 결과와, 그것을 찾았을 때의 화면입니다.
    visible: Vec<Match>,
    seen: Option<u64>,
}

/// 찾은 결과입니다.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Found {
    /// 위에서부터 센 지금 위치이며 1부터 시작합니다.
    pub index: usize,
    pub total: usize,
}

fn literal(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if c.is_ascii_punctuation() {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

impl Terminal {
    /// 찾을 글을 정하고 보이는 화면에서 가장 아래의 결과로 갑니다. 대문자가 없으면 대소문자를 구분하지
    /// 않습니다. 비어 있으면 찾기를 끝냅니다.
    pub fn search(&mut self, text: &str) -> Found {
        self.search = Search { regex: (!text.is_empty()).then(|| RegexSearch::new(&literal(text)).ok()).flatten(), ..Search::default() };
        self.clear_selection();
        self.revision += 1;
        self.find(true)
    }

    /// 찾기를 끝냅니다. 마지막으로 찾은 곳은 선택한 채로 둡니다.
    pub fn end_search(&mut self) {
        self.search = Search::default();
        self.revision += 1;
    }

    /// 다음 결과로 갑니다. `older`이면 위쪽으로 찾습니다. 끝에 닿으면 반대쪽 끝에서 이어집니다.
    pub fn find(&mut self, older: bool) -> Found {
        let Some(regex) = &mut self.search.regex else { return Found::default() };
        let range = self.term.selection.as_ref().and_then(|s| s.to_range(&self.term));
        let offset = self.term.grid().display_offset() as i32;
        let (first, last) = (self.term.topmost_line(), self.term.bottommost_line());
        let right = self.term.last_column();
        let (origin, direction) = if older {
            let bottom = Point::new(Line(self.term.screen_lines() as i32 - 1 - offset), right);
            let before = |p: Point| {
                if p == Point::new(first, Column(0)) { Point::new(last, right) } else { p.sub(&self.term, Boundary::Grid, 1) }
            };
            (range.map_or(bottom, |r| before(r.start)), Direction::Left)
        } else {
            let after = |p: Point| {
                if p == Point::new(last, right) { Point::new(first, Column(0)) } else { p.add(&self.term, Boundary::Grid, 1) }
            };
            (range.map_or(Point::new(Line(-offset), Column(0)), |r| after(r.end)), Direction::Right)
        };
        let Some(found) = self.term.search_next(regex, origin, direction, Side::Left, None) else { return Found::default() };
        let (start, end) = (*found.start(), *found.end());
        let all = RegexIter::new(Point::new(first, Column(0)), Point::new(last, right), Direction::Right, &self.term, regex);
        let (mut index, mut total) = (0, 0);
        for one in all {
            total += 1;
            index += usize::from(*one.start() <= start);
        }
        let mut selection = Selection::new(SelectionType::Simple, start, Side::Left);
        selection.update(end, Side::Right);
        self.term.selection = Some(selection);
        self.reveal(start.line);
        self.revision += 1;
        Found { index, total }
    }

    /// 줄이 보이지 않으면 가운데쯤 오게 스크롤합니다.
    fn reveal(&mut self, line: Line) {
        let (rows, offset) = (self.rows() as i32, self.scroll_offset() as i32);
        if !(0..rows).contains(&(line.0 + offset)) {
            self.scroll_to((rows / 2 - line.0).max(0) as usize);
        }
    }

    /// 화면에 보이는 결과를 다시 찾습니다. 그리기 전에 부르며, 화면이 그대로면 아무것도 하지 않습니다.
    pub fn refresh_search(&mut self) {
        let Some(regex) = &mut self.search.regex else { return };
        if self.search.seen == Some(self.revision) {
            return;
        }
        let offset = self.term.grid().display_offset() as i32;
        let start = Point::new(Line(-offset), Column(0));
        let end = Point::new(Line(self.term.screen_lines() as i32 - 1 - offset), self.term.last_column());
        self.search.visible = RegexIter::new(start, end, Direction::Right, &self.term, regex).collect();
        self.search.seen = Some(self.revision);
    }

    /// 화면에 보이는 결과입니다. 화면이 바뀐 뒤 다시 찾지 않았으면 비어 있습니다.
    pub(crate) fn visible_matches(&self) -> &[Match] {
        if self.search.seen == Some(self.revision) { &self.search.visible } else { &[] }
    }
}
