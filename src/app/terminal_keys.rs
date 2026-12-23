// SPDX-License-Identifier: MIT OR Apache-2.0

//! `iced`의 키 이벤트를 터미널 키로 바꿉니다.

use iced::keyboard::key::{Named, Physical};
use iced::keyboard::{self, Location, Modifiers};
use topos_terminal::input::Key;

pub fn terminal_key(
    key: &keyboard::Key,
    text: Option<&str>,
    physical_key: Physical,
    location: Location,
    modifiers: Modifiers,
) -> Option<Key> {
    // NumLock이 켜진 숫자 패드는 이름 있는 키로 오더라도 숫자를 보냅니다.
    if location == Location::Numpad {
        if let Some(text) = text.filter(|t| t.chars().all(|c| c.is_ascii_digit() || ".-+*/".contains(c))) {
            if let Some(key) = text.chars().next() {
                return Some(Key::Char { key, text: Some(text.to_owned()) });
            }
        }
    }
    let named = match key {
        keyboard::Key::Named(named) => named,
        keyboard::Key::Character(c) => {
            let shortcut = modifiers.control() || modifiers.alt();
            let latin = key.to_latin(physical_key).filter(|_| shortcut);
            let key = latin.or_else(|| c.chars().next())?;
            // 한글 등은 IME가 완성한 글자로 따로 옵니다. 여기서 보내면 두 번 입력됩니다.
            let text = text.filter(|t| t.is_ascii());
            return (shortcut || text.is_some())
                .then(|| Key::Char { key, text: text.map(str::to_owned) });
        }
        keyboard::Key::Unidentified => return None,
    };
    Some(match named {
        Named::Space => Key::Char { key: ' ', text: Some(" ".to_owned()) },
        Named::Enter => Key::Enter,
        Named::Backspace => Key::Backspace,
        Named::Tab => Key::Tab,
        Named::Escape => Key::Escape,
        Named::ArrowUp => Key::Up,
        Named::ArrowDown => Key::Down,
        Named::ArrowRight => Key::Right,
        Named::ArrowLeft => Key::Left,
        Named::Home => Key::Home,
        Named::End => Key::End,
        Named::Insert => Key::Insert,
        Named::Delete => Key::Delete,
        Named::PageUp => Key::PageUp,
        Named::PageDown => Key::PageDown,
        Named::F1 => Key::F(1),
        Named::F2 => Key::F(2),
        Named::F3 => Key::F(3),
        Named::F4 => Key::F(4),
        Named::F5 => Key::F(5),
        Named::F6 => Key::F(6),
        Named::F7 => Key::F(7),
        Named::F8 => Key::F(8),
        Named::F9 => Key::F(9),
        Named::F10 => Key::F(10),
        Named::F11 => Key::F(11),
        Named::F12 => Key::F(12),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::keyboard::key::Code;

    fn convert(key: keyboard::Key, text: Option<&str>, code: Code, location: Location, mods: Modifiers) -> Option<Key> {
        terminal_key(&key, text, Physical::Code(code), location, mods)
    }

    #[test]
    fn characters_numpad_and_ime() {
        let std = Location::Standard;
        let c = |c: &str| keyboard::Key::Character(c.into());
        let char = |key, text: Option<&str>| Some(Key::Char { key, text: text.map(str::to_owned) });
        assert_eq!(convert(c("a"), Some("A"), Code::KeyA, std, Modifiers::SHIFT), char('a', Some("A")));
        assert_eq!(convert(c("ㅊ"), None, Code::KeyC, std, Modifiers::empty()), None);
        assert_eq!(convert(c("ㅊ"), None, Code::KeyC, std, Modifiers::CTRL), char('c', None));
        let insert = keyboard::Key::Named(Named::Insert);
        assert_eq!(
            convert(insert.clone(), Some("0"), Code::Numpad0, Location::Numpad, Modifiers::empty()),
            char('0', Some("0"))
        );
        assert_eq!(convert(insert, None, Code::Numpad0, Location::Numpad, Modifiers::empty()), Some(Key::Insert));
        let shift = keyboard::Key::Named(Named::Shift);
        assert_eq!(convert(shift, None, Code::ShiftLeft, std, Modifiers::SHIFT), None);
    }
}
