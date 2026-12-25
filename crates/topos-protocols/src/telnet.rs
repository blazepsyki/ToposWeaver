// SPDX-License-Identifier: MIT OR Apache-2.0

//! Telnet 연결입니다. 협상은 RFC 854·855·1073·1091을 따릅니다.
//!
//! Telnet이 아닌 서비스에 접속해도 쓸 수 있도록, 서버가 협상을 시작하기 전에는 이쪽에서 먼저 시작하지 않습니다.

use std::sync::{Mutex, MutexGuard, PoisonError};

use futures::stream::BoxStream;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{mpsc, watch};
use topos_core::connection::{ConnectionEvent, ConnectionInput};
use topos_core::settings::SettingsData;
use topos_core::typing::{LocalTyping, end_lines};

use crate::Hooks;
use crate::task::{self, CONNECT_LIMIT, Events};

const IAC: u8 = 255;
const DONT: u8 = 254;
const DO: u8 = 253;
const WONT: u8 = 252;
const WILL: u8 = 251;
const SB: u8 = 250;
const BREAK: u8 = 243;
const SE: u8 = 240;

const BINARY: u8 = 0;
const ECHO: u8 = 1;
/// 이 옵션을 켜지 않은 서버는 한 줄씩 받습니다.
const SUPPRESS_GO_AHEAD: u8 = 3;
const TERMINAL_TYPE: u8 = 24;
const NAWS: u8 = 31;

/// 하위 협상으로 받는 내용은 짧습니다. 이보다 길면 나머지를 버립니다.
const SUB_LIMIT: usize = 256;

/// 받은 바이트에서 명령을 가려내는 상태입니다. 명령이 여러 번에 나뉘어 와도 됩니다.
#[derive(Clone, Copy, Default)]
enum Parser {
    #[default]
    Text,
    /// CR 다음입니다. 뒤에 오는 NUL은 글이 아닙니다.
    Return,
    /// IAC 다음입니다.
    Command,
    /// WILL, WONT, DO, DONT 다음입니다.
    Option(u8),
    /// SB와 SE 사이입니다.
    Sub,
    /// SB와 SE 사이의 IAC 다음입니다.
    SubCommand,
}

#[derive(Clone, Copy, PartialEq)]
enum Side {
    /// 이쪽이 하는 것입니다(WILL, WONT).
    Us,
    /// 서버가 하는 것입니다(DO, DONT).
    Them,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Status {
    #[default]
    Off,
    /// 켜자고 보내고 답을 기다립니다.
    Asked,
    On,
}

#[derive(Clone, Copy, PartialEq)]
enum Echo {
    /// 서버가 되돌려 보내지 않을 때만 이쪽에서 보여 줍니다.
    Auto,
    On,
    Off,
}

pub struct Options {
    terminal: String,
    /// 정하지 않았으면 협상에 따라 고릅니다.
    line_end: Option<&'static str>,
    echo: Echo,
    typing: LocalTyping,
}

impl Options {
    pub fn new(settings: &SettingsData) -> Self {
        Self {
            terminal: settings.ssh_terminal_type.clone(),
            line_end: match settings.line_end.as_str() {
                "CR" => Some("\r"),
                "LF" => Some("\n"),
                "CRLF" => Some("\r\n"),
                _ => None,
            },
            echo: match settings.local_echo.as_str() {
                "On" => Echo::On,
                "Off" => Echo::Off,
                _ => Echo::Auto,
            },
            typing: LocalTyping::new(&settings.terminal_encoding),
        }
    }
}

struct Telnet {
    options: Options,
    parser: Parser,
    sub: Vec<u8>,
    /// 서버가 협상을 시작했는지입니다.
    talking: bool,
    us: [Status; 32],
    them: [Status; 32],
    size: (u16, u16),
}

fn supported(side: Side, option: u8) -> bool {
    match side {
        Side::Us => matches!(option, BINARY | SUPPRESS_GO_AHEAD | TERMINAL_TYPE | NAWS),
        Side::Them => matches!(option, BINARY | ECHO | SUPPRESS_GO_AHEAD),
    }
}

/// 값 255는 명령의 시작과 구분하도록 두 번 씁니다.
fn escape(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    for &byte in bytes {
        out.push(byte);
        if byte == IAC {
            out.push(IAC);
        }
    }
    out
}

impl Telnet {
    fn new(options: Options) -> Self {
        Self {
            options,
            parser: Parser::default(),
            sub: Vec::new(),
            talking: false,
            us: Default::default(),
            them: Default::default(),
            size: (80, 24),
        }
    }

    fn on(&self, side: Side, option: u8) -> bool {
        let statuses = if side == Side::Us { &self.us } else { &self.them };
        statuses[usize::from(option)] == Status::On
    }

