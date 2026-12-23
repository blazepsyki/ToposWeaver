// SPDX-License-Identifier: MIT OR Apache-2.0

//! 키, 마우스, 붙여넣기를 터미널로 보낼 바이트로 바꿉니다. 형식은 xterm을 따릅니다.

use alacritty_terminal::term::TermMode;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

impl Modifiers {
    fn any(self) -> bool {
        self.shift || self.ctrl || self.alt
    }

    /// xterm 형식의 조합 키 번호입니다.
    fn param(self) -> u8 {
        1 + u8::from(self.shift) + 2 * u8::from(self.alt) + 4 * u8::from(self.ctrl)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Key {
    /// 글자 키입니다. `key`는 조합 키를 뺀 글자, `text`는 키보드 배열과 AltGr까지 적용한 입력 글자입니다.
    Char { key: char, text: Option<String> },
    Enter,
    Backspace,
    Tab,
    Escape,
    Up,
    Down,
    Right,
    Left,
    Home,
    End,
    Insert,
    Delete,
    PageUp,
    PageDown,
    F(u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseAction {
    Press(MouseButton),
    Release(MouseButton),
    /// 누르고 있는 단추가 있으면 함께 전달합니다.
    Move(Option<MouseButton>),
}

pub(crate) fn key(key: &Key, mods: Modifiers, mode: TermMode) -> Vec<u8> {
    let with_alt = |bytes: &[u8]| {
        let mut out = if mods.alt { vec![0x1b] } else { Vec::new() };
        out.extend_from_slice(bytes);
        out
    };
    // 커서 키: 조합 키가 있으면 항상 CSI 형식을 씁니다.
    let cursor = |last: char| {
        if mods.any() {
            format!("\x1b[1;{}{last}", mods.param())
        } else if mode.contains(TermMode::APP_CURSOR) {
            format!("\x1bO{last}")
        } else {
            format!("\x1b[{last}")
        }
        .into_bytes()
    };
    let tilde = |n: u8| {
        if mods.any() { format!("\x1b[{n};{}~", mods.param()) } else { format!("\x1b[{n}~") }.into_bytes()
    };
    match key {
        Key::Char { key, text } => character(*key, text.as_deref(), mods),
        Key::Enter if mode.contains(TermMode::LINE_FEED_NEW_LINE) => with_alt(b"\r\n"),
        Key::Enter => with_alt(b"\r"),
        Key::Backspace => with_alt(if mods.ctrl { b"\x08" } else { b"\x7f" }),
        Key::Tab if mods.shift => with_alt(b"\x1b[Z"),
        Key::Tab => with_alt(b"\t"),
        Key::Escape => with_alt(b"\x1b"),
        Key::Up => cursor('A'),
        Key::Down => cursor('B'),
        Key::Right => cursor('C'),
        Key::Left => cursor('D'),
        Key::Home => cursor('H'),
        Key::End => cursor('F'),
        Key::Insert => tilde(2),
        Key::Delete => tilde(3),
        Key::PageUp => tilde(5),
        Key::PageDown => tilde(6),
        Key::F(n @ 1..=4) => {
            let last = char::from(b'P' + n - 1);
            if mods.any() { format!("\x1b[1;{}{last}", mods.param()) } else { format!("\x1bO{last}") }.into_bytes()
        }
        Key::F(n @ 5..=12) => tilde([15, 17, 18, 19, 20, 21, 23, 24][usize::from(n - 5)]),
        Key::F(_) => Vec::new(),
    }
}

fn character(key: char, text: Option<&str>, mods: Modifiers) -> Vec<u8> {
    let printable = text.filter(|t| !t.is_empty() && !t.chars().any(char::is_control));
    // AltGr는 Ctrl+Alt로 전달됩니다. 이때 만들어진 글자가 있으면 그 글자를 보냅니다.
    if let Some(text) = printable.filter(|t| mods.ctrl && mods.alt && !t.eq_ignore_ascii_case(&key.to_string())) {
        return text.as_bytes().to_vec();
    }
    let mut out = if mods.alt { vec![0x1b] } else { Vec::new() };
    if mods.ctrl {
        match control(key) {
            Some(byte) => out.push(byte),
            None => return Vec::new(),
        }
    } else {
        match printable {
            Some(text) => out.extend_from_slice(text.as_bytes()),
            None => out.extend_from_slice(key.encode_utf8(&mut [0; 4]).as_bytes()),
        }
    }
    out
}

fn control(key: char) -> Option<u8> {
    Some(match key.to_ascii_lowercase() {
        c @ 'a'..='z' => c as u8 - b'a' + 1,
        ' ' | '@' | '2' | '`' => 0x00,
        '[' | '{' | '3' => 0x1b,
        '\\' | '|' | '4' => 0x1c,
        ']' | '}' | '5' => 0x1d,
        '^' | '~' | '6' => 0x1e,
        '_' | '/' | '-' | '7' => 0x1f,
        '?' | '8' => 0x7f,
        _ => return None,
    })
}

/// 줄바꿈은 Enter 키와 같은 `\r`로 보냅니다. 프로그램이 요청했으면 붙여넣기 표시로 감쌉니다.
pub(crate) fn paste(text: &str, mode: TermMode) -> Vec<u8> {
    let text = text.replace("\r\n", "\r").replace('\n', "\r").replace('\0', "");
    if mode.contains(TermMode::BRACKETED_PASTE) {
        // 내용에 든 끝 표시로 붙여넣기를 빠져나가 명령을 실행하지 못하게 합니다.
        let text = text.replace(['\x1b', '\x03'], "");
        format!("\x1b[200~{text}\x1b[201~").into_bytes()
    } else {
        text.into_bytes()
    }
}

pub(crate) fn mouse(action: MouseAction, row: usize, col: usize, mods: Modifiers, mode: TermMode) -> Option<Vec<u8>> {
    if !mode.intersects(TermMode::MOUSE_MODE) {
        return None;
    }
    let (button, release) = match action {
        MouseAction::Press(b) => (Some(b), false),
        MouseAction::Release(b) => (Some(b), true),
        MouseAction::Move(Some(b)) if mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION) => (Some(b), false),
        MouseAction::Move(None) if mode.contains(TermMode::MOUSE_MOTION) => (None, false),
        MouseAction::Move(_) => return None,
    };
    let sgr = mode.contains(TermMode::SGR_MOUSE);
    let mut code: u32 = match button {
        Some(MouseButton::Left) => 0,
        Some(MouseButton::Middle) => 1,
        Some(MouseButton::Right) => 2,
        Some(MouseButton::WheelUp) => 64,
        Some(MouseButton::WheelDown) => 65,
        None => 3,
    };
    if release && !sgr {
        code = 3;
    }
    if matches!(action, MouseAction::Move(_)) {
        code += 32;
    }
    code += 4 * u32::from(mods.shift) + 8 * u32::from(mods.alt) + 16 * u32::from(mods.ctrl);
    let (x, y) = (col as u32 + 1, row as u32 + 1);
    if sgr {
        return Some(format!("\x1b[<{code};{x};{y}{}", if release { 'm' } else { 'M' }).into_bytes());
    }
    let mut out = b"\x1b[M".to_vec();
    for value in [code + 32, x + 32, y + 32] {
        if mode.contains(TermMode::UTF8_MOUSE) && value < 0x800 {
            out.extend_from_slice(char::from_u32(value)?.encode_utf8(&mut [0; 4]).as_bytes());
        } else {
            // 이 형식은 223번째 행·열까지만 표현할 수 있습니다.
            out.push(u8::try_from(value).ok()?);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Modifiers = Modifiers { shift: false, ctrl: false, alt: false };
    const CTRL: Modifiers = Modifiers { ctrl: true, ..NONE };
    const ALT: Modifiers = Modifiers { alt: true, ..NONE };
    const SHIFT: Modifiers = Modifiers { shift: true, ..NONE };

    fn enc(k: Key, mods: Modifiers, mode: TermMode) -> String {
        String::from_utf8(key(&k, mods, mode)).unwrap()
    }

    fn ch(key: char, text: Option<&str>) -> Key {
        Key::Char { key, text: text.map(str::to_owned) }
    }

    #[test]
    fn cursor_keys_follow_application_mode_and_modifiers() {
        assert_eq!(enc(Key::Up, NONE, TermMode::NONE), "\x1b[A");
        assert_eq!(enc(Key::Up, NONE, TermMode::APP_CURSOR), "\x1bOA");
        assert_eq!(enc(Key::Home, NONE, TermMode::APP_CURSOR), "\x1bOH");
        assert_eq!(enc(Key::Right, CTRL, TermMode::APP_CURSOR), "\x1b[1;5C");
        assert_eq!(enc(Key::Delete, NONE, TermMode::APP_CURSOR), "\x1b[3~");
        assert_eq!(enc(Key::PageUp, SHIFT, TermMode::NONE), "\x1b[5;2~");
    }

    #[test]
    fn function_and_editing_keys() {
        assert_eq!(enc(Key::F(1), NONE, TermMode::NONE), "\x1bOP");
        assert_eq!(enc(Key::F(4), SHIFT, TermMode::NONE), "\x1b[1;2S");
        assert_eq!(enc(Key::F(5), NONE, TermMode::NONE), "\x1b[15~");
        assert_eq!(enc(Key::F(12), CTRL, TermMode::NONE), "\x1b[24;5~");
        assert_eq!(enc(Key::Tab, SHIFT, TermMode::NONE), "\x1b[Z");
        assert_eq!(enc(Key::Backspace, NONE, TermMode::NONE), "\x7f");
        assert_eq!(enc(Key::Enter, ALT, TermMode::NONE), "\x1b\r");
    }

    #[test]
    fn characters_with_modifiers() {
        assert_eq!(enc(ch('a', Some("A")), SHIFT, TermMode::NONE), "A");
        assert_eq!(enc(ch('c', Some("\x03")), CTRL, TermMode::NONE), "\x03");
        assert_eq!(enc(ch(' ', Some(" ")), CTRL, TermMode::NONE), "\0");
        assert_eq!(enc(ch('b', Some("b")), ALT, TermMode::NONE), "\x1bb");
        let ctrl_alt = Modifiers { ctrl: true, alt: true, shift: false };
        assert_eq!(enc(ch('q', Some("@")), ctrl_alt, TermMode::NONE), "@");
        assert_eq!(enc(ch('c', None), ctrl_alt, TermMode::NONE), "\x1b\x03");
        assert_eq!(enc(ch('c', Some("c")), ctrl_alt, TermMode::NONE), "\x1b\x03");
        assert_eq!(enc(ch('=', Some("=")), CTRL, TermMode::NONE), "");
    }

    #[test]
    fn bracketed_paste_cannot_be_escaped() {
        assert_eq!(paste("a\r\nb\nc\0", TermMode::NONE), b"a\rb\rc");
        assert_eq!(
            paste("a\x1b[201~\nrm", TermMode::BRACKETED_PASTE),
            b"\x1b[200~a[201~\rrm\x1b[201~"
        );
    }

    #[test]
    fn mouse_reports() {
        let left = MouseAction::Press(MouseButton::Left);
        assert_eq!(mouse(left, 0, 0, NONE, TermMode::NONE), None);
        let sgr = TermMode::MOUSE_REPORT_CLICK | TermMode::SGR_MOUSE;
        assert_eq!(mouse(left, 4, 9, NONE, sgr).unwrap(), b"\x1b[<0;10;5M");
        assert_eq!(mouse(MouseAction::Release(MouseButton::Left), 4, 9, CTRL, sgr).unwrap(), b"\x1b[<16;10;5m");
        assert_eq!(mouse(MouseAction::Press(MouseButton::WheelUp), 0, 0, NONE, sgr).unwrap(), b"\x1b[<64;1;1M");
        let drag = MouseAction::Move(Some(MouseButton::Left));
        assert_eq!(mouse(drag, 0, 1, NONE, sgr), None);
        assert_eq!(mouse(drag, 0, 1, NONE, sgr | TermMode::MOUSE_DRAG).unwrap(), b"\x1b[<32;2;1M");
        let old = TermMode::MOUSE_REPORT_CLICK;
        assert_eq!(mouse(left, 0, 0, NONE, old).unwrap(), b"\x1b[M !!");
        assert_eq!(mouse(left, 0, 300, NONE, old), None);
    }
}
