// SPDX-License-Identifier: MIT OR Apache-2.0

use super::*;

/// 응답을 버리는 시험용 도우미입니다.
fn feed(terminal: &mut Terminal, bytes: impl AsRef<[u8]>) {
    let _ = terminal.advance(bytes.as_ref());
}

fn with(rows: usize, cols: usize, bytes: impl AsRef<[u8]>) -> Terminal {
    let mut terminal = Terminal::new(rows, cols);
    feed(&mut terminal, bytes);
    terminal
}

/// 한 행의 글입니다. 폭이 2인 글자 뒤에는 `_`를 넣어 자리를 확인합니다.
fn row(terminal: &Terminal, row: usize) -> String {
    let mut out = String::new();
    for cell in terminal.cells().filter(|cell| cell.row == row) {
        out.push(cell.c);
        if cell.width == 2 {
            out.push('_');
        }
    }
    out
}

fn cursor(terminal: &Terminal) -> (usize, usize) {
    let cursor = terminal.cursor().unwrap();
    (cursor.row, cursor.col)
}

#[test]
fn ech_erases_without_shifting_remaining_cells() {
    let mut t = with(1, 8, "ABCDE\r\x1b[2C\x1b[1X");
    assert_eq!((row(&t, 0).as_str(), cursor(&t)), ("AB DE   ", (0, 2)));
    feed(&mut t, "\x1b[65535X");
    assert_eq!((row(&t, 0).as_str(), cursor(&t)), ("AB      ", (0, 2)));
}

#[test]
fn alternate_screen_restores_primary_screen() {
    let mut t = with(2, 8, "BASE\x1b[?1049h\x1b[HALT");
    assert_eq!(row(&t, 0), "ALT     ");
    feed(&mut t, "\x1b[?1049l");
    assert_eq!((row(&t, 0).as_str(), cursor(&t)), ("BASE    ", (0, 4)));
}

#[test]
fn full_row_defers_wrap_and_sgr_preserves_pending_wrap() {
    let mut t = with(2, 4, "ABCD\x1b[31m");
    assert_eq!((row(&t, 1).as_str(), cursor(&t)), ("    ", (0, 3)));
    feed(&mut t, "E");
    assert_eq!((row(&t, 0).as_str(), row(&t, 1).as_str()), ("ABCD", "E   "));
    let t = with(2, 4, "ABCD\rZ");
    assert_eq!((row(&t, 0).as_str(), cursor(&t)), ("ZBCD", (0, 1)));
}

#[test]
fn editing_at_right_margin_stays_in_bounds() {
    for command in ["\x1b[K", "\x1b[1K", "\x1b[2K", "\x1b[X", "\x1b[@", "\x1b[P"] {
        let t = with(1, 4, format!("ABCD{command}"));
        assert_eq!((row(&t, 0).chars().count(), cursor(&t)), (4, (0, 3)), "{command:?}");
    }
}

/// 한글의 한쪽 셀만 지우거나 밀면 남은 반쪽도 지웁니다.
#[test]
fn erasing_half_of_wide_character_clears_the_whole_glyph() {
    for (command, expected) in [
        ("\r\x1b[1X", "  AB나_  "),
        ("\r\x1b[1C\x1b[1X", "  AB나_  "),
        ("\r\x1b[5C\x1b[K", "가_AB    "),
        ("\r\x1b[4C\x1b[1K", "      "),
        ("\r\x1b[1P", " AB나_   "),
        ("\r\x1b[1C\x1b[1@", "   AB나_ "),
        ("\r\x1b[1CX", " XAB나_  "),
    ] {
        let t = with(1, 8, format!("가AB나{command}"));
        assert_eq!(row(&t, 0).trim_end(), expected.trim_end(), "{command:?}");
    }
}

#[test]
fn wide_character_moves_to_next_row_when_one_column_is_left() {
    let mut t = with(2, 5, "가나다");
    assert_eq!((row(&t, 0).as_str(), row(&t, 1).as_str()), ("가_나_ ", "다_   "));
    t.resize(2, 6);
    assert_eq!((row(&t, 0).as_str(), row(&t, 1).as_str()), ("가_나_다_", "      "));
}

#[test]
fn reflow_keeps_text_cursor_and_pending_wrap() {
    let mut t = with(2, 4, "가ABC");
    t.resize(2, 8);
    assert_eq!((row(&t, 0).as_str(), cursor(&t)), ("가_ABC   ", (0, 5)));
    feed(&mut t, "D");
    assert_eq!(row(&t, 0), "가_ABCD  ");

    let mut t = with(2, 4, "ABCD");
    t.resize(2, 8);
    feed(&mut t, "E");
    assert_eq!(row(&t, 0), "ABCDE   ");

    let mut t = with(2, 4, "ABCD");
    t.resize(2, 2);
    feed(&mut t, "E");
    assert_eq!((row(&t, 0).as_str(), row(&t, 1).as_str()), ("CD", "E "));
}

