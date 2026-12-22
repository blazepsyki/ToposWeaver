//! 로컬 터미널: portable-pty + alacritty_terminal.

use crate::{Input, Session, Status};
use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::Processor;
use anyhow::Context as _;
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

pub use alacritty_terminal::term::cell::Flags;
pub use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb};

#[derive(Clone, Copy)]
pub struct Size {
    pub cols: usize,
    pub rows: usize,
}
impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

/// 터미널이 스스로 보내는 응답(커서 위치 보고 등)을 PTY로 돌려보냅니다.
pub struct Listener(mpsc::UnboundedSender<Input>);
impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        if let Event::PtyWrite(s) = event {
            let _ = self.0.send(Input::Bytes(s.into_bytes()));
        }
    }
}

pub struct TermState {
    pub term: Mutex<Term<Listener>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CellView {
    pub c: char,
    pub zerowidth: Vec<char>,
    pub fg: Color,
    pub bg: Color,
    pub flags: Flags,
}

/// 한 화면의 사본. UI는 이것만 보고 그립니다.
pub struct Snapshot {
    pub cols: usize,
    pub rows: Vec<Vec<CellView>>,
    /// (행, 열). 스크롤해서 보이지 않으면 None.
    pub cursor: Option<(usize, usize)>,
    pub app_cursor: bool,
}

impl TermState {
    pub(crate) fn new(cols: usize, rows: usize, tx: mpsc::UnboundedSender<Input>) -> Self {
        let cfg = Config { scrolling_history: 10_000, ..Default::default() };
        Self { term: Mutex::new(Term::new(cfg, &Size { cols, rows }, Listener(tx))) }
    }

    pub fn snapshot(&self) -> Snapshot {
        let term = self.term.lock().unwrap();
        let (cols, lines) = (term.columns(), term.screen_lines());
        let content = term.renderable_content();
        let off = content.display_offset as i32;
        let mode = content.mode;
        let cur = content.cursor.point;
        let mut rows: Vec<Vec<CellView>> = (0..lines).map(|_| Vec::with_capacity(cols)).collect();
        for cell in content.display_iter {
            let r = (cell.point.line.0 + off) as usize;
            if let Some(row) = rows.get_mut(r) {
                row.push(CellView {
                    c: cell.c,
                    zerowidth: cell.zerowidth().map(|z| z.to_vec()).unwrap_or_default(),
                    fg: cell.fg,
                    bg: cell.bg,
                    flags: cell.flags,
                });
            }
        }
        let r = cur.line.0 + off;
        let shown = mode.contains(TermMode::SHOW_CURSOR) && r >= 0 && (r as usize) < lines;
        Snapshot {
            cols,
            rows,
            cursor: shown.then_some((r as usize, cur.column.0)),
            app_cursor: mode.contains(TermMode::APP_CURSOR),
        }
    }

    pub fn scroll(&self, lines: i32) {
        self.term.lock().unwrap().scroll_display(Scroll::Delta(lines));
    }

    /// 화면에 보이는 글자(시험용).
    pub fn text(&self) -> String {
        self.snapshot()
            .rows
            .iter()
            .map(|r| {
                let s: String = r.iter().filter(|c| !c.flags.contains(Flags::WIDE_CHAR_SPACER)).map(|c| c.c).collect();
                s.trim_end().to_string()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

pub(crate) fn run(s: &Arc<Session>, program: &str, args: &[String], mut rx: mpsc::UnboundedReceiver<Input>) -> anyhow::Result<()> {
    let state = s.term.clone().context("터미널 상태 없음")?;
    let pair = native_pty_system().openpty(PtySize { rows: 24, cols: 80, pixel_width: 0, pixel_height: 0 })?;
    let mut cmd = CommandBuilder::new(program);
    cmd.args(args);
    if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        cmd.cwd(home);
    }
    let mut child = pair.slave.spawn_command(cmd)?;
    drop(pair.slave);
    let mut killer = child.clone_killer();
    let mut reader = pair.master.try_clone_reader()?;
    let mut writer = pair.master.take_writer()?;
    s.set_status(Status::Connected);

    let out = s.clone();
    let term = state.clone();
    std::thread::spawn(move || {
        let mut parser: Processor = Processor::new();
        let mut buf = vec![0u8; 64 * 1024];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 {
                break;
            }
            // 잠금을 오래 잡지 않도록 나눠 처리합니다.
            for part in buf[..n].chunks(8 * 1024) {
                parser.advance(&mut *term.term.lock().unwrap(), part);
            }
            out.count(n);
            out.notify();
        }
    });
    let closer = s.clone();
    std::thread::spawn(move || {
        let _ = child.wait();
        closer.send(Input::Close);
    });

    while let Some(input) = rx.blocking_recv() {
        match input {
            Input::Bytes(b) => {
                writer.write_all(&b)?;
                writer.flush()?;
            }
            Input::Resize { cols, rows } if cols > 1 && rows > 0 => {
                state.term.lock().unwrap().resize(Size { cols: cols as usize, rows: rows as usize });
                pair.master.resize(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 })?;
                s.notify();
            }
            Input::Close => break,
            _ => {}
        }
    }
    let _ = killer.kill();
    Ok(())
}