    /// 받은 글과 서버에 보낼 답을 반환합니다.
    fn receive(&mut self, bytes: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let (mut text, mut reply) = (Vec::with_capacity(bytes.len()), Vec::new());
        for &byte in bytes {
            self.parser = match (self.parser, byte) {
                (Parser::Text | Parser::Return, IAC) => Parser::Command,
                (Parser::Return, 0) if !self.on(Side::Them, BINARY) => Parser::Text,
                (Parser::Text | Parser::Return, _) | (Parser::Command, IAC) => {
                    text.push(byte);
                    if byte == b'\r' { Parser::Return } else { Parser::Text }
                }
                (Parser::Command, SB) => {
                    self.sub.clear();
                    Parser::Sub
                }
                (Parser::Command, WILL..=DONT) => Parser::Option(byte),
                (Parser::Command, _) => Parser::Text,
                (Parser::Option(verb), option) => {
                    self.negotiate(verb, option, &mut reply);
                    Parser::Text
                }
                (Parser::SubCommand, SE) => {
                    self.answer(&mut reply);
                    Parser::Text
                }
                (Parser::Sub, IAC) => Parser::SubCommand,
                (Parser::Sub | Parser::SubCommand, _) => {
                    if self.sub.len() < SUB_LIMIT {
                        self.sub.push(byte);
                    }
                    Parser::Sub
                }
            };
        }
        (text, reply)
    }

    fn negotiate(&mut self, verb: u8, option: u8, reply: &mut Vec<u8>) {
        if !std::mem::replace(&mut self.talking, true) {
            for (side, option) in
                [(Side::Us, TERMINAL_TYPE), (Side::Us, NAWS), (Side::Them, ECHO), (Side::Them, SUPPRESS_GO_AHEAD)]
            {
                self.set(side, option, Status::Asked);
                reply.extend([IAC, if side == Side::Us { WILL } else { DO }, option]);
            }
        }
        let (side, wanted) = match verb {
            DO => (Side::Us, true),
            DONT => (Side::Us, false),
            WILL => (Side::Them, true),
            _ => (Side::Them, false),
        };
        let (yes, no) = if side == Side::Us { (WILL, WONT) } else { (DO, DONT) };
        if !supported(side, option) {
            // 끄라는 요청에 답하면 서로 끝없이 주고받을 수 있습니다.
            if wanted {
                reply.extend([IAC, no, option]);
            }
            return;
        }
        let status = if side == Side::Us { &self.us } else { &self.them }[usize::from(option)];
        match (wanted, status) {
            (true, Status::On) | (false, Status::Off) => return,
            (true, Status::Off) => reply.extend([IAC, yes, option]),
            (false, Status::On) => reply.extend([IAC, no, option]),
            (_, Status::Asked) => {}
        }
        self.set(side, option, if wanted { Status::On } else { Status::Off });
        if (side, option, wanted) == (Side::Us, NAWS, true) {
            reply.extend(self.window_size());
        }
        // 이제 한 글자씩 보냅니다. 입력하던 줄이 남아 있으면 먼저 보냅니다.
        if (side, option, wanted) == (Side::Them, SUPPRESS_GO_AHEAD, true) {
            let line = self.options.typing.take();
            reply.extend(escape(&line));
        }
    }

    fn set(&mut self, side: Side, option: u8, status: Status) {
        let statuses = if side == Side::Us { &mut self.us } else { &mut self.them };
        statuses[usize::from(option)] = status;
    }

    /// 하위 협상에 답합니다. 터미널 종류를 묻는 것만 처리합니다.
    fn answer(&self, reply: &mut Vec<u8>) {
        const IS: u8 = 0;
        const SEND: u8 = 1;
        if self.sub == [TERMINAL_TYPE, SEND] && self.on(Side::Us, TERMINAL_TYPE) {
            reply.extend([IAC, SB, TERMINAL_TYPE, IS]);
            reply.extend(self.options.terminal.bytes().filter(u8::is_ascii_graphic));
            reply.extend([IAC, SE]);
        }
    }

    fn window_size(&self) -> Vec<u8> {
        let (cols, rows) = self.size;
        let size = escape(&[cols.to_be_bytes(), rows.to_be_bytes()].concat());
        [&[IAC, SB, NAWS], &size[..], &[IAC, SE]].concat()
    }

    /// 화면 크기를 받기로 한 서버에만 보냅니다.
    fn resize(&mut self, cols: u16, rows: u16) -> Vec<u8> {
        self.size = (cols, rows);
        if self.on(Side::Us, NAWS) { self.window_size() } else { Vec::new() }
    }