#[test]
fn repeated_resize_keeps_korean_text() {
    let text = "가나다라마바사 아자차카타파하 abc 1234567890";
    let mut t = with(10, 40, text);
    for cols in [7, 13, 2, 80, 5, 80] {
        t.resize(10, cols);
        t.scroll_to(0);
        let mut all = t.screen_text();
        for offset in 1..=t.history_len() {
            t.scroll_to(offset);
            all.insert_str(0, &format!("{}\n", t.screen_text().lines().next().unwrap()));
        }
        // 줄 끝의 공백은 screen_text가 빼므로 비교에서 제외합니다.
        assert_eq!(all.replace(['\n', ' '], ""), text.replace(' ', ""), "{cols}열");
    }
}

#[test]
fn tiny_sizes_are_usable() {
    let mut t = Terminal::new(0, 0);
    assert_eq!((t.rows(), t.cols()), (1, 2));
    feed(&mut t, "가AB\x1b[K");
    assert!(!t.resize(0, 1));
}

#[test]
fn combining_characters_stay_with_their_base() {
    let t = with(1, 6, "e\u{301}x");
    assert_eq!(t.screen_text(), "e\u{301}x");
    assert_eq!(cursor(&t), (0, 2));
}

#[test]
fn responses_are_returned_to_the_program() {
    let mut t = Terminal::new(4, 10);
    assert_eq!(t.advance(b"\x1b[2;3H\x1b[6n"), b"\x1b[2;3R");
    assert!(t.advance(b"\x1b[c").starts_with(b"\x1b[?"));
    assert_eq!(t.advance(b"\x1b]11;?\x07"), b"\x1b]11;rgb:0000/0000/0000\x07");
    assert!(t.advance(b"\x1b]52;c;c2VjcmV0\x07\x1b]52;c;?\x07").is_empty());
}

#[test]
fn synchronized_output_is_shown_after_timeout() {
    let mut t = with(1, 6, "\x1b[?2026hABC");
    assert_eq!(row(&t, 0), "      ");
    let deadline = t.sync_deadline().unwrap();
    std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
    let _ = t.flush_expired_sync();
    assert_eq!((row(&t, 0).as_str(), t.sync_deadline()), ("ABC   ", None));
    feed(&mut t, "\r\x1b[?2026hXYZ\x1b[?2026l");
    assert_eq!(row(&t, 0), "XYZ   ");
}

#[test]
fn selection_joins_wrapped_rows_and_follows_scrolling() {
    let mut t = with(3, 4, "가ABC\r\nDE");
    t.select_start(0, 0, false);
    t.select_update(2, 1, true);
    assert_eq!(t.selected_text().unwrap(), "가ABC\nDE");
    assert!(t.cells().any(|cell| cell.selected));
    feed(&mut t, "\r\n\n\n");
    assert_eq!(t.selected_text().unwrap(), "가ABC\nDE");
    t.scroll_to(usize::MAX);
    assert_eq!(t.scroll_offset(), t.history_len());
    assert!(t.cells().any(|cell| cell.selected && cell.c == '가'));
    t.clear_selection();
    assert_eq!(t.selected_text(), None);
    // 끌지 않고 누르기만 하면 선택하지 않습니다.
    t.select_start(0, 0, false);
    assert_eq!(t.selected_text(), None);
}

#[test]
fn history_view_stays_in_place_during_output() {
    let mut t = Terminal::new(2, 4);
    for n in 0..10 {
        feed(&mut t, format!("{n}\r\n"));
    }
    t.scroll_by(3);
    let before = t.screen_text();
    assert_eq!(t.cursor(), None);
    feed(&mut t, "new\r\n");
    assert_eq!(t.screen_text(), before);
}

#[test]
fn wheel_goes_to_program_or_history() {
    let mods = Modifiers::default();
    let mut t = with(2, 4, "1\r\n2\r\n3\r\n4");
    assert_eq!((t.wheel(true, 0, 0, mods), t.scroll_offset()), (None, 2));
    t.scroll_to(0);
    feed(&mut t, "\x1b[?1049h");
    assert_eq!(t.wheel(true, 0, 0, mods).unwrap(), b"\x1b[A\x1b[A\x1b[A");
    feed(&mut t, "\x1b[?1000h\x1b[?1006h");
    assert!(t.wants_mouse());
    assert_eq!(t.wheel(false, 1, 2, mods).unwrap(), b"\x1b[<65;3;2M");
}

