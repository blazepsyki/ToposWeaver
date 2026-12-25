// SPDX-License-Identifier: MIT OR Apache-2.0

//! 이 컴퓨터의 셸입니다.

use std::io::{Read, Write};
use std::sync::mpsc as sync;
use std::thread;
use std::time::Duration;

use futures::stream::BoxStream;
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use tokio::sync::{mpsc, oneshot};
use topos_core::connection::{ConnectionEvent, ConnectionInput};

use crate::task::{self, Events};

/// 셸이 끝난 뒤 남은 출력을 기다리는 시간과, 콘솔을 닫은 뒤 셸이 스스로 끝나기를 기다리는 시간입니다.
const GRACE: Duration = Duration::from_secs(2);

pub fn spawn_local_shell(program: String, args: Vec<String>) -> BoxStream<'static, ConnectionEvent> {
    task::events(move |events| run(program, args, events))
}

async fn run(program: String, args: Vec<String>, events: Events) -> Result<(), String> {
    let (mut shell, reader) = Shell::open(&program, &args).map_err(|e| format!("셸을 시작하지 못했습니다: {e:#}"))?;
    let (tx, mut input) = mpsc::unbounded_channel();
    let _ = events.send(ConnectionEvent::Connected(tx)).await;
    let drained = forward_output(reader, events);
    loop {
        tokio::select! {
            _ = &mut shell.exited => break,
            input = input.recv() => match input {
                Some(ConnectionInput::Data(data)) => {
                    let _ = shell.typed.send(data);
                }
                Some(ConnectionInput::Resize { cols, rows }) => shell.resize(rows, cols),
                Some(ConnectionInput::Shutdown) | None => return Ok(()),
                Some(
                    ConnectionInput::RemoteInput(_)
                    | ConnectionInput::Break
                    | ConnectionInput::SetLine(..)
                    | ConnectionInput::SyncKeyboardIndicators(_)
                    | ConnectionInput::Clipboard(_)
                    | ConnectionInput::ReleaseAllModifiers,
                ) => {}
            },
        }
    }
    // 콘솔을 닫아야 남은 출력이 나오고 읽기가 끝납니다.
    drop(shell);
    let _ = tokio::time::timeout(GRACE, drained).await;
    Ok(())
}

/// 출력을 화면으로 넘깁니다. 반환한 값은 출력이 끝나면 준비됩니다.
fn forward_output(mut reader: Box<dyn Read + Send>, events: Events) -> oneshot::Receiver<()> {
    let (done, drained) = oneshot::channel();
    thread::spawn(move || {
        let mut buf = [0u8; 8192];
        let mut wanted = true;
        // 받는 쪽이 없어져도 끝까지 읽습니다. 읽지 않으면 Windows가 콘솔을 닫다가 멈출 수 있습니다.
        while let Ok(n @ 1..) = reader.read(&mut buf) {
            wanted = wanted && events.blocking_send(ConnectionEvent::Data(buf[..n].to_vec())).is_ok();
        }
        let _ = done.send(());
    });
    drained
}

/// 실행 중인 셸입니다. 없애면 콘솔을 닫고 셸이 끝났는지 확인합니다.
struct Shell {
    /// `drop`에서만 비웁니다.
    master: Option<Box<dyn MasterPty + Send>>,
    /// 셸이 입력을 읽지 않으면 쓰기가 막히므로 별도 스레드에서 씁니다.
    typed: sync::Sender<Vec<u8>>,
    /// 셸이 끝나면 준비됩니다.
    exited: oneshot::Receiver<()>,
    gone: Option<sync::Receiver<()>>,
    killer: Box<dyn ChildKiller + Send + Sync>,
}

impl Shell {
    fn open(program: &str, args: &[String]) -> anyhow::Result<(Self, Box<dyn Read + Send>)> {
        let pair = native_pty_system().openpty(PtySize { rows: 24, cols: 80, pixel_width: 0, pixel_height: 0 })?;
        let mut command = CommandBuilder::new(program);
        command.args(args);
        let mut child = pair.slave.spawn_command(command)?;
        let killer = child.clone_killer();
        let (exit, exited) = oneshot::channel();
        let (leave, gone) = sync::channel();
        thread::spawn(move || {
            let _ = child.wait();
            let _ = leave.send(());
            let _ = exit.send(());
        });
        let (typed, keys) = sync::channel::<Vec<u8>>();
        let shell = Self { master: Some(pair.master), typed, exited, gone: Some(gone), killer };
        let master = shell.master.as_ref().unwrap();
        let reader = master.try_clone_reader()?;
        let mut writer = master.take_writer()?;
        thread::spawn(move || {
            for bytes in keys {
                if writer.write_all(&bytes).and_then(|()| writer.flush()).is_err() {
                    break;
                }
            }
        });
        Ok((shell, reader))
    }

    fn resize(&self, rows: u16, cols: u16) {
        if let Some(master) = &self.master {
            let _ = master.resize(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 });
        }
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        let (master, gone, mut killer) = (self.master.take(), self.gone.take(), self.killer.clone_killer());
        // 콘솔을 닫는 데 시간이 걸릴 수 있어 부른 쪽을 막지 않습니다.
        thread::spawn(move || {
            drop(master);
            if gone.is_some_and(|gone| gone.recv_timeout(GRACE).is_err()) {
                log::warn!("[LOCAL] 셸이 끝나지 않아 강제로 종료합니다.");
                let _ = killer.kill();
            }
        });
    }
}