    /// 입력한 것을 서버로 보낼 것과 화면에 보여 줄 것으로 바꿉니다.
    fn send(&mut self, bytes: Vec<u8>) -> (Vec<u8>, Vec<u8>) {
        let echo = match self.options.echo {
            Echo::Auto => !self.on(Side::Them, ECHO),
            choice => choice == Echo::On,
        };
        // 협상 없이 글자를 되돌려 보내는 장비는 한 글자씩 받습니다. 이때는 echo를 끄고 씁니다.
        let edit = !self.on(Side::Them, SUPPRESS_GO_AHEAD) && self.options.echo != Echo::Off;
        let (bytes, shown) = if echo || edit { self.options.typing.input(&bytes, edit) } else { (bytes, Vec::new()) };
        let binary = self.on(Side::Us, BINARY);
        let end = match self.options.line_end {
            // LF가 뒤따르지 않는 CR은 NUL을 붙여 구분합니다.
            Some("\r") if !binary => "\r\0",
            Some(end) => end,
            None if binary => "\r",
            None => "\r\n",
        };
        (escape(&end_lines(&bytes, end.as_bytes())), if echo { shown } else { Vec::new() })
    }
}

pub fn connect_and_subscribe(host: String, port: u16, options: Options, hooks: Hooks) -> BoxStream<'static, ConnectionEvent> {
    task::events(move |events| run(host, port, options, hooks, events))
}

