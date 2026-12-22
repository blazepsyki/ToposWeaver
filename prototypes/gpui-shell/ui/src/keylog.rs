//! 시험 서버가 기록한 키를 읽어 원격 화면 위에 보여 줍니다(--key-log 파일).
//! 시제품이 보낸 키가 아니라 서버가 받은 키입니다.

use gpui::{App, Global};
use std::collections::{HashMap, VecDeque};
use std::io::{Read as _, Seek as _};
use std::path::PathBuf;

const RECENT: usize = 8;

#[derive(Default)]
pub struct Feed {
    pub down: u32,
    pub up: u32,
    pub recent: VecDeque<String>,
}

#[derive(Default)]
pub struct KeyLog(pub HashMap<String, Feed>);
impl Global for KeyLog {}

fn name(code: &str, ext: bool) -> String {
    let n = match (code, ext) {
        ("0x72", _) | ("0xff31", _) => "한/영",
        ("0x71", _) | ("0xff34", _) => "한자",
        ("0x38", true) => "한/영(오른쪽 Alt)",
        ("0x1d", true) => "한자(오른쪽 Ctrl)",
        ("0x38", false) | ("0xffe9", _) => "왼쪽 Alt",
        ("0x1d", false) | ("0xffe3", _) => "왼쪽 Ctrl",
        ("0x2a", _) | ("0xffe1", _) => "왼쪽 Shift",
        ("0x1c", _) | ("0xff0d", _) => "Enter",
        ("0x39", _) | ("0x0020", _) => "Space",
        _ => return format!("키 {code}"),
    };
    format!("{n}  {code}")
}

impl KeyLog {
    fn line(&mut self, line: &str) -> bool {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { return false };
        if v["ev"] != "key" {
            return false;
        }
        let f = self.0.entry(v["proto"].as_str().unwrap_or_default().into()).or_default();
        let down = v["down"] == true;
        *(if down { &mut f.down } else { &mut f.up }) += 1;
        let key = name(v["code"].as_str().unwrap_or_default(), v["ext"] == true);
        f.recent.push_back(format!("{}  {key}", if down { "누름" } else { "뗌   " }));
        if f.recent.len() > RECENT {
            f.recent.pop_front();
        }
        true
    }
}

pub fn watch(path: PathBuf, cx: &mut App) {
    cx.set_global(KeyLog::default());
    cx.spawn(async move |cx| {
        let (mut at, mut rest) = (0u64, Vec::new());
        loop {
            cx.background_executor().timer(std::time::Duration::from_millis(50)).await;
            let Ok(mut f) = std::fs::File::open(&path) else { continue };
            if f.seek(std::io::SeekFrom::Start(at)).is_err() {
                continue;
            }
            at += f.read_to_end(&mut rest).unwrap_or(0) as u64;
            // 쓰는 중인 마지막 줄은 다음에 읽습니다.
            let Some(end) = rest.iter().rposition(|b| *b == b'\n') else { continue };
            let done: Vec<u8> = rest.drain(..=end).collect();
            cx.update(|cx| {
                let log = cx.global_mut::<KeyLog>();
                let changed = String::from_utf8_lossy(&done).lines().filter(|l| log.line(l)).count() > 0;
                if changed {
                    cx.refresh_windows();
                }
            });
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_and_names() {
        let mut k = KeyLog::default();
        assert!(k.line(r#"{"t":1,"proto":"rdp","ev":"key","code":"0x38","ext":true,"down":true}"#));
        assert!(k.line(r#"{"t":2,"proto":"rdp","ev":"key","code":"0x38","ext":true,"down":false}"#));
        assert!(!k.line(r#"{"t":3,"proto":"rdp","ev":"connect"}"#));
        let f = &k.0["rdp"];
        assert_eq!((f.down, f.up), (1, 1));
        assert!(f.recent[0].contains("한/영") && f.recent[0].starts_with("누름") && f.recent[1].starts_with("뗌"));
    }
}
