//! Clipboard text, including the Extended Clipboard pseudo-encoding (UTF-8).
//! Written for ToposWeaver from the community RFB specification.
use super::messages::ClientMsg;
use crate::{limits::MAX_TEXT, VncError};
use flate2::{read::ZlibDecoder, write::ZlibEncoder, Compression};
use std::io::{Read, Write};
use std::sync::{Mutex, MutexGuard};

const TEXT: u32 = 1;
const CAPS: u32 = 1 << 24;
const REQUEST: u32 = 1 << 25;
const PEEK: u32 = 1 << 26;
const NOTIFY: u32 = 1 << 27;
const PROVIDE: u32 = 1 << 28;

/// Body of a cut text message as it is on the wire.
#[derive(Clone, PartialEq)]
pub(super) enum CutText {
    Legacy(Vec<u8>),
    /// Flags and what follows them.
    Extended(Vec<u8>),
}

/// The text can be a password, so logs only get its length.
impl std::fmt::Debug for CutText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (kind, body) = match self {
            Self::Legacy(body) => ("Legacy", body),
            Self::Extended(body) => ("Extended", body),
        };
        write!(f, "{kind}({} bytes)", body.len())
    }
}

#[derive(Default)]
pub(super) struct ClipboardState {
    inner: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// The server announced the extended format and accepts text.
    extended: bool,
    /// The last text offered to the server, sent when the server asks for it.
    offered: Option<String>,
}

/// What a message from the server leads to.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Received {
    pub(super) text: Option<String>,
    pub(super) reply: Option<CutText>,
}

fn action(flags: u32) -> CutText {
    CutText::Extended(flags.to_be_bytes().to_vec())
}

fn provide(text: &str) -> Result<CutText, VncError> {
    // Lines end with CR LF and the text ends with NUL.
    let mut data = text.replace('\n', "\r\n").into_bytes();
    data.push(0);
    let mut stream = ZlibEncoder::new((PROVIDE | TEXT).to_be_bytes().to_vec(), Compression::default());
    stream.write_all(&(data.len() as u32).to_be_bytes())?;
    stream.write_all(&data)?;
    Ok(CutText::Extended(stream.finish()?))
}

fn provided(compressed: &[u8]) -> Option<String> {
    let mut stream = ZlibDecoder::new(compressed);
    let mut size = [0; 4];
    stream.read_exact(&mut size).ok()?;
    let size = u32::from_be_bytes(size) as usize;
    if size > MAX_TEXT {
        return None;
    }
    let mut data = vec![0; size];
    stream.read_exact(&mut data).ok()?;
    let end = data.iter().position(|b| *b == 0).unwrap_or(size);
    Some(String::from_utf8_lossy(&data[..end]).replace("\r\n", "\n"))
}

/// The standard is Latin-1, but some servers send UTF-8.
fn legacy(bytes: Vec<u8>) -> String {
    match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(e) => e.into_bytes().into_iter().map(char::from).collect(),
    }
}

/// Text outside Latin-1 cannot be expressed, so it goes as UTF-8 for the servers that accept it.
fn to_legacy(text: &str) -> CutText {
    let latin: Option<Vec<u8>> = text.chars().map(|c| u8::try_from(u32::from(c)).ok()).collect();
    CutText::Legacy(latin.unwrap_or_else(|| text.as_bytes().to_vec()))
}

impl ClipboardState {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Message that offers `text` to the server.
    pub(super) fn offer(&self, text: String) -> ClientMsg {
        let text = text.replace("\r\n", "\n");
        let mut state = self.lock();
        if !state.extended {
            return ClientMsg::ClientCutText(to_legacy(&text));
        }
        state.offered = Some(text);
        ClientMsg::ClientCutText(action(NOTIFY | TEXT))
    }

