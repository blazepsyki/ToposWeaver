// SPDX-License-Identifier: MIT OR Apache-2.0

use futures::stream::BoxStream;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{mpsc, watch};
use topos_core::connection::{ConnectionEvent, ConnectionInput};

use crate::Hooks;
use crate::task::{self, CONNECT_LIMIT, Events};

const IAC: u8 = 255;
const SB: u8 = 250;
const SE: u8 = 240;
const NAWS: u8 = 31;

/// 받은 바이트에서 Telnet 명령을 빼고 글만 남깁니다. 명령이 여러 번에 나뉘어 와도 됩니다.
///
/// 협상에는 아직 답하지 않습니다.
#[derive(Clone, Copy, Default)]
enum Parser {
    #[default]
    Text,
    /// IAC 다음입니다.
    Command,
    /// WILL, WONT, DO, DONT 다음입니다.
    Option,
    /// SB와 SE 사이입니다.
    Sub,
    /// SB와 SE 사이의 IAC 다음입니다.
    SubCommand,
}

impl Parser {
    fn text(&mut self, bytes: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(bytes.len());
        for &byte in bytes {
            *self = match (*self, byte) {
                (Self::Text, IAC) => Self::Command,
                (Self::Text, _) | (Self::Command, IAC) => {
                    out.push(byte);
                    Self::Text
                }
                (Self::Command, SB) => Self::Sub,
                (Self::Command, 251..=254) => Self::Option,
                (Self::Command | Self::Option, _) | (Self::SubCommand, SE) => Self::Text,
                (Self::Sub, IAC) => Self::SubCommand,
                (Self::Sub | Self::SubCommand, _) => Self::Sub,
            };
        }
        out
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

fn window_size(cols: u16, rows: u16) -> Vec<u8> {
    let size = escape(&[cols.to_be_bytes(), rows.to_be_bytes()].concat());
    [&[IAC, SB, NAWS], &size[..], &[IAC, SE]].concat()
}

pub fn connect_and_subscribe(host: String, port: u16, hooks: Hooks) -> BoxStream<'static, ConnectionEvent> {
    task::events(move |events| run(host, port, hooks, events))
}

async fn run(host: String, port: u16, hooks: Hooks, events: Events) -> Result<(), String> {
    let (asking, paused) = watch::channel(false);
    let connect = hooks.route.open(&host, port, &hooks.trust, &hooks.prompts, &asking);
    let stream = task::within_unless(CONNECT_LIMIT, paused, connect).await?;
    let (mut reader, mut writer) = tokio::io::split(stream);
    let (tx, mut input) = mpsc::unbounded_channel();
    let _ = events.send(ConnectionEvent::Connected(tx)).await;

    // 서버가 읽지 않아 보내기가 막혀도 받기는 계속해야 서로 기다리지 않습니다.
    let receive = async {
        let mut parser = Parser::default();
        let mut buf = [0u8; 8192];
        loop {
            match reader.read(&mut buf).await.map_err(|e| format!("Telnet 연결이 끊겼습니다: {e}"))? {
                0 => return Ok(()),
                n => {
                    let text = parser.text(&buf[..n]);
                    if !text.is_empty() {
                        let _ = events.send(ConnectionEvent::Data(text)).await;
                    }
                }
            }
        }
    };
    let send = async {
        while let Some(input) = input.recv().await {
            let bytes = match input {
                ConnectionInput::Data(data) => escape(&data),
                ConnectionInput::Resize { cols, rows } => window_size(cols, rows),
                ConnectionInput::Shutdown => break,
                ConnectionInput::RemoteInput(_)
                | ConnectionInput::SyncKeyboardIndicators(_)
                | ConnectionInput::Clipboard(_)
                | ConnectionInput::ReleaseAllModifiers => continue,
            };
            writer.write_all(&bytes).await.map_err(|e| format!("Telnet 연결이 끊겼습니다: {e}"))?;
        }
        Ok(())
    };
    tokio::select! {
        result = receive => result,
        result = send => result,
    }
}

#[cfg(test)]
mod tests {
    use super::{Parser, window_size};

    #[test]
    fn commands_are_removed_and_text_is_kept_wherever_it_is_split() {
        let bytes = b"\xff\xfd\x18one\r\n\xff\xfa\x18\x01\xff\xff\xff\xf0two\xff\xff\n\xff\xf1\xed\x95\x9c";
        let expected = b"one\r\ntwo\xff\n\xed\x95\x9c";
        for at in 0..=bytes.len() {
            let mut parser = Parser::default();
            let mut text = parser.text(&bytes[..at]);
            text.extend(parser.text(&bytes[at..]));
            assert_eq!(text, expected, "{at}에서 나눔");
        }
    }

    #[test]
    fn window_size_escapes_255() {
        assert_eq!(window_size(255, 24), [255, 250, 31, 0, 255, 255, 0, 24, 255, 240]);
    }
}
