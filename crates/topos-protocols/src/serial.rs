// SPDX-License-Identifier: MIT OR Apache-2.0

use futures::stream::BoxStream;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio_serial::SerialPortBuilderExt;
use topos_core::connection::{ConnectionEvent, ConnectionInput};

use crate::task::{self, Events};

fn parse_data_bits(s: &str) -> tokio_serial::DataBits {
    match s.trim() {
        "5" => tokio_serial::DataBits::Five,
        "6" => tokio_serial::DataBits::Six,
        "7" => tokio_serial::DataBits::Seven,
        _ => tokio_serial::DataBits::Eight,
    }
}

fn parse_stop_bits(s: &str) -> tokio_serial::StopBits {
    match s.trim() {
        "2" => tokio_serial::StopBits::Two,
        _ => tokio_serial::StopBits::One,
    }
}

fn parse_parity(s: &str) -> tokio_serial::Parity {
    match s.trim().to_lowercase().as_str() {
        "odd" => tokio_serial::Parity::Odd,
        "even" => tokio_serial::Parity::Even,
        _ => tokio_serial::Parity::None,
    }
}

pub fn connect_and_subscribe(
    port_name: String,
    baud_rate: u32,
    data_bits: String,
    stop_bits: String,
    parity: String,
    hw_flow_control: bool,
) -> BoxStream<'static, ConnectionEvent> {
    let flow = if hw_flow_control { tokio_serial::FlowControl::Hardware } else { tokio_serial::FlowControl::None };
    let port = tokio_serial::new(port_name, baud_rate)
        .data_bits(parse_data_bits(&data_bits))
        .stop_bits(parse_stop_bits(&stop_bits))
        .parity(parse_parity(&parity))
        .flow_control(flow);
    task::events(move |events| run(port, events))
}

async fn run(port: tokio_serial::SerialPortBuilder, events: Events) -> Result<(), String> {
    let port = port.open_native_async().map_err(|e| format!("Serial 포트를 열지 못했습니다: {e}"))?;
    let (mut reader, mut writer) = tokio::io::split(port);
    let (tx, mut input) = mpsc::unbounded_channel();
    let _ = events.send(ConnectionEvent::Connected(tx)).await;

    // 흐름 제어로 보내기가 막혀도 받기는 계속합니다.
    let receive = async {
        let mut buf = [0u8; 8192];
        loop {
            match reader.read(&mut buf).await.map_err(|e| format!("Serial 포트가 끊겼습니다: {e}"))? {
                0 => return Ok(()),
                n => {
                    let _ = events.send(ConnectionEvent::Data(buf[..n].to_vec())).await;
                }
            }
        }
    };
    let send = async {
        while let Some(input) = input.recv().await {
            match input {
                ConnectionInput::Data(data) => {
                    writer.write_all(&data).await.map_err(|e| format!("Serial 포트가 끊겼습니다: {e}"))?;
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
    tokio::select! {
        result = receive => result,
        result = send => result,
    }
}

/// 지금 PC에 연결된 Serial 포트 이름입니다.
pub fn available_ports() -> Vec<String> {
    let mut names: Vec<_> = tokio_serial::available_ports().unwrap_or_default().into_iter().map(|p| p.port_name).collect();
    names.sort_by_key(|name| (name.len(), name.clone()));
    names
}
