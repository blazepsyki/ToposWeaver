// SPDX-License-Identifier: MIT OR Apache-2.0

use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use futures::stream::BoxStream;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::sync::mpsc;
use tokio_serial::{DataBits, FlowControl, Parity, SerialPort, SerialPortBuilderExt, SerialPortType, SerialStream, StopBits};
use topos_core::connection::{ConnectionEvent, ConnectionInput, SerialLine, SerialSignals};
use topos_core::settings::SettingsData;
use topos_core::typing::{LocalTyping, end_lines};

use crate::task::{self, Events};

/// 장비의 신호가 바뀌었는지와 장치가 분리됐는지 확인하는 간격입니다.
const WATCH: Duration = Duration::from_millis(250);
/// 분리된 장치가 다시 연결됐는지 확인하는 간격입니다.
const RETURN: Duration = Duration::from_secs(1);
/// Break를 유지하는 시간입니다. 느린 속도에서도 글자 하나보다 길어야 장비가 알아봅니다.
const BREAK: Duration = Duration::from_millis(400);

struct Options {
    port: tokio_serial::SerialPortBuilder,
    name: String,
    hardware_flow: bool,
    line_end: &'static [u8],
    encoding: String,
    echo: bool,
    /// 장치가 분리되면 다시 연결될 때까지 기다립니다.
    wait_for_return: bool,
}

pub fn connect_and_subscribe(name: String, baud: u32, settings: &SettingsData) -> BoxStream<'static, ConnectionEvent> {
    let data_bits = match settings.serial_data_bits.as_str() {
        "5" => DataBits::Five,
        "6" => DataBits::Six,
        "7" => DataBits::Seven,
        _ => DataBits::Eight,
    };
    let stop_bits = if settings.serial_stop_bits == "2" { StopBits::Two } else { StopBits::One };
    let parity = match settings.serial_parity.as_str() {
        "Odd" => Parity::Odd,
        "Even" => Parity::Even,
        _ => Parity::None,
    };
    let flow = match settings.serial_flow_control.as_str() {
        "Hardware" => FlowControl::Hardware,
        "Software" => FlowControl::Software,
        _ => FlowControl::None,
    };
    let port = tokio_serial::new(&name, baud).data_bits(data_bits).stop_bits(stop_bits).parity(parity).flow_control(flow);
    let options = Options {
        port,
        name,
        hardware_flow: flow == FlowControl::Hardware,
        line_end: match settings.line_end.as_str() {
            "LF" => b"\n",
            "CRLF" => b"\r\n",
            _ => b"\r",
        },
        encoding: settings.terminal_encoding.clone(),
        echo: settings.local_echo == "On",
        wait_for_return: settings.auto_reconnect,
    };
    task::events(move |events| run(options, events))
}

/// 신호를 다룰 수 있는 포트입니다. 시험에서는 가짜 포트를 씁니다.
trait Port: AsyncRead + AsyncWrite + Unpin {
    fn set_break(&mut self, on: bool) -> io::Result<()>;
    fn set_line(&mut self, line: SerialLine, on: bool) -> io::Result<()>;
    fn incoming(&mut self) -> io::Result<[(&'static str, bool); 4]>;
}

impl Port for SerialStream {
    fn set_break(&mut self, on: bool) -> io::Result<()> {
        Ok(if on { SerialPort::set_break(self) } else { SerialPort::clear_break(self) }?)
    }

    fn set_line(&mut self, line: SerialLine, on: bool) -> io::Result<()> {
        Ok(match line {
            SerialLine::Dtr => self.write_data_terminal_ready(on),
            SerialLine::Rts => self.write_request_to_send(on),
        }?)
    }

    fn incoming(&mut self) -> io::Result<[(&'static str, bool); 4]> {
        Ok([
            ("CTS", self.read_clear_to_send()?),
            ("DSR", self.read_data_set_ready()?),
            ("DCD", self.read_carrier_detect()?),
            ("RI", self.read_ring_indicator()?),
        ])
    }
}

/// 받기, 보내기, 신호 확인이 함께 쓰는 포트입니다. 잠근 채로 기다리지 않습니다.
struct Shared<P>(Arc<Mutex<P>>);

impl<P> Clone for Shared<P> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<P> Shared<P> {
    fn lock(&self) -> MutexGuard<'_, P> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl<P: AsyncRead + Unpin> AsyncRead for Shared<P> {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut *self.lock()).poll_read(cx, buf)
    }
}

impl<P: AsyncWrite + Unpin> AsyncWrite for Shared<P> {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut *self.lock()).poll_write(cx, buf)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut *self.lock()).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut *self.lock()).poll_shutdown(cx)
    }
}