async fn run(host: String, port: u16, options: Options, hooks: Hooks, events: Events) -> Result<(), String> {
    let (asking, paused) = watch::channel(false);
    let connect = hooks.route.open(&host, port, &hooks.trust, &hooks.prompts, &asking);
    let stream = task::within_unless(CONNECT_LIMIT, paused, connect).await?;
    let (mut reader, mut writer) = tokio::io::split(stream);
    let (tx, mut input) = mpsc::unbounded_channel();
    let _ = events.send(ConnectionEvent::Connected(tx)).await;
    let lost = |e: std::io::Error| format!("Telnet 연결이 끊겼습니다: {e}");

    let telnet = Mutex::new(Telnet::new(options));
    let telnet = || -> MutexGuard<'_, Telnet> { telnet.lock().unwrap_or_else(PoisonError::into_inner) };
    let (replies, mut waiting) = mpsc::channel::<Vec<u8>>(256);
    // 서버가 읽지 않아 보내기가 막혀도 받기는 계속해야 서로 기다리지 않습니다.
    let receive = async {
        let mut buf = [0u8; 8192];
        loop {
            let n = reader.read(&mut buf).await.map_err(lost)?;
            if n == 0 {
                return Ok(());
            }
            let (text, reply) = telnet().receive(&buf[..n]);
            if !reply.is_empty() && replies.try_send(reply).is_err() {
                return Err("서버가 협상을 되풀이하면서 답을 읽지 않아 연결을 끊었습니다.".into());
            }
            if !text.is_empty() {
                let _ = events.send(ConnectionEvent::Data(text)).await;
            }
        }
    };
    let send = async {
        loop {
            let input = tokio::select! {
                biased;
                Some(reply) = waiting.recv() => {
                    writer.write_all(&reply).await.map_err(lost)?;
                    continue;
                }
                input = input.recv() => input,
            };
            let bytes = match input {
                Some(ConnectionInput::Data(data)) => {
                    let (bytes, shown) = telnet().send(data);
                    if !shown.is_empty() {
                        let _ = events.send(ConnectionEvent::Data(shown)).await;
                    }
                    bytes
                }
                Some(ConnectionInput::Resize { cols, rows }) => telnet().resize(cols, rows),
                Some(ConnectionInput::Break) => vec![IAC, BREAK],
                Some(ConnectionInput::Shutdown) | None => return Ok(()),
                Some(
                    ConnectionInput::RemoteInput(_)
                    | ConnectionInput::SetLine(..)
                    | ConnectionInput::SyncKeyboardIndicators(_)
                    | ConnectionInput::Clipboard(_)
                    | ConnectionInput::ReleaseAllModifiers,
                ) => continue,
            };
            writer.write_all(&bytes).await.map_err(lost)?;
        }
    };
    tokio::select! {
        result = receive => result,
        result = send => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn telnet(line_end: &str, local_echo: &str) -> Telnet {
        let settings = SettingsData {
            line_end: line_end.into(),
            local_echo: local_echo.into(),
            ssh_terminal_type: "vt100".into(),
            ..Default::default()
        };
        Telnet::new(Options::new(&settings))
    }

    #[test]
    fn commands_are_removed_and_text_is_kept_wherever_it_is_split() {
        let bytes = b"\xff\xfd\x18one\r\n\xff\xfa\x18\x01\xff\xff\xff\xf0two\r\0\xff\xff\n\xff\xf1\xed\x95\x9c";
        let expected = b"one\r\ntwo\r\xff\n\xed\x95\x9c";
        for at in 0..=bytes.len() {
            let mut telnet = telnet("Auto", "Auto");
            let mut text = telnet.receive(&bytes[..at]).0;
            text.extend(telnet.receive(&bytes[at..]).0);
            assert_eq!(text, expected, "{at}에서 나눔");
        }
    }

    #[test]
    fn negotiation_starts_only_after_the_server_does() {
        let mut telnet = telnet("Auto", "Auto");
        assert_eq!(telnet.resize(255, 24), b"");
        assert_eq!(telnet.receive(b"220 mail ready\r\n").1, b"");
        // 서버가 시작하면 이쪽에서 할 수 있는 것도 함께 알립니다. 지원하지 않는 것은 거절합니다.
        let offers = [IAC, WILL, 24, IAC, WILL, 31, IAC, DO, 1, IAC, DO, 3];
        assert_eq!(telnet.receive(&[IAC, DO, 39]).1, [&offers[..], &[IAC, WONT, 39]].concat());
        // 이쪽이 물은 것에 대한 답에는 다시 답하지 않습니다.
        assert_eq!(telnet.receive(&[IAC, WILL, ECHO, IAC, WILL, 3, IAC, DO, 24]).1, b"");
        assert_eq!(telnet.receive(&[IAC, DO, NAWS]).1, [255, 250, 31, 0, 255, 255, 0, 24, 255, 240]);
        assert_eq!(telnet.resize(80, 25), [255, 250, 31, 0, 80, 0, 25, 255, 240]);
        let name = [&[IAC, SB, 24, 0][..], b"vt100", &[IAC, SE]].concat();
        assert_eq!(telnet.receive(&[IAC, SB, 24, 1, IAC, SE]).1, name);
        // 같은 요청을 되풀이해도 한 번만 답합니다.
        assert_eq!(telnet.receive(&[IAC, DO, BINARY, IAC, DO, BINARY]).1, [IAC, WILL, BINARY]);
        assert_eq!(telnet.receive(&[IAC, DONT, NAWS, IAC, DONT, NAWS]).1, [IAC, WONT, NAWS]);
        assert_eq!(telnet.receive(&[IAC, DONT, 39, IAC, WONT, 39]).1, b"");
        assert_eq!(telnet.resize(80, 24), b"");
    }

    #[test]
    fn lines_are_edited_here_until_the_server_takes_over() {
        let mut telnet = telnet("Auto", "Auto");
        let typed = |telnet: &mut Telnet, text: &str| {
            let (send, shown) = telnet.send(text.into());
            (String::from_utf8(send).unwrap(), String::from_utf8(shown).unwrap())
        };
        assert_eq!(typed(&mut telnet, "helo"), ("".into(), "helo".into()));
        assert_eq!(typed(&mut telnet, "\r"), ("helo\r\n".into(), "\r\n".into()));
        // 비밀번호를 물을 때 서버는 echo만 맡아 보여 주지 않습니다.
        telnet.receive(&[IAC, WILL, ECHO]);
        assert_eq!(typed(&mut telnet, "pw"), ("".into(), "".into()));
        assert!(telnet.receive(&[IAC, WILL, SUPPRESS_GO_AHEAD]).1.ends_with(b"pw"));
        assert_eq!(typed(&mut telnet, "x\x1b[A\x7f"), ("x\x1b[A\x7f".into(), "".into()));
        telnet.receive(&[IAC, WONT, ECHO]);
        assert_eq!(typed(&mut telnet, "y"), ("y".into(), "y".into()));
    }

    #[test]
    fn line_ends_and_echo_follow_the_settings() {
        for (line_end, plain, binary) in
            [("Auto", "\r\n", "\r"), ("CR", "\r\0", "\r"), ("LF", "\n", "\n"), ("CRLF", "\r\n", "\r\n")]
        {
            let mut telnet = telnet(line_end, "Off");
            assert_eq!(telnet.send(b"\r".into()), (plain.into(), vec![]), "{line_end}");
            telnet.receive(&[IAC, DO, BINARY]);
            assert_eq!(telnet.send(b"\r".into()), (binary.into(), vec![]), "{line_end}");
        }
        // 끄면 협상하지 않는 장비에도 한 글자씩 보냅니다.
        assert_eq!(telnet("Auto", "Off").send(b"a".into()), (b"a".into(), vec![]));
        let mut always = telnet("Auto", "On");
        always.receive(&[IAC, WILL, ECHO, IAC, WILL, SUPPRESS_GO_AHEAD]);
        assert_eq!(always.send(b"a\xff".into()).0, [b'a', IAC, IAC]);
        assert_eq!(always.send(b"b".into()), (b"b".into(), b"b".into()));
    }
}
