// SPDX-License-Identifier: MIT OR Apache-2.0

//! 화면에서 열 수 있는 주소를 찾습니다.

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::Flags;

use crate::Terminal;

/// 화면에 보이는 주소입니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub uri: String,
    /// 차지하는 칸입니다. (행, 시작 열, 열 수)이며 보이는 부분만 있습니다.
    pub cells: Vec<(usize, usize, usize)>,
}

/// 여러 줄에 걸친 주소는 이만큼까지만 이어 봅니다.
const MAX_LINES: i32 = 32;

/// 출력에 적힌 다른 형식(`file:`이나 앱이 등록한 형식)은 이 컴퓨터의 파일이나 앱을 열 수 있어 받지 않습니다.
fn allowed(uri: &str) -> bool {
    let known = ["https://", "http://", "mailto:"];
    let lower = uri.get(..8.min(uri.len())).unwrap_or_default().to_ascii_lowercase();
    known.iter().any(|scheme| lower.starts_with(scheme)) && uri.chars().all(in_url)
}

/// 주소에 쓸 수 있는 글자입니다. 다른 글자는 `%`로 적게 되어 있습니다.
fn in_url(c: char) -> bool {
    c.is_ascii_graphic() && !r#"<>"\`{}|^"#.contains(c)
}

/// `line` 안에서 `at`번째 글자를 포함하는 주소의 범위입니다.
fn url_at(line: &[char], at: usize) -> Option<std::ops::Range<usize>> {
    if !in_url(*line.get(at)?) {
        return None;
    }
    let first = line[..at].iter().rposition(|c| !in_url(*c)).map_or(0, |i| i + 1);
    let end = line[at..].iter().position(|c| !in_url(*c)).map_or(line.len(), |i| at + i);
    let text: String = line[first..end].iter().collect();
    let lower = text.to_ascii_lowercase();
    // 주소가 붙어 있으면 가리킨 곳 앞의 마지막 것을 고릅니다.
    let start = ["https://", "http://"].iter().flat_map(|s| lower.match_indices(s)).map(|(i, _)| first + i).filter(|i| *i <= at).max()?;
    let next = ["https://", "http://"].iter().filter_map(|s| lower[start - first + 1..].find(s)).min();
    let end = next.map_or(end, |n| start + 1 + n);
    // 문장 부호와 짝이 없는 닫는 괄호는 주소가 아닙니다.
    let mut url = &line[start..end];
    while let Some((last, rest)) = url.split_last() {
        let count = |c: char| url.iter().filter(|x| **x == c).count();
        let extra = match last {
            '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '*' => true,
            ')' => count(')') > count('('),
            ']' => count(']') > count('['),
            _ => false,
        };
        if !extra {
            break;
        }
        url = rest;
    }
    let host = url.iter().collect::<String>().split_once("://").is_some_and(|(_, rest)| !rest.is_empty());
    (host && at < start + url.len()).then(|| start..start + url.len())
}

impl Terminal {
    /// 화면의 칸에 있는 주소입니다.
    pub fn link_at(&self, row: usize, col: usize) -> Option<Link> {
        let point = self.point(row, col);
        let grid = self.term.grid();
        let linked = |p: Point| grid[p].hyperlink();
        if let Some(link) = linked(point).filter(|l| allowed(l.uri())) {
            let same = self.cells().filter(|c| linked(self.point(c.row, c.col)).is_some_and(|l| l == link));
            return Some(Link { uri: link.uri().to_owned(), cells: join(same.map(|c| (c.row, c.col, c.width))) });
        }
        // 자동 줄바꿈된 줄은 이어서 봅니다.
        let last = self.term.last_column();
        let wrapped = |line: Line| grid[line][last].flags.contains(Flags::WRAPLINE);
        let (mut first, mut end) = (point.line, point.line);
        while first > self.term.topmost_line() && point.line - first < MAX_LINES && wrapped(first - 1) {
            first -= 1;
        }
        while end < self.term.bottommost_line() && end - point.line < MAX_LINES && wrapped(end) {
            end += 1;
        }
        let (mut line, mut points) = (Vec::new(), Vec::new());
        let spacer = Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER;
        for l in (first.0..=end.0).map(Line) {
            for c in (0..=last.0).map(Column).filter(|c| !grid[l][*c].flags.intersects(spacer)) {
                line.push(grid[l][c].c);
                points.push(Point::new(l, c));
            }
        }
        let range = url_at(&line, points.iter().position(|p| *p == point)?)?;
        let uri = line[range.clone()].iter().collect();
        let offset = self.scroll_offset() as i32;
        let visible = points[range].iter().filter_map(|p| {
            let row = usize::try_from(p.line.0 + offset).ok().filter(|row| *row < self.rows())?;
            Some((row, p.column.0, 1))
        });
        Some(Link { uri, cells: join(visible) })
    }
}

/// 이어진 칸을 합칩니다.
fn join(cells: impl Iterator<Item = (usize, usize, usize)>) -> Vec<(usize, usize, usize)> {
    let mut out: Vec<(usize, usize, usize)> = Vec::new();
    for (row, col, width) in cells {
        match out.last_mut() {
            Some((r, c, w)) if *r == row && *c + *w == col => *w += width,
            _ => out.push((row, col, width)),
        }
    }
    out
}