/// 포트가 Windows에 등록돼 있는지입니다. 열지 않고 확인합니다.
#[cfg(windows)]
fn present(name: &str) -> bool {
    use windows_sys::Win32::Storage::FileSystem::QueryDosDeviceW;
    let name: Vec<u16> = name.trim_start_matches(r"\\.\").encode_utf16().chain([0]).collect();
    let mut target = [0u16; 512];
    unsafe { QueryDosDeviceW(name.as_ptr(), target.as_mut_ptr(), target.len() as u32) != 0 }
}

#[cfg(not(windows))]
fn present(name: &str) -> bool {
    std::path::Path::new(name).exists()
}

/// Bluetooth 포트는 여는 데 오래 걸릴 수 있어 별도 스레드에서 엽니다.
async fn open(options: &Options) -> Result<SerialStream, String> {
    let port = options.port.clone();
    let opened = tokio::task::spawn_blocking(move || port.open_native_async()).await.map_err(|e| e.to_string())?;
    let name = &options.name;
    opened.map_err(|e| match e.kind() {
        tokio_serial::ErrorKind::NoDevice if present(name) => {
            format!("{name} 포트를 다른 프로그램이 쓰고 있습니다. 그 프로그램을 닫고 다시 연결하십시오.")
        }
        tokio_serial::ErrorKind::NoDevice => format!("{name} 포트가 없습니다. 장치가 연결돼 있는지 확인하십시오."),
        _ => format!("{name} 포트를 열지 못했습니다. 통신 속도와 고급 설정을 이 장치가 지원하는지 확인하십시오. ({e})"),
    })
}

async fn run(options: Options, events: Events) -> Result<(), String> {
    let mut port = open(&options).await?;
    // 목록에 나오지 않는 이름으로도 열 수 있습니다. 그때는 목록으로 분리됐는지 알 수 없습니다.
    let listed = present(&options.name);
    loop {
        match drive(port, &options, || listed && !present(&options.name), &events).await {
            Ok(()) => return Ok(()),
            Err(error) if !options.wait_for_return => return Err(error),
            Err(error) => {
                log::warn!("[SERIAL] {error}");
                let notice = format!("{} 장치가 분리됐습니다. 다시 연결하면 이어서 씁니다.", options.name);
                let _ = events.send(ConnectionEvent::Reconnecting(notice)).await;
            }
        }
        port = loop {
            tokio::time::sleep(RETURN).await;
            if let Ok(port) = open(&options).await {
                break port;
            }
        };
    }
}

/// 포트가 열려 있는 동안 주고받습니다. 사용자가 닫으면 `Ok`, 장치를 더 쓸 수 없으면 `Err`입니다.
async fn drive<P: Port>(port: P, options: &Options, gone: impl Fn() -> bool, events: &Events) -> Result<(), String> {
    let port = Shared(Arc::new(Mutex::new(port)));
    let lost = |e: String| {
        if gone() { format!("{} 장치가 분리됐습니다.", options.name) } else { format!("Serial 포트가 끊겼습니다. ({e})") }
    };
    let mut signals = SerialSignals { dtr: true, rts: (!options.hardware_flow).then_some(true), incoming: None };
    {
        // 많은 장비가 이 신호를 보고 상대가 있는지 판단합니다. 신호가 없는 장치도 있어 실패해도 계속합니다.
        let mut port = port.lock();
        let _ = port.set_line(SerialLine::Dtr, true);
        if signals.rts.is_some() {
            let _ = port.set_line(SerialLine::Rts, true);
        }
        signals.incoming = port.incoming().ok();
    }
    let (tx, mut input) = mpsc::unbounded_channel();
    let _ = events.send(ConnectionEvent::Connected(tx)).await;
    let _ = events.send(ConnectionEvent::Signals(signals)).await;
    let signals = Mutex::new(signals);
    // 바뀐 때만 알립니다.
    let update = async |change: &(dyn Fn(&mut SerialSignals) + Sync)| {
        let changed = {
            let mut signals = signals.lock().unwrap_or_else(PoisonError::into_inner);
            let before = *signals;
            change(&mut signals);
            (before != *signals).then_some(*signals)
        };
        if let Some(signals) = changed {
            let _ = events.send(ConnectionEvent::Signals(signals)).await;
        }
    };

    // 흐름 제어로 보내기가 막혀도 받기는 계속합니다.
    let mut reader = port.clone();
    let receive = async {
        let mut buf = [0u8; 8192];
        loop {
            match reader.read(&mut buf).await {
                Ok(0) => return Err(lost("포트가 닫혔습니다.".into())),
                Ok(n) => {
                    let _ = events.send(ConnectionEvent::Data(buf[..n].to_vec())).await;
                }
                Err(e) => return Err(lost(e.to_string())),
            }
        }
    };
    let mut writer = port.clone();
    let send = async {
        let mut typing = LocalTyping::new(&options.encoding);
        while let Some(input) = input.recv().await {
            match input {
                ConnectionInput::Data(data) => {
                    if options.echo {
                        let shown = typing.input(&data, false).1;
                        let _ = events.send(ConnectionEvent::Data(shown)).await;
                    }
                    let data = end_lines(&data, options.line_end);
                    writer.write_all(&data).await.map_err(|e| lost(e.to_string()))?;
                }
                ConnectionInput::Break => {
                    let started = port.lock().set_break(true);
                    if let Err(e) = started {
                        log::warn!("[SERIAL] Break를 보내지 못했습니다: {e}");
                        continue;
                    }
                    tokio::time::sleep(BREAK).await;
                    let _ = port.lock().set_break(false);
                }
                ConnectionInput::SetLine(line, on) => {
                    if line == SerialLine::Rts && options.hardware_flow {
                        continue;
                    }
                    let set = port.lock().set_line(line, on);
                    match set {
                        Ok(()) => {
                            update(&|signals| match line {
                                SerialLine::Dtr => signals.dtr = on,
                                SerialLine::Rts => signals.rts = Some(on),
                            })
                            .await;
                        }
                        Err(e) => log::warn!("[SERIAL] {line:?}를 바꾸지 못했습니다: {e}"),
                    }
                }
                ConnectionInput::Shutdown => break,
                // Serial에는 화면 크기를 알리는 방법이 없습니다.
                ConnectionInput::Resize { .. }
                | ConnectionInput::RemoteInput(_)
                | ConnectionInput::SyncKeyboardIndicators(_)
                | ConnectionInput::Clipboard(_)
                | ConnectionInput::ReleaseAllModifiers => {}
            }
        }
        Ok(())
    };
    // 장치를 뽑아도 읽기가 실패하지 않는 드라이버가 있어 따로 확인합니다.
    let watch = async {
        loop {
            tokio::time::sleep(WATCH).await;
            if gone() {
                return Err(lost(String::new()));
            }
            let incoming = port.lock().incoming().ok();
            update(&|signals| signals.incoming = incoming).await;
        }
    };
    tokio::select! {
        result = receive => result,
        result = send => result,
        result = watch => result,
    }
}

/// 지금 PC에 연결된 Serial 포트의 이름과 설명입니다.
pub fn available_ports() -> Vec<(String, String)> {
    let mut ports: Vec<_> = tokio_serial::available_ports()
        .unwrap_or_default()
        .into_iter()
        .map(|port| {
            let about = match port.port_type {
                // Windows는 제품 이름 뒤에 포트 이름을 붙입니다.
                SerialPortType::UsbPort(usb) => usb.product.unwrap_or_default().replace(&format!("({})", port.port_name), ""),
                SerialPortType::BluetoothPort => "Bluetooth".into(),
                SerialPortType::PciPort | SerialPortType::Unknown => String::new(),
            };
            (port.port_name, about.trim().to_owned())
        })
        .collect();
    ports.sort_by_key(|(name, _)| (name.len(), name.clone()));
    ports
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

    use tokio::io::DuplexStream;
    use tokio::time::Instant;

    use super::*;

    #[derive(Default)]
    struct Pins {
        log: Vec<(String, Instant)>,
        cts: bool,
    }

    struct Fake(DuplexStream, Arc<Mutex<Pins>>);

    impl AsyncRead for Fake {
        fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
            Pin::new(&mut self.0).poll_read(cx, buf)
        }
    }

    impl AsyncWrite for Fake {
        fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
            Pin::new(&mut self.0).poll_write(cx, buf)
        }

        fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Pin::new(&mut self.0).poll_flush(cx)
        }

        fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Pin::new(&mut self.0).poll_shutdown(cx)
        }
    }

    impl Port for Fake {
        fn set_break(&mut self, on: bool) -> io::Result<()> {
            self.1.lock().unwrap().log.push((format!("break {on}"), Instant::now()));
            Ok(())
        }

        fn set_line(&mut self, line: SerialLine, on: bool) -> io::Result<()> {
            self.1.lock().unwrap().log.push((format!("{line:?} {on}"), Instant::now()));
            Ok(())
        }

        fn incoming(&mut self) -> io::Result<[(&'static str, bool); 4]> {
            Ok([("CTS", self.1.lock().unwrap().cts), ("DSR", false), ("DCD", false), ("RI", false)])
        }
    }

    fn options(hardware_flow: bool, echo: bool) -> Options {
        Options {
            port: tokio_serial::new("COM250", 9600),
            name: "COM250".into(),
            hardware_flow,
            line_end: b"\r\n",
            encoding: "EUC-KR".into(),
            echo,
            wait_for_return: false,
        }
    }

    #[tokio::test(start_paused = true)]
    async fn signals_break_and_removal() {
        let (near, mut far) = tokio::io::duplex(1024);
        let pins = Arc::new(Mutex::new(Pins::default()));
        let (events, mut seen) = mpsc::channel(64);
        let unplugged = Arc::new(AtomicBool::new(false));
        let (fake, gone) = (Fake(near, pins.clone()), unplugged.clone());
        let work = tokio::spawn(async move { drive(fake, &options(false, true), || gone.load(Relaxed), &events).await });
        let Some(ConnectionEvent::Connected(tx)) = seen.recv().await else { panic!() };
        let signals = async |seen: &mut mpsc::Receiver<ConnectionEvent>| match seen.recv().await {
            Some(ConnectionEvent::Signals(s)) => (s.dtr, s.rts, s.incoming.unwrap()[0].1),
            other => panic!("{other:?}"),
        };
        // 연결하면 두 신호를 켭니다.
        assert_eq!(signals(&mut seen).await, (true, Some(true), false));
        pins.lock().unwrap().cts = true;
        assert_eq!(signals(&mut seen).await, (true, Some(true), true));
        tx.send(ConnectionInput::SetLine(SerialLine::Dtr, false)).unwrap();
        assert_eq!(signals(&mut seen).await, (false, Some(true), true));

        // 보내는 글은 서버의 인코딩이며, echo도 같은 인코딩으로 화면에 갑니다.
        let hangul = [0xc7, 0xd1];
        tx.send(ConnectionInput::Break).unwrap();
        tx.send(ConnectionInput::Data([&hangul[..], b"\r"].concat())).unwrap();
        let mut got = [0; 4];
        far.read_exact(&mut got).await.unwrap();
        assert_eq!(got, [0xc7, 0xd1, b'\r', b'\n']);
        assert!(matches!(seen.recv().await, Some(ConnectionEvent::Data(d)) if d == got));
        far.write_all(b"ok").await.unwrap();
        assert!(matches!(seen.recv().await, Some(ConnectionEvent::Data(d)) if d == b"ok"));

        let log: Vec<_> = std::mem::take(&mut pins.lock().unwrap().log);
        let names: Vec<_> = log.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["Dtr true", "Rts true", "Dtr false", "break true", "break false"]);
        assert_eq!(log[4].1 - log[3].1, BREAK);

        // 읽기가 실패하지 않아도 장치가 없어지면 끝납니다.
        unplugged.store(true, Relaxed);
        assert_eq!(work.await.unwrap(), Err("COM250 장치가 분리됐습니다.".into()));
    }

    #[tokio::test(start_paused = true)]
    async fn hardware_flow_control_keeps_rts_to_the_device() {
        let (near, far) = tokio::io::duplex(1024);
        let pins = Arc::new(Mutex::new(Pins::default()));
        let (events, mut seen) = mpsc::channel(64);
        let fake = Fake(near, pins.clone());
        let work = tokio::spawn(async move { drive(fake, &options(true, false), || false, &events).await });
        let Some(ConnectionEvent::Connected(tx)) = seen.recv().await else { panic!() };
        assert!(matches!(seen.recv().await, Some(ConnectionEvent::Signals(SerialSignals { rts: None, .. }))));
        tx.send(ConnectionInput::SetLine(SerialLine::Rts, false)).unwrap();
        tx.send(ConnectionInput::Shutdown).unwrap();
        assert_eq!(work.await.unwrap(), Ok(()));
        assert_eq!(pins.lock().unwrap().log.len(), 1);
        drop(far);
    }

    #[test]
    #[cfg(windows)]
    fn registered_names_are_found_without_opening() {
        assert!(present("NUL") && present(r"\\.\NUL"));
        assert!(!present("COM250"));
    }
}
