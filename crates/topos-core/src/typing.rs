// SPDX-License-Identifier: MIT OR Apache-2.0

//! 서버나 장비가 입력한 글자를 되돌려 보내지 않을 때, 이 컴퓨터에서 대신 보여 주고 고치는 부분입니다.

use encoding_rs::{EncoderResult, Encoding, UTF_8};
use unicode_width::UnicodeWidthChar as _;

/// 이름에 맞는 인코딩입니다. 모르는 이름이거나 글자를 보낼 수 없는 인코딩이면 UTF-8로 봅니다.
pub(crate) fn encoding(name: &str) -> &'static Encoding {
    Encoding::for_label(name.as_bytes()).filter(|e| e.output_encoding() == *e).unwrap_or(UTF_8)
}

/// 글을 서버의 인코딩으로 바꿉니다. 그 인코딩에 없는 글자는 `?`로 보냅니다.
pub(crate) fn encode(text: &str, encoding: &'static Encoding) -> Vec<u8> {
    let mut encoder = encoding.new_encoder();
    let (mut out, mut rest) = (Vec::new(), text);
    loop {
        out.reserve(rest.len() * 4 + 16);
        let (result, read) = encoder.encode_from_utf8_to_vec_without_replacement(rest, &mut out, true);
        rest = &rest[read..];
        match result {
            EncoderResult::InputEmpty => return out,
            EncoderResult::OutputFull => {}
            EncoderResult::Unmappable(_) => out.push(b'?'),
        }
    }
}

/// Enter로 입력한 `\r`이나 `\r\n`을 `end`로 바꿉니다.
pub fn end_lines(bytes: &[u8], end: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut bytes = bytes.iter().peekable();
    while let Some(&byte) = bytes.next() {
        if byte == b'\r' {
            bytes.next_if_eq(&&b'\n');
            out.extend_from_slice(end);
        } else {
            out.push(byte);
        }
    }
    out
}

pub struct LocalTyping {
    encoding: &'static Encoding,
    /// 아직 보내지 않은 줄입니다.
    line: String,
}

impl LocalTyping {
    pub fn new(encoding_name: &str) -> Self {
        Self { encoding: encoding(encoding_name), line: String::new() }
    }

    /// 서버로 보낼 것과 화면에 보여 줄 것을 반환합니다. 둘 다 서버의 인코딩입니다. 한 번에 받은 것은 글자
    /// 중간에서 끊기지 않아야 합니다.
    ///
    /// `edit`이면 Enter를 누를 때까지 모았다가 한 줄씩 보내며, 그 전에는 Backspace로 고칠 수 있습니다.
    pub fn input(&mut self, bytes: &[u8], edit: bool) -> (Vec<u8>, Vec<u8>) {
        let text = self.encoding.decode_without_bom_handling(bytes).0;
        // 화살표 같은 키입니다. 한 줄씩 받는 서버는 처리하지 못하고, 화면에 보여 줄 글자도 아닙니다.
        if text.starts_with('\x1b') {
            return (if edit { Vec::new() } else { bytes.to_vec() }, Vec::new());
        }
        let (mut send, mut echo) = (String::new(), String::new());
        for c in text.replace("\r\n", "\r").chars() {
            match c {
                '\r' | '\n' => {
                    send.push_str(&std::mem::take(&mut self.line));
                    send.push(c);
                    echo.push_str("\r\n");
                }
                '\x08' | '\x7f' if edit => echo.extend(self.line.pop().map(erase)),
                // Ctrl+U는 줄 전체를 지웁니다.
                '\x15' if edit => echo.extend(std::mem::take(&mut self.line).chars().map(erase)),
                '\x08' | '\x7f' => echo.push_str(&erase(' ')),
                c if c.is_control() => {
                    send.push_str(&std::mem::take(&mut self.line));
                    send.push(c);
                    match c {
                        '\t' => echo.push(c),
                        c if c.is_ascii() => echo.extend(['^', char::from(c as u8 + b'@')]),
                        _ => {}
                    }
                }
                c => {
                    self.line.push(c);
                    echo.push(c);
                }
            }
        }
        if edit {
            (encode(&send, self.encoding), encode(&echo, self.encoding))
        } else {
            self.line.clear();
            (bytes.to_vec(), encode(&echo, self.encoding))
        }
    }

    /// 아직 보내지 않은 글입니다. 한 줄씩 보내던 것을 그만둘 때 부릅니다.
    pub fn take(&mut self) -> Vec<u8> {
        encode(&std::mem::take(&mut self.line), self.encoding)
    }
}

/// 글자 하나를 화면에서 지우는 출력입니다.
fn erase(c: char) -> String {
    let width = c.width().unwrap_or(0);
    let back = "\x08".repeat(width);
    format!("{back}{}{back}", " ".repeat(width))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(typing: &mut LocalTyping, text: &str, edit: bool) -> (String, String) {
        let (send, echo) = typing.input(&encode(text, typing.encoding), edit);
        let decode = |bytes: &[u8]| typing.encoding.decode(bytes).0.into_owned();
        (decode(&send), decode(&echo))
    }

    #[test]
    fn a_line_is_edited_before_it_is_sent() {
        for encoding in ["UTF-8", "EUC-KR"] {
            let mut typing = LocalTyping::new(encoding);
            let mut step = |text: &str| typed(&mut typing, text, true);
            assert_eq!(step("a한"), ("".into(), "a한".into()));
            assert_eq!(step("\x7f"), ("".into(), "\x08\x08  \x08\x08".into()));
            assert_eq!(step("\x1b[A"), ("".into(), "".into()));
            assert_eq!(step("b\r\nc"), ("ab\r".into(), "b\r\nc".into()));
            assert_eq!(step("\x15\x7f"), ("".into(), "\x08 \x08".into()));
            assert_eq!(step("d\x03"), ("d\x03".into(), "d^C".into()));
            assert_eq!(step("글"), ("".into(), "글".into()));
            assert_eq!(typing.take(), encode("글", typing.encoding));
            assert_eq!(typing.take(), b"");
        }
    }

    #[test]
    fn keys_are_sent_at_once_without_editing() {
        let mut typing = LocalTyping::new("UTF-8");
        assert_eq!(typed(&mut typing, "한\x7f\r", false), ("한\x7f\r".into(), "한\x08 \x08\r\n".into()));
        assert_eq!(typed(&mut typing, "\x1b[A", false), ("\x1b[A".into(), "".into()));
        assert_eq!(typing.take(), b"");
        // 글자가 아닌 바이트도 그대로 보냅니다.
        assert_eq!(typing.input(&[1, 255, 2], false).0, [1, 255, 2]);
    }

    #[test]
    fn enter_becomes_the_chosen_line_end() {
        assert_eq!(end_lines(b"a\rb\r\nc\n\r", b"\r\0"), b"a\r\0b\r\0c\n\r\0");
    }
}