#[test]
fn colors_and_attributes_are_resolved() {
    let t = with(1, 6, "\x1b[31mA\x1b[7mB\x1b[0;8;44mC\x1b[0;38;5;16;48;2;1;2;3mD\x1b[0;1;3;4;9mE");
    let cells: Vec<_> = t.cells().collect();
    let p = Palette::default();
    assert_eq!((cells[0].fg, cells[0].bg), (p.ansi[1], p.background));
    assert_eq!((cells[1].fg, cells[1].bg), (p.background, p.ansi[1]));
    assert_eq!((cells[2].fg, cells[2].bg), (p.ansi[4], p.ansi[4]));
    assert_eq!((cells[3].fg, cells[3].bg), (Rgb { r: 0, g: 0, b: 0 }, Rgb { r: 1, g: 2, b: 3 }));
    let e = &cells[4];
    assert!(e.bold && e.italic && e.underline && e.strikeout);
}

#[test]
fn focus_is_reported_only_when_requested() {
    let mut t = Terminal::new(1, 4);
    assert_eq!(t.encode_focus(true), None);
    feed(&mut t, "\x1b[?1004h");
    assert_eq!(t.encode_focus(false).unwrap(), b"\x1b[O");
}

// ── 찾기, 주소, 기록 ────────────────────────────────────────────────────

/// 찾은 글에 `[]`를, 지금 가리키는 글에 `<>`를 두릅니다.
fn marks(t: &mut Terminal, row: usize) -> String {
    t.refresh_search();
    let mut out = String::new();
    for cell in t.cells().filter(|c| c.row == row) {
        match (cell.selected, cell.found) {
            (true, _) => out.extend(['<', cell.c, '>']),
            (_, true) => out.extend(['[', cell.c, ']']),
            _ => out.push(cell.c),
        }
    }
    out.trim_end().to_owned()
}

#[test]
fn search_walks_through_history_and_wraps_around() {
    let mut t = Terminal::new(3, 20);
    for i in 0..50 {
        feed(&mut t, format!("line {i} {}\r\n", if i % 20 == 0 { "찾을 글" } else { "-" }));
    }
    feed(&mut t, "찾을 글 a.c abc");
    assert_eq!(t.search("찾을 글"), Found { index: 4, total: 4 });
    assert_eq!(marks(&mut t, 2), "<찾><을>< ><글> a.c abc");
    assert_eq!(t.find(true), Found { index: 3, total: 4 });
    assert!(t.scroll_offset() > 0 && t.screen_text().contains("line 40"), "{}", t.screen_text());
    assert_eq!(t.selected_text().as_deref(), Some("찾을 글"));
    // 출력이 더 와도 가리키던 곳에서 이어집니다.
    feed(&mut t, "\r\n\r\n\r\n\r\n");
    assert_eq!([true, true, true].map(|older| t.find(older).index), [2, 1, 4]);
    assert_eq!([false, false].map(|older| t.find(older).index), [1, 2]);
    // 특수 문자는 글자 그대로 찾고, 대문자가 있을 때만 구분합니다.
    assert_eq!([("a.c", 1), ("LINE", 0), ("line 4", 11), ("없음", 0), ("", 0)].map(|(q, _)| t.search(q).total), [1, 0, 11, 0, 0]);
    assert!(!t.cells().any(|c| c.found));
}

#[test]
fn search_highlights_only_while_the_screen_is_the_same() {
    let mut t = with(2, 10, "ab ab\r\nab");
    assert_eq!(t.search("ab").total, 3);
    assert_eq!((marks(&mut t, 0), marks(&mut t, 1)), ("[a][b] [a][b]".into(), "<a><b>".into()));
    feed(&mut t, "\r\nx");
    assert!(!t.cells().any(|c| c.found));
    assert_eq!(marks(&mut t, 0), "<a><b>");
}

