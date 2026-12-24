// SPDX-License-Identifier: MIT OR Apache-2.0

//! 터미널 출력을 글 파일로 남깁니다. 디스크가 느려도 화면이 멈추지 않도록 다른 스레드에서 씁니다.

use std::fs::{File, OpenOptions};
use std::io::{Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use topos_terminal::{Terminal, Transcript};

use crate::files;

/// 아직 화면에 있어 바뀔 수 있는 글을 이 간격으로 파일에 반영합니다.
const REFRESH: Duration = Duration::from_secs(1);

enum Message {
    Output(Vec<u8>),
    Resize(usize, usize),
}

pub struct Recorder {
    path: PathBuf,
    sender: Option<Sender<Message>>,
    failure: Arc<Mutex<Option<String>>>,
    thread: Option<JoinHandle<()>>,
}

/// 기록을 저장하는 폴더입니다.
pub fn folder() -> PathBuf {
    files::data_dir().join("recordings")
}

/// 파일 이름에 쓸 수 없는 글자를 바꿉니다.
fn file_name(name: &str) -> String {
    let name: String = name.chars().map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c }).take(60).collect();
    let name = name.trim().trim_end_matches('.');
    if name.is_empty() { "session".to_owned() } else { name.to_owned() }
}

fn create(folder: &Path, name: &str) -> std::io::Result<(PathBuf, File)> {
    std::fs::create_dir_all(folder)?;
    let base = format!("{}_{}", file_name(name), jiff::ZonedDateTime::now().strftime("%Y%m%d_%H%M%S"));
    let mut number = 1;
    loop {
        let path = folder.join(if number == 1 { format!("{base}.log") } else { format!("{base}_{number}.log") });
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && number < 1000 => number += 1,
            Err(e) => return Err(e),
        }
    }
}

struct Writer {
    file: File,
    /// 더 바뀌지 않는 글의 끝입니다. 그 뒤에 지금 화면의 글을 덮어씁니다.
    settled: u64,
}

impl Writer {
    fn put(&mut self, text: &str) -> std::io::Result<u64> {
        self.file.seek(SeekFrom::Start(self.settled))?;
        let bytes = text.replace('\n', "\r\n").into_bytes();
        self.file.write_all(&bytes)?;
        Ok(self.settled + bytes.len() as u64)
    }

    fn settle(&mut self, text: &str) -> std::io::Result<()> {
        if !text.is_empty() {
            self.settled = self.put(text)?;
        }
        Ok(())
    }

    fn show(&mut self, tail: &str) -> std::io::Result<()> {
        let end = self.put(tail)?;
        self.file.set_len(end)
    }
}

fn write(mut out: Writer, mut transcript: Transcript, messages: Receiver<Message>) -> std::io::Result<()> {
    out.settle(&transcript.advance(b""))?;
    let mut due = Some(Instant::now());
    loop {
        let wait = due.map_or(Duration::from_secs(3600), |at| at.saturating_duration_since(Instant::now()));
        match messages.recv_timeout(wait) {
            Ok(Message::Output(bytes)) => {
                out.settle(&transcript.advance(&bytes))?;
                due.get_or_insert_with(|| Instant::now() + REFRESH);
            }
            Ok(Message::Resize(rows, cols)) => transcript.resize(rows, cols),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return out.show(&transcript.finish()),
        }
        if due.is_some_and(|at| at <= Instant::now()) {
            due = None;
            out.show(&transcript.tail().unwrap_or_default())?;
        }
    }
}

impl Recorder {
    /// 터미널에 이미 있는 글부터 기록합니다.
    pub fn start(folder: &Path, name: &str, terminal: &Terminal) -> Result<Self, String> {
        let error = |e: std::io::Error| format!("기록 파일을 만들지 못했습니다. {e}");
        let (path, file) = create(folder, name).map_err(error)?;
        let (sender, messages) = channel();
        let failure = Arc::new(Mutex::new(None));
        let (transcript, reported) = (Transcript::new(terminal), failure.clone());
        let thread = std::thread::Builder::new()
            .name("terminal-record".into())
            .spawn(move || {
                if let Err(e) = write(Writer { file, settled: 0 }, transcript, messages) {
                    *reported.lock().unwrap() = Some(format!("출력을 더 기록하지 못했습니다. {e}"));
                }
            })
            .map_err(error)?;
        Ok(Self { path, sender: Some(sender), failure, thread: Some(thread) })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn output(&self, bytes: &[u8]) {
        self.send(Message::Output(bytes.to_vec()));
    }

    pub fn resize(&self, rows: usize, cols: usize) {
        self.send(Message::Resize(rows, cols));
    }

    fn send(&self, message: Message) {
        if let Some(sender) = &self.sender {
            let _ = sender.send(message);
        }
    }

    /// 쓰지 못해 멈췄으면 이유입니다.
    pub fn failure(&self) -> Option<String> {
        self.failure.lock().unwrap().clone()
    }
}

impl Drop for Recorder {
    /// 남은 글까지 쓰고 끝냅니다.
    fn drop(&mut self) {
        self.sender = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_from_the_start_and_keeps_the_screen_up_to_date() {
        let folder = std::env::temp_dir().join(format!("topos_record_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let mut terminal = Terminal::new(2, 20);
        let _ = terminal.advance("하나\r\n둘\r\n셋\r\n$ ".as_bytes());
        let recorder = Recorder::start(&folder, r"집/서버:1", &terminal).unwrap();
        let path = recorder.path().to_owned();
        assert!(path.file_name().unwrap().to_str().unwrap().starts_with("집_서버_1_20"), "{path:?}");
        let read = || std::fs::read_to_string(&path).unwrap();
        let wait = |text: &str| {
            let start = Instant::now();
            while read() != text {
                assert!(start.elapsed() < Duration::from_secs(10), "{:?}", read());
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        // 끝내기 전에도 지금 화면까지 파일에 있습니다.
        wait("하나\r\n둘\r\n셋\r\n$\r\n");
        recorder.output(b"abc");
        wait("하나\r\n둘\r\n셋\r\n$ abc\r\n");
        // 화면의 글이 줄어들면 파일도 줄어듭니다.
        recorder.output(b"\x08\x08\x08\x1b[Kx\r\n");
        recorder.resize(5, 40);
        recorder.output("끝".as_bytes());
        drop(recorder);
        assert_eq!(read(), "하나\r\n둘\r\n셋\r\n$ x\r\n끝\r\n");

        // 같은 시각에 시작해도 앞의 기록을 덮어쓰지 않습니다.
        let again = [(); 2].map(|()| Recorder::start(&folder, "..", &terminal).unwrap().path().to_owned());
        assert!(again[0] != again[1] && again.iter().all(|p| p.parent() == Some(&folder)));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn reports_why_it_could_not_start() {
        let file = std::env::temp_dir().join(format!("topos_record_file_{}", std::process::id()));
        std::fs::write(&file, "").unwrap();
        assert!(Recorder::start(&file, "a", &Terminal::new(1, 1)).is_err());
        std::fs::remove_file(&file).unwrap();
    }
}