    pub(super) fn receive(&self, message: CutText) -> Result<Received, VncError> {
        let body = match message {
            CutText::Legacy(bytes) => return Ok(Received { text: Some(legacy(bytes)), reply: None }),
            CutText::Extended(body) => body,
        };
        let Some((flags, rest)) = body.split_first_chunk::<4>() else {
            return Err(VncError::InvalidImageData);
        };
        let flags = u32::from_be_bytes(*flags);
        let has_text = flags & TEXT != 0;
        let mut state = self.lock();
        let mut received = Received::default();
        if flags & CAPS != 0 {
            state.extended = has_text && flags & NOTIFY != 0;
            // A maximum of 0 makes the server announce text instead of sending it unasked.
            let mut caps = (CAPS | REQUEST | PEEK | NOTIFY | PROVIDE | TEXT).to_be_bytes().to_vec();
            caps.extend_from_slice(&0_u32.to_be_bytes());
            received.reply = Some(CutText::Extended(caps));
        } else if flags & REQUEST != 0 {
            if let Some(text) = state.offered.as_deref().filter(|_| has_text) {
                received.reply = Some(provide(text)?);
            }
        } else if flags & PEEK != 0 {
            let formats = if state.offered.is_some() { TEXT } else { 0 };
            received.reply = Some(action(NOTIFY | formats));
        } else if flags & NOTIFY != 0 {
            // The server has a newer clipboard now.
            state.offered = None;
            received.reply = has_text.then(|| action(REQUEST | TEXT));
        } else if flags & PROVIDE != 0 && has_text {
            received.text = provided(rest);
        }
        Ok(received)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flags(message: &CutText) -> u32 {
        let CutText::Extended(body) = message else { panic!("not extended") };
        u32::from_be_bytes(body[..4].try_into().unwrap())
    }

    fn extended() -> ClipboardState {
        let state = ClipboardState::default();
        let caps = [(CAPS | REQUEST | NOTIFY | PROVIDE | TEXT).to_be_bytes(), [0; 4]].concat();
        let reply = state.receive(CutText::Extended(caps)).unwrap().reply.unwrap();
        assert_eq!(flags(&reply) & (CAPS | TEXT), CAPS | TEXT);
        state
    }

    #[test]
    fn text_goes_out_only_when_requested() {
        let state = extended();
        let ClientMsg::ClientCutText(offer) = state.offer("가\n나".into()) else { panic!() };
        assert_eq!(offer, action(NOTIFY | TEXT));
        assert_eq!(state.receive(action(PEEK)).unwrap().reply, Some(action(NOTIFY | TEXT)));
        let reply = state.receive(action(REQUEST | TEXT)).unwrap().reply.unwrap();
        let CutText::Extended(body) = reply else { panic!() };
        let mut plain = Vec::new();
        ZlibDecoder::new(&body[4..]).read_to_end(&mut plain).unwrap();
        assert_eq!(plain, ["\0\0\0\u{9}가\r\n나\0".as_bytes()].concat());
        assert_eq!(state.receive(CutText::Extended(body)).unwrap().text.as_deref(), Some("가\n나"));
    }

    #[test]
    fn announced_text_is_requested_and_replaces_the_offer() {
        let state = extended();
        state.offer("old".into());
        assert_eq!(state.receive(action(NOTIFY | TEXT)).unwrap().reply, Some(action(REQUEST | TEXT)));
        assert_eq!(state.receive(action(REQUEST | TEXT)).unwrap(), Received::default());
        assert_eq!(state.receive(action(NOTIFY)).unwrap(), Received::default());
        assert_eq!(state.receive(action(PEEK)).unwrap().reply, Some(action(NOTIFY)));
    }

    #[test]
    fn broken_or_huge_data_is_ignored() {
        let state = extended();
        let broken = [(PROVIDE | TEXT).to_be_bytes().as_slice(), &[1, 2, 3]].concat();
        assert_eq!(state.receive(CutText::Extended(broken)).unwrap(), Received::default());
        let huge = provide(&"x".repeat(MAX_TEXT)).unwrap();
        assert_eq!(state.receive(huge).unwrap(), Received::default());
        assert!(state.receive(CutText::Extended(vec![0; 3])).is_err());
    }

    #[test]
    fn servers_without_the_extension_get_latin1() {
        let state = ClipboardState::default();
        for (text, bytes) in [("é", &b"\xe9"[..]), ("가", "가".as_bytes())] {
            let ClientMsg::ClientCutText(sent) = state.offer(text.into()) else { panic!() };
            assert_eq!(sent, CutText::Legacy(bytes.to_vec()));
            assert_eq!(state.receive(sent).unwrap().text.as_deref(), Some(text));
        }
    }
}