#[test]
fn finds_urls_in_text() {
    let url = |text: &str, col: usize| with(4, 40, text).link_at(0, col).map(|l| l.uri);
    for (text, expected) in [
        ("see https://example.com/a?b=c#d.", Some("https://example.com/a?b=c#d")),
        ("(https://en.wikipedia.org/wiki/A_(b))", Some("https://en.wikipedia.org/wiki/A_(b)")),
        ("https://example.com/를 여십시오", Some("https://example.com/")),
        ("HTTP://EXAMPLE.COM", Some("HTTP://EXAMPLE.COM")),
        ("file:///C:/Windows/notepad.exe", None),
        ("no address here at all", None),
        ("a https:// b", None),
    ] {
        assert_eq!(url(text, 8).as_deref(), expected, "{text}");
    }
    assert_eq!(url("https://a.com,https://b.com", 20).as_deref(), Some("https://b.com"));
    assert_eq!(url("https://a.com,https://b.com", 3).as_deref(), Some("https://a.com"));
    assert_eq!(url("한글 https://a.com/x", 4), None);

    // 자동 줄바꿈된 주소는 이어 붙입니다.
    let t = with(3, 10, "go https://example.com/abc");
    let link = t.link_at(1, 2).unwrap();
    assert_eq!((link.uri.as_str(), link.cells.as_slice()), ("https://example.com/abc", &[(0, 3, 7), (1, 0, 10), (2, 0, 6)][..]));
}

#[test]
fn hidden_link_addresses_are_limited_to_web_and_mail() {
    let link = |uri: &str| with(1, 20, format!("\x1b]8;;{uri}\x1b\\여기\x1b]8;;\x1b\\ 끝")).link_at(0, 2);
    let found = link("https://example.com/").unwrap();
    assert_eq!((found.uri.as_str(), found.cells.as_slice()), ("https://example.com/", &[(0, 0, 4)][..]));
    assert!(link("mailto:a@b.c").is_some());
    assert_eq!(["file:///c:/a.exe", "ms-settings:", "javascript:alert(1)", "https://a.com/\" --x"].map(link), [None, None, None, None]);
}

#[test]
fn transcript_keeps_what_was_seen() {
    let mut log = Transcript::new(&Terminal::new(3, 10));
    let mut out = String::new();
    // 색, 지우고 다시 쓰기, 진행률, 자동 줄바꿈입니다.
    for part in ["\x1b[31m빨강\x1b[0m\r\n", "abd\x08c\r\n", "10%\r50%\r100%\r\n", "0123456789가나\r\n"] {
        out += &log.advance(part.as_bytes());
    }
    assert_eq!(out, "빨강\nabc\n100%\n");
    assert_eq!(log.tail().as_deref(), Some("0123456789가나\n"));
    // 전체 화면 프로그램의 화면은 남기지 않습니다.
    out += &log.advance(b"$ vim\r\n\x1b[?1049h\x1b[H~~~~\r\n\r\n\r\n\r\nxx");
    assert_eq!(log.tail(), None);
    out += &log.advance("\x1b[?1049l끝".as_bytes());
    // 화면을 지워도 보였던 글은 남습니다.
    out += &log.advance(b"\x1b[H\x1b[2Jnew");
    out += &log.finish();
    assert_eq!(out, "빨강\nabc\n100%\n0123456789가나\n$ vim\n끝\nnew\n");
}

#[test]
fn transcript_loses_no_line_in_bulk_output() {
    let mut log = Transcript::new(&Terminal::new(24, 80));
    let input: String = (0..50_000).map(|i| format!("{i}\r\n")).collect();
    let mut out = String::new();
    for part in input.as_bytes().chunks(32 * 1024) {
        out += &log.advance(part);
    }
    out += &log.finish();
    assert_eq!(out, input.replace('\r', ""));
}

#[test]
fn transcript_can_start_in_the_middle() {
    let mut log = Transcript::new(&with(2, 10, "하나\r\n둘\r\n셋\r\n$ "));
    let mut out = log.advance(b"");
    assert_eq!(out, "하나\n둘\n");
    out += &log.advance(b"ls\r\n");
    out += &log.finish();
    assert_eq!(out, "하나\n둘\n셋\n$ ls\n");
    let mut log = Transcript::new(&with(2, 10, "a\x1b[?1049hb"));
    assert_eq!(log.advance(b"c\r\n\r\n\r\n\x1b[?1049ld"), "");
    assert_eq!(log.finish(), "d\n");
}

#[test]
fn programs_ask_for_title_bell_and_copy() {
    let mut t = with(1, 10, "\x1b]0;vim 문서\x07\x07\x07\x1b]52;c;7ZWc6riA\x07");
    assert_eq!(t.title(), Some("vim 문서"));
    assert_eq!(t.take_notices(), [Notice::Bell, Notice::Copy("한글".into())]);
    assert!(t.take_notices().is_empty());
    feed(&mut t, "\x1b]2;\x07");
    assert_eq!(t.title(), None);
    // 클립보드를 읽는 요청에는 답하지 않습니다.
    assert!(t.advance(b"\x1b]52;c;?\x07").is_empty());
}
