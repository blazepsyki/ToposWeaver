// SPDX-License-Identifier: MIT OR Apache-2.0

use std::fs::OpenOptions;
use std::io::Write as _;
use std::time::{Duration, Instant};

use log::{info, warn};
use x509_cert::der::Encode as _;
use tokio::sync::{mpsc, watch};
use tokio::sync::mpsc::error::TryRecvError;

use ironrdp::connector::{self, AudioPlaybackMode, BitmapConfig, ConnectionResult, ConnectorErrorKind, Credentials};
use ironrdp::connector::sspi::credssp::NStatusCode;
use ironrdp::connector::connection_activation::ConnectionActivationState;
use ironrdp::graphics::image_processing::PixelFormat;
use ironrdp::pdu::Action;
use ironrdp::pdu::bitmap::{BitmapUpdateData, Compression};
use ironrdp::pdu::gcc::{ConnectionType, KeyboardType, RdpVersion};
use ironrdp::pdu::geometry::{InclusiveRectangle, Rectangle};
use ironrdp::pdu::rdp::capability_sets::{
    BitmapCodecs, CaptureFlags, Codec, CodecProperty, EntropyBits, MajorPlatformType, RailSupportLevel,
    RemoteFxContainer, RfxCaps, RfxCapset, RfxClientCapsContainer, RfxICap, RfxICapFlags,
};
use ironrdp::pdu::rdp::client_info::{PerformanceFlags, TimezoneInfo};
use ironrdp::pdu::rdp::headers::{decode_io_channel, IoChannelPdu, ShareDataPdu};
use ironrdp::graphics::progressive::{TileExecutor, TileJob};
use ironrdp_egfx::client::{GraphicsPipelineClient, GraphicsPipelineHandler};
use ironrdp_egfx::decode::H264Decoder;
use ironrdp_egfx::pdu::{
    CapabilitiesV10Flags, CapabilitiesV103Flags, CapabilitiesV104Flags, CapabilitiesV107Flags, CapabilitiesV8Flags,
    CapabilitiesV81Flags, CapabilitySet,
};
use ironrdp::session::image::DecodedImage;
use ironrdp::session::{ActiveStage, ActiveStageBuilder, ActiveStageOutput};

use ironrdp_cliprdr::backend::{ClipboardMessage, CliprdrBackendFactory};
use ironrdp_cliprdr::{Cliprdr, CliprdrClient};
use ironrdp_core::{Decode as _, ReadCursor, WriteBuf};
use ironrdp_displaycontrol::client::DisplayControlClient;
use ironrdp_dvc::DrdynvcClient;
use ironrdp_input::{
    synchronize_event, Database, MouseButton as IrdpMouseButton, MousePosition, Operation, Scancode,
    WheelRotations,
};
use ironrdp_rdpsnd::client::{NoopRdpsndBackend, Rdpsnd, RdpsndClientHandler};
use ironrdp_rdpsnd_native::cpal::RdpsndBackend;
use ironrdp_tokio::{
    connect_begin, connect_finalize, mark_as_upgraded, single_sequence_step,
    Framed, FramedWrite, MovableTokioStream,
};

use crate::{Hooks, gateway, h264};
use crate::route::Stream;
use crate::ssh::Failure;
use crate::task::{CLOSED, CONNECT_LIMIT, Retry, Turns, WantedSize, lost, received, while_wanted, within, within_unless};

use topos_core::input::is_numlock_conflict_scancode;
use topos_core::connection::{
    ConnectionEvent, ConnectionInput, KeyboardIndicators, RemoteInput, RemoteMouseButton, split_domain,
};
use topos_core::display::FrameUpdate;
use topos_core::settings::SettingsData;

use crate::trust::{Kind, Recorded};

/// 서버와 게이트웨이의 기록에 남는 이 컴퓨터의 이름입니다.
pub(crate) const CLIENT_NAME: &str = "ToposWeaver";

/// 접속할 서버와 로그인 정보, 처음 화면의 크기입니다. 비밀번호가 있으므로 `Debug`를 구현하지 않습니다.
#[derive(Clone)]
pub struct Login {
    pub host: String,
    pub port: u16,
    /// `도메인\\사용자`로 쓸 수 있습니다.
    pub user: String,
    pub password: String,
    pub width: u16,
    pub height: u16,
    pub gateway: Option<gateway::Gate>,
}

#[derive(Clone, Debug)]
pub struct Options {
    pub nla: bool,
    pub audio: bool,
    pub color_depth: u32,
    pub font_smoothing: bool,
    pub desktop_composition: bool,
    pub graphics_pipeline: bool,
    /// 그래픽 파이프라인에서 H.264도 받습니다. 이 컴퓨터에 해독기가 없으면 쓰지 않습니다.
    pub h264: bool,
    /// 네트워크 문제로 끊기면 다시 접속합니다. 서버가 세션을 끝냈을 때는 다시 접속하지 않습니다.
    pub auto_reconnect: bool,
}

impl From<&SettingsData> for Options {
    fn from(s: &SettingsData) -> Self {
        Self {
            nla: s.rdp_nla,
            audio: s.rdp_enable_audio,
            color_depth: s.rdp_color_depth.parse().unwrap_or(32),
            font_smoothing: s.rdp_font_smoothing,
            desktop_composition: s.rdp_desktop_composition,
            graphics_pipeline: s.rdp_graphics_pipeline,
            h264: s.rdp_h264,
            auto_reconnect: s.auto_reconnect,
        }
    }
}

/// 2초마다 확인하며 이만큼 이어서 화면을 풀지 못했으면 H.264를 끄고 다시 접속합니다.
const H264_FAILURES: u32 = 3;

pub fn connect_and_subscribe(
    login: Login,
    options: Options,
    cliprdr_factory: Option<Box<dyn CliprdrBackendFactory + Send>>,
    clipboard_rx: Option<mpsc::UnboundedReceiver<ClipboardMessage>>,
    hooks: Hooks,
) -> futures::stream::BoxStream<'static, ConnectionEvent> {
    let (tx_from_worker, rx_from_worker) = mpsc::unbounded_channel::<ConnectionEvent>();

    // `connect_finalize` is not provably `Send`, so `tokio::spawn` rejects the worker.
    // Each session runs on its own thread with a single-threaded runtime instead.
    let tx_err = tx_from_worker.clone();
    let spawned = std::thread::Builder::new().name("rdp-worker".to_owned()).spawn(move || {
        match tokio::runtime::Builder::new_current_thread().enable_all().build() {
            Ok(runtime) => runtime.block_on(while_wanted(
                tx_from_worker.clone(),
                run_rdp_worker(login, options, tx_from_worker, cliprdr_factory, clipboard_rx, hooks),
            )),
            Err(e) => {
                let _ = tx_from_worker.send(ConnectionEvent::Error(format!("RDP runtime failed: {}", e)));
            }
        }
    });
    if let Err(e) = spawned {
        let _ = tx_err.send(ConnectionEvent::Error(format!("RDP thread failed: {}", e)));
    }

    received(rx_from_worker)
}

/// 서버에 보내거나 받지 못했습니다.
fn broken(e: std::io::Error) -> Stop {
    use std::io::ErrorKind::{BrokenPipe, ConnectionAborted, ConnectionReset, UnexpectedEof};
    // 게이트웨이가 이유를 알리고 끊었습니다.
    if let Some(e) = e.get_ref().and_then(|e| e.downcast_ref::<ironrdp_mstsgu::Error>()) {
        warn!("[RDP] 게이트웨이와 연결이 끊겼습니다: {}", e.report());
        return gateway::closed(e).into();
    }
    let closed = matches!(e.kind(), BrokenPipe | ConnectionAborted | ConnectionReset | UnexpectedEof);
    Stop::Lost(if closed { CLOSED.to_owned() } else { e.to_string() })
}

/// 접속이나 세션이 정상으로 끝나지 않은 이유입니다.
enum Stop {
    /// 다시 접속해도 소용없거나, 되풀이하면 계정이 잠길 수 있는 오류입니다.
    Fatal(String),
    /// 네트워크 문제로 끊겼습니다.
    Lost(String),
    /// H.264로 받은 화면을 계속 풀지 못합니다.
    H264,
}

impl From<Failure> for Stop {
    fn from(Failure { text, refused }: Failure) -> Self {
        if refused { Self::Fatal(text) } else { Self::Lost(text) }
    }
}

impl From<String> for Stop {
    fn from(e: String) -> Self {
        Self::Fatal(e)
    }
}

async fn run_rdp_worker(
    mut login: Login,
    mut options: Options,
    tx_from_worker: mpsc::UnboundedSender<ConnectionEvent>,
    cliprdr_factory: Option<Box<dyn CliprdrBackendFactory + Send>>,
    mut clipboard_rx: Option<mpsc::UnboundedReceiver<ClipboardMessage>>,
    hooks: Hooks,
) {
    let mut retry = Retry::default();
    let mut was_connected = false;
    loop {
        let mut connected_at = None;
        let result = run_rdp_worker_inner(
            &mut login,
            &options,
            tx_from_worker.clone(),
            &mut connected_at,
            cliprdr_factory.as_deref(),
            &mut clipboard_rx,
            &hooks,
        )
        .await;
        // 처음 접속하지 못했으면 다시 시도하지 않고 바로 알립니다.
        was_connected |= connected_at.is_some();
        let gave_up = match result {
            Ok(()) => return,
            Err(Stop::H264) => {
                warn!("[RDP] H.264 화면을 계속 풀지 못해 H.264 없이 다시 접속합니다.");
                options.h264 = false;
                let notice = "H.264 화면을 풀지 못해 다른 방식으로 다시 연결합니다.".to_owned();
                let _ = tx_from_worker.send(ConnectionEvent::Reconnecting(notice));
                Ok(())
            }
            Err(Stop::Lost(e)) if was_connected && options.auto_reconnect => {
                retry.wait(connected_at, &tx_from_worker, &e).await
            }
            Err(Stop::Lost(e)) if was_connected => Err(lost(e)),
            Err(Stop::Lost(e) | Stop::Fatal(e)) => Err(e),
        };
        if let Err(message) = gave_up {
            let _ = tx_from_worker.send(ConnectionEvent::Error(message));
            return;
        }
        // 끊긴 세션에 보내려던 클립보드 요청은 새 세션에 맞지 않습니다.
        if let Some(rx) = &mut clipboard_rx {
            while rx.try_recv().is_ok() {}
        }
    }
}

async fn run_rdp_worker_inner(
    login: &mut Login,
    options: &Options,
    tx_from_worker: mpsc::UnboundedSender<ConnectionEvent>,
    connected_at: &mut Option<tokio::time::Instant>,
    cliprdr_factory: Option<&(dyn CliprdrBackendFactory + Send)>,
    clipboard_rx: &mut Option<mpsc::UnboundedReceiver<ClipboardMessage>>,
    hooks: &Hooks,
) -> Result<(), Stop> {
    let (tx_to_rdp, mut rx_from_ui) = mpsc::unbounded_channel::<ConnectionInput>();
    let trace_enabled = topos_core::logging::rdp_trace_enabled();
    let (host, port) = (login.host.clone(), login.port);

    // PDU-by-PDU file tracing is intentionally opt-in because this can become
    // very I/O heavy on busy sessions.
    let mut pdu_log = if trace_enabled {
        let pdu_log_path = topos_core::logging::log_path();
        let mut log = OpenOptions::new()
            .create(true)
            .append(true)
            .open(pdu_log_path)
            .map_err(|e| format!("cannot open PDU log: {}", e))?;
        writeln!(log, "\n=== RDP session start  host={host} ===")
            .map_err(|e| format!("pdu_log write: {}", e))?;
        Some(log)
    } else {
        None
    };

    let gate = login.gateway.clone().map(|gate| (gate, login.user.clone(), login.password.clone()));
    let config = build_config(login.clone(), options);
    let size = (config.desktop_size.width, config.desktop_size.height);
    let decoder = (options.graphics_pipeline && options.h264).then(|| h264::decoder(size)).flatten();
    // 접속 중에는 H.264를 끌 수 없으므로 해독기가 풀 수 있는 크기까지만 요청합니다. 끈 때는 프로토콜의 한도입니다.
    let size_limit = if decoder.is_some() { h264::MAX_SIZE } else { (8192, 8192) };
    let uses_h264 = decoder.is_some();
    let (connection_result, mut framed) = connect(config, host.clone(), port, gate, cliprdr_factory, decoder, hooks).await?;

    let width = connection_result.desktop_size.width;
    let height = connection_result.desktop_size.height;

    let mut image = DecodedImage::new(PixelFormat::RgbA32, width, height);
    // 화면에 마지막으로 알린 원격 화면의 크기입니다.
    let mut desktop = (width, height);
    let mut wanted = WantedSize::new(size_limit);
    let refresh_support = (connection_result.refresh_rect_support, connection_result.suppress_output_support);
    let mut dropped_updates = 0;
    let mut dropped_in_a_row = 0;
    let activation_factory = connection_result.activation_factory;
    let mut active_stage = ActiveStageBuilder {
        static_channels: connection_result.static_channels,
        user_channel_id: connection_result.user_channel_id,
        io_channel_id: connection_result.io_channel_id,
        message_channel_id: connection_result.message_channel_id,
        share_id: connection_result.share_id,
        compression_type: connection_result.compression_type,
        enable_server_pointer: connection_result.enable_server_pointer,
        pointer_software_rendering: connection_result.pointer_software_rendering,
    }.build();

    // Emit Connected only AFTER handshake succeeds
    *connected_at = Some(tokio::time::Instant::now());
    let _ = tx_from_worker.send(ConnectionEvent::Connected(tx_to_rdp));

    let mut graphics_updates = 0usize;
    let mut response_frames = 0usize;
    let mut processed_pdus = 0usize;
    let turns = Turns::new();
    let mut pending_rect: Option<InclusiveRectangle> = None;
    // 크기가 바뀌어 화면 전체를 보내야 합니다.
    let mut pending_full = false;
    let mut input_db = Database::new();
    let mut last_indicators: Option<KeyboardIndicators> = None;
    let mut frame_tick = tokio::time::interval(Duration::from_millis(16));
    frame_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut metrics_tick = tokio::time::interval(Duration::from_secs(2));
    metrics_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    // 파일 전송을 켜면 오래된 요청과 잠금을 주기적으로 정리해야 합니다.
    let mut clipboard_tick = tokio::time::interval(Duration::from_secs(5));
    clipboard_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    let mut ui_frame_batches = 0usize;
    let mut ui_frame_updates = 0usize;
    let mut ui_frame_bytes = 0usize;
    let mut input_events = 0usize;
    let mut input_batches = 0usize;
    let mut max_input_batch = 0usize;
    let mut pending_input_to_first_pdu_at: Option<Instant> = None;
    let mut last_input_to_pdu_ms = 0u128;
    let mut worst_input_to_pdu_ms = 0u128;

    let mut prev_processed_pdus = 0usize;
    let mut prev_graphics_updates = 0usize;
    let mut prev_response_frames = 0usize;
    let mut prev_ui_frame_batches = 0usize;
    let mut prev_ui_frame_updates = 0usize;
    let mut prev_ui_frame_bytes = 0usize;
    let mut prev_input_events = 0usize;
    let mut prev_input_batches = 0usize;

    let summary = format!(
        "\r\n[RDP] IronRDP handshake completed: server={} port={} desktop={}x{} trace={}\r\n",
        host, port, width, height, trace_enabled
    );
    let _ = tx_from_worker.send(ConnectionEvent::Data(summary.into_bytes()));

    loop {
        tokio::select! {
            _ = frame_tick.tick() => {
                // 화면이 앞서 보낸 갱신을 그릴 때까지 바뀐 영역만 모아 둡니다.
                if (pending_full || pending_rect.is_some())
                    && let Some(turn) = turns.take()
                    && let Some(update) = take_update(&image, &mut pending_full, &mut pending_rect)
                {
                    ui_frame_batches += 1;
                    ui_frame_updates += 1;
                    ui_frame_bytes += frame_update_byte_len(&update);
                    let _ = tx_from_worker.send(ConnectionEvent::Frames(vec![update], turn));
                }
            }

            _ = metrics_tick.tick() => {
                // 풀지 못한 영역이 있었으면 화면 전체를 다시 받습니다.
                let dropped = active_stage
                    .get_dvc::<GraphicsPipelineClient>()
                    .map_or(0, |channel| channel.processor().dropped_updates());
                if dropped > dropped_updates {
                    warn!("[RDP] 풀지 못한 화면 영역이 {}개 있어 화면 전체를 다시 요청합니다.", dropped - dropped_updates);
                    dropped_updates = dropped;
                    // 첫 그림을 보내지 않는 서버(xrdp 0.10)는 다시 요청해도 끝까지 풀 수 없는 그림만 보냅니다.
                    dropped_in_a_row += 1;
                    if uses_h264 && dropped_in_a_row >= H264_FAILURES {
                        return Err(Stop::H264);
                    }
                    let frames = active_stage
                        .request_full_redraw(desktop.0, desktop.1, refresh_support.0, refresh_support.1)
                        .map_err(|e| format!("redraw request failed: {e}"))?;
                    for frame in frames {
                        framed.write_all(&frame).await.map_err(broken)?;
                    }
                } else {
                    dropped_in_a_row = 0;
                }

                if trace_enabled {
                    let pdus_delta = processed_pdus.saturating_sub(prev_processed_pdus);
                    let gfx_delta = graphics_updates.saturating_sub(prev_graphics_updates);
                    let responses_delta = response_frames.saturating_sub(prev_response_frames);
                    let ui_batches_delta = ui_frame_batches.saturating_sub(prev_ui_frame_batches);
                    let ui_updates_delta = ui_frame_updates.saturating_sub(prev_ui_frame_updates);
                    let ui_bytes_delta = ui_frame_bytes.saturating_sub(prev_ui_frame_bytes);
                    let input_events_delta = input_events.saturating_sub(prev_input_events);
                    let input_batches_delta = input_batches.saturating_sub(prev_input_batches);

                    let summary = format!(
                        "\r\n[RDP][METRICS] 2s pdus={} gfx={} rsp={} ui_batches={} ui_updates={} ui_kib={} input_events={} input_batches={} max_input_batch={} input_to_first_pdu_ms={} worst_input_to_first_pdu_ms={}\r\n",
                        pdus_delta,
                        gfx_delta,
                        responses_delta,
                        ui_batches_delta,
                        ui_updates_delta,
                        ui_bytes_delta / 1024,
                        input_events_delta,
                        input_batches_delta,
                        max_input_batch,
                        last_input_to_pdu_ms,
                        worst_input_to_pdu_ms,
                    );
                    let _ = tx_from_worker.send(ConnectionEvent::Data(summary.into_bytes()));

                    prev_processed_pdus = processed_pdus;
                    prev_graphics_updates = graphics_updates;
                    prev_response_frames = response_frames;
                    prev_ui_frame_batches = ui_frame_batches;
                    prev_ui_frame_updates = ui_frame_updates;
                    prev_ui_frame_bytes = ui_frame_bytes;
                    prev_input_events = input_events;
                    prev_input_batches = input_batches;
                }
            }

            maybe_clipboard_msg = async {
                if let Some(rx) = clipboard_rx {
                    rx.recv().await
                } else {
                    futures::future::pending().await
                }
            } => {
                if let Some(msg) = maybe_clipboard_msg {
                    // Obtain a reference to the registered CliprdrClient SVC processor
                    // and dispatch the OS clipboard event to the appropriate Cliprdr method.
                    let svc_result = match msg {
                        ClipboardMessage::SendInitiateCopy(formats) => {
                            if let Some(cliprdr) = active_stage.get_svc_processor_mut::<CliprdrClient>() {
                                cliprdr.initiate_copy(&formats).ok()
                            } else { None }
                        }
                        ClipboardMessage::SendFormatData(response) => {
                            if let Some(cliprdr) = active_stage.get_svc_processor_mut::<CliprdrClient>() {
                                cliprdr.submit_format_data(response).ok()
                            } else { None }
                        }
                        ClipboardMessage::SendInitiatePaste(format_id) => {
                            if let Some(cliprdr) = active_stage.get_svc_processor_mut::<CliprdrClient>() {
                                cliprdr.initiate_paste(format_id).ok()
                            } else { None }
                        }
                        ClipboardMessage::SendFileContentsRequest(request) => {
                            if let Some(cliprdr) = active_stage.get_svc_processor_mut::<CliprdrClient>() {
                                cliprdr.request_file_contents(request).ok()
                            } else { None }
                        }
                        ClipboardMessage::SendFileContentsResponse(response) => {
                            if let Some(cliprdr) = active_stage.get_svc_processor_mut::<CliprdrClient>() {
                                cliprdr.submit_file_contents(response).ok()
                            } else { None }
                        }
                        ClipboardMessage::SendInitiateFileCopy(files) => {
                            if let Some(cliprdr) = active_stage.get_svc_processor_mut::<CliprdrClient>() {
                                cliprdr.initiate_file_copy(files).inspect_err(|e| warn!("[CLIPRDR] file copy: {e:?}")).ok()
                            } else { None }
                        }
                        ClipboardMessage::Error(e) => {
                            warn!("[CLIPRDR] OS clipboard error: {}", e);
                            None
                        }
                    };

                    // Encode the SVC messages into a network frame and send it.
                    if let Some(messages) = svc_result {
                        match active_stage.process_svc_processor_messages(messages) {
                            Ok(frame) => {
                                if !frame.is_empty() {
                                    framed
                                        .write_all(&frame)
                                        .await
                                        .map_err(broken)?;
                                }
                            }
                            Err(e) => {
                                warn!("[CLIPRDR] process_svc_processor_messages error: {:?}", e);
                            }
                        }
                    }
                }
            }

            _ = clipboard_tick.tick() => {
                let messages = active_stage
                    .get_svc_processor_mut::<CliprdrClient>()
                    .and_then(|cliprdr| cliprdr.drive_timeouts().ok());
                if let Some(messages) = messages
                    && let Ok(frame) = active_stage.process_svc_processor_messages(messages)
                    && !frame.is_empty()
                {
                    framed.write_all(&frame).await.map_err(broken)?;
                }
            }

            size = wanted.settled() => {
                if size == desktop {
                    wanted.done();
                } else {
                    match active_stage.encode_resize(size.0.into(), size.1.into(), None, None) {
                        Some(Ok(frame)) => {
                            wanted.asked();
                            (login.width, login.height) = size;
                            info!("[RDP] 화면 크기 요청: {}x{}", size.0, size.1);
                            framed.write_all(&frame).await.map_err(broken)?;
                        }
                        Some(Err(e)) => {
                            wanted.done();
                            warn!("[RDP] 화면 크기를 요청하지 못했습니다: {e}");
                        }
                        // 서버가 아직 크기 변경을 받을 준비가 되지 않았거나 지원하지 않습니다.
                        None => wanted.later(),
                    }
                }
            }

            maybe_input = rx_from_ui.recv() => {
                let Some(input) = maybe_input else {
                    let _ = tx_from_worker.send(ConnectionEvent::Data(
                        b"\r\n[RDP] input channel closed; stopping RDP worker.\r\n".to_vec(),
                    ));
                    let _ = tx_from_worker.send(ConnectionEvent::Disconnected);
                    return Ok(());
                };

                let mut batch_size = 1usize;
                // Track last known lock-key state for pre-keydown sync.
                if let ConnectionInput::SyncKeyboardIndicators(ind) = &input {
                    last_indicators = Some(*ind);
                }
                presync_conflict_key_if_needed(
                    &input,
                    last_indicators,
                    &mut framed,
                    &mut active_stage,
                    &mut image,
                    &mut pending_rect,
                ).await;
                handle_rdp_input(input, &mut framed, &mut active_stage, &mut image,
                    &mut input_db, &mut pending_rect, &mut wanted).await?;
                // Drain any additional inputs that arrived concurrently.
                loop {
                    match rx_from_ui.try_recv() {
                        Ok(inp) => {
                            batch_size += 1;
                            if let ConnectionInput::SyncKeyboardIndicators(ind) = &inp {
                                last_indicators = Some(*ind);
                            }
                            presync_conflict_key_if_needed(
                                &inp,
                                last_indicators,
                                &mut framed,
                                &mut active_stage,
                                &mut image,
                                &mut pending_rect,
                            ).await;
                            handle_rdp_input(inp, &mut framed, &mut active_stage, &mut image,
                                &mut input_db, &mut pending_rect, &mut wanted).await?;
                        }
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Disconnected) => {
                            let _ = tx_from_worker.send(ConnectionEvent::Disconnected);
                            return Ok(());
                        }
                    }
                }

                input_events += batch_size;
                input_batches += 1;
                max_input_batch = max_input_batch.max(batch_size);
                pending_input_to_first_pdu_at = Some(Instant::now());

                if trace_enabled && batch_size >= 32 {
                    warn!("[RDP][METRICS] large local input burst: {} events", batch_size);
                }
            }

            pdu_result = framed.read_pdu() => {
                let (action, payload) = pdu_result
                    .map_err(broken)?;

                processed_pdus += 1;

                if let Some(start) = pending_input_to_first_pdu_at.take() {
                    last_input_to_pdu_ms = start.elapsed().as_millis();
                    worst_input_to_pdu_ms = worst_input_to_pdu_ms.max(last_input_to_pdu_ms);
                    if trace_enabled && last_input_to_pdu_ms >= 120 {
                        warn!(
                            "[RDP][METRICS] slow input->first-server-pdu: {} ms",
                            last_input_to_pdu_ms
                        );
                    }
                }

                // --- PDU trace -----------------------------------------------
                if let Some(log) = pdu_log.as_mut() {
                    match action {
                        Action::X224 => log_x224_pdu(log, processed_pdus, &payload),
                        Action::FastPath => log_fastpath_pdu(log, processed_pdus, &payload),
                    }
                }

                let outputs = match active_stage.process(&mut image, action, &payload, framed.last_read_at()) {
                    Ok(outputs) => outputs,
                    Err(e) => {
                        // IronRDP handles slow-path updates itself; if it rejects one,
                        // try to decode it as a bitmap update and send it directly.
                        if action == Action::X224 {
                            let mut frame_updates = try_handle_slowpath_bitmap(&payload);
                            if !frame_updates.is_empty() {
                                let turn = turns.wait().await;
                                // 이 그림은 `image`에 없으므로 앞서 모아 둔 영역 위에 그려야 합니다.
                                frame_updates.splice(0..0, take_update(&image, &mut pending_full, &mut pending_rect));
                                ui_frame_batches += 1;
                                ui_frame_updates += frame_updates.len();
                                ui_frame_bytes += frame_updates.iter().map(frame_update_byte_len).sum::<usize>();
                                let _ = tx_from_worker.send(ConnectionEvent::Frames(frame_updates, turn));
                            } else {
                                warn!("[RDP] unhandled PDU #{}: {:?} ({})", processed_pdus, action, e);
                            }
                        } else {
                            warn!("[RDP] unhandled PDU #{}: {:?} ({})", processed_pdus, action, e);
                        }
                        continue;
                    }
                };

                // GFX로 그리는 서버는 접속 중에도 화면 크기를 다시 정합니다.
                if let Some(size) = active_stage.take_graphics_output_reset()
                    && size != desktop
                {
                    desktop = size;
                    pending_full = true;
                }

                for out in outputs {
                    match out {
                        ActiveStageOutput::ResponseFrame(frame) => {
                            framed
                                .write_all(&frame)
                                .await
                                .map_err(broken)?;
                            response_frames += 1;
                        }
                        ActiveStageOutput::GraphicsUpdate(rect) => {
                            graphics_updates += 1;
                            pending_rect = Some(match pending_rect {
                                Some(prev) => merge_rect(prev, rect),
                                None => rect,
                            });
                        }
                        ActiveStageOutput::Terminate(reason) => {
                            let summary = format!(
                                "\r\n[RDP] terminated: {} (pdus={}, updates={}, responses={})\r\n",
                                reason.description(),
                                processed_pdus,
                                graphics_updates,
                                response_frames,
                            );
                            let _ = tx_from_worker.send(ConnectionEvent::Data(summary.into_bytes()));
                            let _ = tx_from_worker.send(ConnectionEvent::Disconnected);
                            return Ok(());
                        }
                        ActiveStageOutput::DeactivateAll => {
                            let mut cas = activation_factory.create();
                            let mut buf = WriteBuf::new();
                            loop {
                                if let ConnectionActivationState::Finalized {
                                    desktop_size,
                                    share_id,
                                    enable_server_pointer,
                                    pointer_software_rendering,
                                    static_channel_chunk_size,
                                    ..
                                } = cas.connection_activation_state() {
                                    if !active_stage.reactivate(
                                        activation_factory.io_channel_id(),
                                        activation_factory.user_channel_id(),
                                        share_id,
                                        enable_server_pointer,
                                        pointer_software_rendering,
                                        static_channel_chunk_size,
                                    ) {
                                        return Err(format!(
                                            "reactivation failed: invalid channel chunk size {static_channel_chunk_size}"
                                        ).into());
                                    }
                                    image = DecodedImage::new(
                                        PixelFormat::RgbA32, desktop_size.width, desktop_size.height,
                                    );
                                    pending_full = true;
                                    desktop = (desktop_size.width, desktop_size.height);
                                    break;
                                }
                                single_sequence_step(&mut framed, &mut cas, &mut buf)
                                    .await
                                    .map_err(|e| format!("reactivation step failed: {:?}", e))?;
                            }
                            // Session reactivated (e.g. login → desktop transition
                            // on servers that send DeactivateAll, such as Windows RDS).
                            info!("[RDP] session reactivated");
                            if let Some(ind) = last_indicators {
                                sync_keyboard_indicators(
                                    &mut framed, &mut active_stage, &mut image,
                                    &mut pending_rect, ind, "reactivation",
                                ).await;
                            }
                        }
                        ActiveStageOutput::ServerRedirection(_) => {
                            return Err("server requested a redirection, which is not supported".to_owned().into());
                        }
                        _ => {}
                    }
                }
            }
        }
    }
}

/// Sends a TS_SYNC_EVENT to synchronize local toggle-key states (NumLock, CapsLock, ScrollLock)
/// to the remote server.
async fn sync_keyboard_indicators(
    framed: &mut UpgradedFramed,
    active_stage: &mut ActiveStage,
    image: &mut DecodedImage,
    pending_rect: &mut Option<InclusiveRectangle>,
    indicators: KeyboardIndicators,
    reason: &str,
) {
    info!(
        "[RDP] sync_keyboard_indicators [{}]: NumLock={} CapsLock={} ScrollLock={}",
        reason, indicators.num_lock, indicators.caps_lock, indicators.scroll_lock,
    );
    let ev = synchronize_event(
        indicators.scroll_lock,
        indicators.num_lock,
        indicators.caps_lock,
        false,
    );
    if let Ok(outputs) = active_stage.process_fastpath_input(image, &[ev]) {
        for out in outputs {
            if let ActiveStageOutput::ResponseFrame(frame) = out {
                let _ = framed.write_all(&frame).await;
            } else if let ActiveStageOutput::GraphicsUpdate(rect) = out {
                *pending_rect = Some(match pending_rect.take() {
                    Some(prev) => merge_rect(prev, rect),
                    None => rect,
                });
            }
        }
    }
}

fn should_presync_keyboard_input(input: &ConnectionInput) -> bool {
    matches!(
        input,
        ConnectionInput::RemoteInput(RemoteInput::KeyboardScancode {
            code,
            down: true,
            ..
        }) if is_numlock_conflict_scancode(*code)
    )
}

async fn presync_conflict_key_if_needed(
    input: &ConnectionInput,
    last_indicators: Option<KeyboardIndicators>,
    framed: &mut UpgradedFramed,
    active_stage: &mut ActiveStage,
    image: &mut DecodedImage,
    pending_rect: &mut Option<InclusiveRectangle>,
) {
    if !should_presync_keyboard_input(input) {
        return;
    }

    if let Some(indicators) = last_indicators {
        sync_keyboard_indicators(
            framed,
            active_stage,
            image,
            pending_rect,
            indicators,
            "pre-keydown",
        )
        .await;
    }
}

async fn process_fastpath_events(
    framed: &mut UpgradedFramed,
    active_stage: &mut ActiveStage,
    image: &mut DecodedImage,
    pending_rect: &mut Option<InclusiveRectangle>,
    events: &[ironrdp::pdu::input::fast_path::FastPathInputEvent],
) -> Result<(), Stop> {
    if events.is_empty() {
        return Ok(());
    }

    if let Ok(outputs) = active_stage.process_fastpath_input(image, events) {
        for out in outputs {
            match out {
                ActiveStageOutput::ResponseFrame(frame) => {
                    framed
                        .write_all(&frame)
                        .await
                        .map_err(broken)?;
                }
                ActiveStageOutput::GraphicsUpdate(rect) => {
                    *pending_rect = Some(match pending_rect.take() {
                        Some(prev) => merge_rect(prev, rect),
                        None => rect,
                    });
                }
                _ => {}
            }
        }
    }

    Ok(())
}

/// Handle a single `ConnectionInput` event: write fastpath PDUs to the RDP framed stream.
async fn handle_rdp_input(
    input: ConnectionInput,
    framed: &mut UpgradedFramed,
    active_stage: &mut ActiveStage,
    image: &mut DecodedImage,
    db: &mut Database,
    pending_rect: &mut Option<InclusiveRectangle>,
    wanted: &mut WantedSize,
) -> Result<(), Stop> {
    match input {
        ConnectionInput::Resize { cols, rows } => {
            // 폭은 짝수여야 합니다.
            wanted.set(cols & !1, rows);
        }
        ConnectionInput::SyncKeyboardIndicators(indicators) => {
            sync_keyboard_indicators(framed, active_stage, image, pending_rect, indicators, "user-sync").await;
        }
        ConnectionInput::ReleaseAllModifiers => {
            for (code, extended) in [
                (0x2A, false), // Left Shift
                (0x36, false), // Right Shift
                (0x1D, false), // Left Ctrl
                (0x1D, true),  // Right Ctrl
                (0x38, false), // Left Alt
                (0x38, true),  // Right Alt
                (0x5B, true),  // Left Super
                (0x5C, true),  // Right Super
            ] {
                let sc = Scancode::from_u8(extended, code);
                let events = db.apply([Operation::KeyReleased(sc)]);
                process_fastpath_events(framed, active_stage, image, pending_rect, &events).await?;
            }
        }
        ConnectionInput::Shutdown => {
            return Ok(());
        }
        // 클립보드는 전용 채널이 맡습니다.
        ConnectionInput::Data(_)
        | ConnectionInput::Clipboard(_)
        | ConnectionInput::Break
        | ConnectionInput::SetLine(..) => {}
        ConnectionInput::RemoteInput(remote_input) => {
            let op_opt: Option<Operation> = match remote_input {
                RemoteInput::KeyboardScancode { code, extended, down } => {
                    let sc = Scancode::from_u8(extended, code);
                    Some(if down { Operation::KeyPressed(sc) } else { Operation::KeyReleased(sc) })
                }
                RemoteInput::KeyboardUnicode { codepoint, down } => {
                    char::from_u32(u32::from(codepoint)).map(|ch| {
                        if down { Operation::UnicodeKeyPressed(ch) } else { Operation::UnicodeKeyReleased(ch) }
                    })
                }
                RemoteInput::MouseMove { x, y } => {
                    Some(Operation::MouseMove(MousePosition { x, y }))
                }
                RemoteInput::MouseButton { button, down } => {
                    let mb = match button {
                        RemoteMouseButton::Left   => IrdpMouseButton::Left,
                        RemoteMouseButton::Right  => IrdpMouseButton::Right,
                        RemoteMouseButton::Middle => IrdpMouseButton::Middle,
                    };
                    Some(if down { Operation::MouseButtonPressed(mb) } else { Operation::MouseButtonReleased(mb) })
                }
                RemoteInput::MouseWheel { delta } => {
                    Some(Operation::WheelRotations(WheelRotations { is_vertical: true, rotation_units: delta }))
                }
                RemoteInput::MouseHorizontalWheel { delta } => {
                    Some(Operation::WheelRotations(WheelRotations { is_vertical: false, rotation_units: delta }))
                }
            };
            if let Some(op) = op_opt {
                let events = db.apply([op]);
                process_fastpath_events(framed, active_stage, image, pending_rect, &events).await?;
            }
        }
    }
    Ok(())
}

/// Decode an X224 frame as far as possible and write a human-readable summary
/// line (with timestamp) to `log`.  Never panics — decode failures are logged
/// as raw hex so no PDU is ever silently dropped from the trace.
fn log_x224_pdu(log: &mut std::fs::File, pdu_n: usize, frame: &[u8]) {
    use std::time::SystemTime;
    let ts = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);

    // Try to decode as MCS SendDataIndication
    let Ok(data_ctx) = ironrdp::pdu::mcs::decode_send_data_indication(frame) else {
        let _ = writeln!(log, "[{ts}] #{pdu_n} X224 <decode-fail: not SendDataIndication> raw={}", hex_head(frame, 32));
        return;
    };

    let channel_id = data_ctx.channel_id;

    let Ok(io_pdu) = decode_io_channel(data_ctx) else {
        // Non-IO channel (SVC data: rdpsnd, drdynvc, cliprdr, …)
        // Try to peek the first byte to hint at the PDU type for DRDYNVC.
        let dvc_hint = if frame.len() > 10 {
            let b0 = frame[10]; // first byte of SVC user-data after MCS header (rough estimate)
            format!(" dvc_b0=0x{b0:02X}")
        } else {
            String::new()
        };
        let _ = writeln!(log, "[{ts}] #{pdu_n} SVC ch={channel_id}{dvc_hint} raw={}", hex_head(frame, 32));
        return;
    };

    match io_pdu {
        IoChannelPdu::DeactivateAll(_) => {
            let _ = writeln!(log, "[{ts}] #{pdu_n} X224 ch={channel_id} ***DeactivateAll***");
        }
        IoChannelPdu::Data(ctx) => {
            let name = ctx.pdu.as_short_name();
            let detail = match &ctx.pdu {
                ShareDataPdu::SetKeyboardIndicators(raw) => {
                    format!("***SetKeyboardIndicators*** raw={}", hex_head(raw, 8))
                }
                ShareDataPdu::SaveSessionInfo(_) => "SaveSessionInfo".to_string(),
                ShareDataPdu::ServerSetErrorInfo(e) => format!("ServerSetErrorInfo {:?}", e),
                other => other.as_short_name().to_string(),
            };
            let _ = writeln!(log, "[{ts}] #{pdu_n} X224 ch={channel_id} {name} {detail}");
        }
        IoChannelPdu::MultitransportRequest(_) => {
            let _ = writeln!(log, "[{ts}] #{pdu_n} X224 ch={channel_id} MultitransportRequest");
        }
        IoChannelPdu::ServerRedirection(_) => {
            let _ = writeln!(log, "[{ts}] #{pdu_n} X224 ch={channel_id} ServerRedirection");
        }
    }
}

fn log_fastpath_pdu(log: &mut std::fs::File, pdu_n: usize, frame: &[u8]) {
    let ts = now_millis();
    let _ = writeln!(
        log,
        "[{ts}] #{pdu_n} FastPath len={} raw={}",
        frame.len(),
        hex_head(frame, 24)
    );
}

fn now_millis() -> u128 {
    use std::time::SystemTime;

    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn hex_head(data: &[u8], n: usize) -> String {
    data.iter().take(n).map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(" ")
}

fn try_handle_slowpath_bitmap(frame: &[u8]) -> Vec<FrameUpdate> {
    let mut updates = Vec::new();

    // Decode X224 → MCS SendDataIndication → ShareControl → ShareData
    let Ok(data_ctx) = ironrdp::pdu::mcs::decode_send_data_indication(frame) else {
        return updates;
    };
    let Ok(io_channel) = decode_io_channel(data_ctx) else {
        return updates;
    };

    let IoChannelPdu::Data(ctx) = io_channel else {
        return updates;
    };

    let ShareDataPdu::Update(raw_update) = ctx.pdu else {
        return updates;
    };

    // Slow-path Update PDU data: updateType(u16) + pad(u16) + updateData
    if raw_update.len() < 4 {
        return updates;
    }

    let update_type = u16::from_le_bytes([raw_update[0], raw_update[1]]);

    // 0x0001 = UPDATETYPE_BITMAP
    if update_type != 0x0001 {
        return updates;
    }

    // BitmapUpdateData::decode reads updateType + numberRectangles itself, pass full raw_update
    let mut cursor = ReadCursor::new(&raw_update);
    let Ok(bitmap_update) = BitmapUpdateData::decode(&mut cursor) else {
        return updates;
    };

    for bmp in &bitmap_update.rectangles {
        let src_w = bmp.width as usize;
        let src_h = bmp.height as usize;
        let rect_w = bmp.rectangle.width() as usize;
        let rect_h = bmp.rectangle.height() as usize;
        if rect_w == 0 || rect_h == 0 || src_w == 0 || src_h == 0 {
            continue;
        }

        let is_compressed = bmp
            .compression_flags
            .contains(Compression::BITMAP_COMPRESSION);

        let rgba = if is_compressed && bmp.bits_per_pixel == 32 {
            // RDP6 bitmap stream → RGB24 output (true R,G,B order, bottom-up) → RGBA (top-down)
            let mut buf = Vec::new();
            let mut decoder = ironrdp::graphics::rdp6::BitmapStreamDecoder::default();
            if decoder
                .decode_bitmap_stream_to_rgb24(bmp.bitmap_data, &mut buf, src_w, src_h)
                .is_ok()
            {
                rgb24_to_rgba_flip(&buf, src_w, src_h, rect_w, rect_h)
            } else {
                continue;
            }
        } else if is_compressed && bmp.bits_per_pixel == 16 {
            // RLE-compressed 16bpp → raw RGB565 pixels → RGBA (top-down)
            let mut buf = Vec::new();
            match ironrdp::graphics::rle::decompress(
                bmp.bitmap_data,
                &mut buf,
                src_w,
                src_h,
                bmp.bits_per_pixel as usize,
            ) {
                Ok(ironrdp::graphics::rle::RlePixelFormat::Rgb16) => {
                    rgb16_to_rgba_flip(&buf, src_w, src_h, rect_w, rect_h)
                }
                _ => continue,
            }
        } else if !is_compressed && bmp.bits_per_pixel == 32 {
            // Uncompressed 32bpp BGRX (bottom-up) → RGBA (top-down)
            bgrx_to_rgba_flip(bmp.bitmap_data, src_w, src_h, rect_w, rect_h)
        } else if !is_compressed && bmp.bits_per_pixel == 16 {
            // Uncompressed 16bpp RGB565 (bottom-up) → RGBA (top-down)
            rgb16_to_rgba_flip(bmp.bitmap_data, src_w, src_h, rect_w, rect_h)
        } else if is_compressed && bmp.bits_per_pixel == 24 {
            // RLE 24bpp → BGR byte order → RGBA (top-down)
            let mut buf = Vec::new();
            match ironrdp::graphics::rle::decompress(
                bmp.bitmap_data,
                &mut buf,
                src_w,
                src_h,
                bmp.bits_per_pixel as usize,
            ) {
                Ok(ironrdp::graphics::rle::RlePixelFormat::Rgb24) => {
                    bgr24_to_rgba_flip(&buf, src_w, src_h, rect_w, rect_h)
                }
                _ => continue,
            }
        } else {
            continue;
        };

        updates.push(FrameUpdate::Rect {
            x: bmp.rectangle.left,
            y: bmp.rectangle.top,
            width: bmp.rectangle.width(),
            height: bmp.rectangle.height(),
            rgba,
        });
    }

    updates
}

/// Convert RGB24 (R,G,B byte order from RDP6 decoder) to RGBA, flipping bottom-up → top-down.
/// src_w/src_h = source buffer dimensions (may include padding), rect_w/rect_h = output dimensions.
fn rgb24_to_rgba_flip(rgb24: &[u8], src_w: usize, src_h: usize, rect_w: usize, rect_h: usize) -> Vec<u8> {
    let src_stride = src_w * 3;
    let copy_w = rect_w.min(src_w);
    let copy_h = rect_h.min(src_h);
    let mut rgba = vec![0u8; rect_w * rect_h * 4];
    for y in 0..copy_h {
        let src_y = src_h - 1 - y; // bottom-up flip
        let src_row = src_y * src_stride;
        let dst_row = y * rect_w * 4;
        for x in 0..copy_w {
            let si = src_row + x * 3;
            let di = dst_row + x * 4;
            if si + 2 < rgb24.len() {
                rgba[di] = rgb24[si];         // R (src is already RGB)
                rgba[di + 1] = rgb24[si + 1]; // G
                rgba[di + 2] = rgb24[si + 2]; // B
                rgba[di + 3] = 255;           // A
            }
        }
    }
    rgba
}

/// Convert BGR24 (B,G,R byte order from RLE 24bpp) to RGBA, flipping bottom-up → top-down.
fn bgr24_to_rgba_flip(bgr24: &[u8], src_w: usize, src_h: usize, rect_w: usize, rect_h: usize) -> Vec<u8> {
    let src_stride = src_w * 3;
    let copy_w = rect_w.min(src_w);
    let copy_h = rect_h.min(src_h);
    let mut rgba = vec![0u8; rect_w * rect_h * 4];
    for y in 0..copy_h {
        let src_y = src_h - 1 - y;
        let src_row = src_y * src_stride;
        let dst_row = y * rect_w * 4;
        for x in 0..copy_w {
            let si = src_row + x * 3;
            let di = dst_row + x * 4;
            if si + 2 < bgr24.len() {
                rgba[di] = bgr24[si + 2];     // R (src is BGR)
                rgba[di + 1] = bgr24[si + 1]; // G
                rgba[di + 2] = bgr24[si];     // B
                rgba[di + 3] = 255;           // A
            }
        }
    }
    rgba
}

fn rgb16_to_rgba_flip(rgb16: &[u8], src_w: usize, src_h: usize, rect_w: usize, rect_h: usize) -> Vec<u8> {
    let src_stride = src_w * 2;
    let copy_w = rect_w.min(src_w);
    let copy_h = rect_h.min(src_h);
    let mut rgba = vec![0u8; rect_w * rect_h * 4];
    for y in 0..copy_h {
        let src_y = src_h - 1 - y;
        let src_row = src_y * src_stride;
        let dst_row = y * rect_w * 4;
        for x in 0..copy_w {
            let si = src_row + x * 2;
            let di = dst_row + x * 4;
            if si + 1 < rgb16.len() {
                let pixel = u16::from_le_bytes([rgb16[si], rgb16[si + 1]]);
                let r = ((pixel >> 11) & 0x1F) as u8;
                let g = ((pixel >> 5) & 0x3F) as u8;
                let b = (pixel & 0x1F) as u8;
                rgba[di] = (r << 3) | (r >> 2);
                rgba[di + 1] = (g << 2) | (g >> 4);
                rgba[di + 2] = (b << 3) | (b >> 2);
                rgba[di + 3] = 255;
            }
        }
    }
    rgba
}

fn bgrx_to_rgba_flip(bgrx: &[u8], src_w: usize, src_h: usize, rect_w: usize, rect_h: usize) -> Vec<u8> {
    let src_stride = src_w * 4;
    let copy_w = rect_w.min(src_w);
    let copy_h = rect_h.min(src_h);
    let mut rgba = vec![0u8; rect_w * rect_h * 4];
    for y in 0..copy_h {
        let src_y = src_h - 1 - y;
        let src_row = src_y * src_stride;
        let dst_row = y * rect_w * 4;
        for x in 0..copy_w {
            let si = src_row + x * 4;
            let di = dst_row + x * 4;
            if si + 3 < bgrx.len() {
                rgba[di] = bgrx[si + 2];     // R
                rgba[di + 1] = bgrx[si + 1]; // G
                rgba[di + 2] = bgrx[si];     // B
                rgba[di + 3] = 255;          // A
            }
        }
    }
    rgba
}

fn merge_rect(a: InclusiveRectangle, b: InclusiveRectangle) -> InclusiveRectangle {
    InclusiveRectangle {
        left: a.left.min(b.left),
        top: a.top.min(b.top),
        right: a.right.max(b.right),
        bottom: a.bottom.max(b.bottom),
    }
}

/// 모아 둔 갱신을 꺼냅니다. 화면 전체를 보내면 바뀐 영역은 그 안에 들어 있습니다.
fn take_update(image: &DecodedImage, full: &mut bool, rect: &mut Option<InclusiveRectangle>) -> Option<FrameUpdate> {
    let rect = rect.take();
    if std::mem::take(full) {
        let rgba = image.data().to_vec();
        return Some(FrameUpdate::Full { width: image.width(), height: image.height(), rgba });
    }
    rect_update_from_image(image, rect?)
}

fn rect_update_from_image(image: &DecodedImage, rect: InclusiveRectangle) -> Option<FrameUpdate> {
    let width = rect.width();
    let height = rect.height();

    if width == 0 || height == 0 {
        return None;
    }

    let stride = image.stride();
    let bpp = image.bytes_per_pixel();
    if bpp != 4 {
        return None;
    }

    let row_bytes = usize::from(width) * bpp;
    let mut packed = Vec::with_capacity(row_bytes * usize::from(height));
    let data = image.data();

    for y in rect.top..=rect.bottom {
        let start = usize::from(y) * stride + usize::from(rect.left) * bpp;
        let end = start + row_bytes;
        if end > data.len() {
            return None;
        }
        packed.extend_from_slice(&data[start..end]);
    }

    Some(FrameUpdate::Rect {
        x: rect.left,
        y: rect.top,
        width,
        height,
        rgba: packed,
    })
}

fn frame_update_byte_len(update: &FrameUpdate) -> usize {
    match update {
        FrameUpdate::Full { rgba, .. } => rgba.len(),
        FrameUpdate::Rect { rgba, .. } => rgba.len(),
    }
}

type TlsStream = ironrdp_tls::TlsStream<Stream>;
type UpgradedFramed = Framed<MovableTokioStream<TlsStream>>;

// ── GFX(그래픽 파이프라인) ──────────────────────────────────────────────

/// 서버에 알릴 GFX 기능입니다. 압축을 풀고 화면을 합치는 일은 [`GraphicsPipelineClient`]가 하며,
/// 결과는 `ActiveStage`가 원격 화면에 반영합니다.
///
/// H.264 해독기가 없으면 모든 버전에서 AVC를 쓰지 않겠다고 알립니다. AVC를 끌 수 없는 10.1은 넣지 않습니다.
struct GfxCapabilities {
    avc: bool,
}

impl GraphicsPipelineHandler for GfxCapabilities {
    fn capabilities(&self) -> Vec<CapabilitySet> {
        let off = !self.avc;
        let (mut v107, mut v104) = (CapabilitiesV107Flags::empty(), CapabilitiesV104Flags::empty());
        let (mut v103, mut v10) = (CapabilitiesV103Flags::empty(), CapabilitiesV10Flags::empty());
        let mut v81 = CapabilitiesV81Flags::empty();
        v107.set(CapabilitiesV107Flags::AVC_DISABLED, off);
        v104.set(CapabilitiesV104Flags::AVC_DISABLED, off);
        v103.set(CapabilitiesV103Flags::AVC_DISABLED, off);
        v10.set(CapabilitiesV10Flags::AVC_DISABLED, off);
        v81.set(CapabilitiesV81Flags::AVC420_ENABLED, self.avc);
        vec![
            CapabilitySet::V10_7 { flags: v107 },
            CapabilitySet::V10_6 { flags: v104 },
            CapabilitySet::V10_5 { flags: v104 },
            CapabilitySet::V10_4 { flags: v104 },
            CapabilitySet::V10_3 { flags: v103 },
            CapabilitySet::V10_2 { flags: v10 },
            CapabilitySet::V10 { flags: v10 },
            CapabilitySet::V8_1 { flags: v81 },
            CapabilitySet::V8 { flags: CapabilitiesV8Flags::empty() },
        ]
    }

    fn on_capabilities_confirmed(&mut self, caps: &CapabilitySet) {
        info!("[RDP] GFX 사용: {caps:?}");
    }
}

/// RemoteFX Progressive의 타일을 여러 스레드에서 풉니다. 큰 화면에서는 이 일이 가장 오래 걸립니다.
struct TileThreads(usize);

impl TileExecutor for TileThreads {
    fn run(&self, jobs: &mut [TileJob<'_>]) {
        // 타일 하나는 64×64픽셀입니다. 적으면 스레드를 만드는 시간이 더 듭니다.
        const FEWEST: usize = 16;
        let size = jobs.len().div_ceil(self.0).max(FEWEST);
        let mut parts = jobs.chunks_mut(size);
        let first = parts.next();
        std::thread::scope(|scope| {
            for part in parts {
                scope.spawn(|| part.iter_mut().for_each(TileJob::run));
            }
            first.into_iter().flatten().for_each(TileJob::run);
        });
    }
}

fn graphics_pipeline_client(decoder: Option<Box<dyn H264Decoder>>) -> GraphicsPipelineClient {
    let capabilities = Box::new(GfxCapabilities { avc: decoder.is_some() });
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().div_ceil(2)).min(8);
    // 서버가 화면을 여러 장으로 나누면 장마다 따로 압축하므로 해독기도 따로 씁니다.
    GraphicsPipelineClient::new(capabilities, decoder)
        .with_h264_decoder_factory(Box::new(|| h264::decoder((0, 0))))
        .with_progressive_tile_executor(Box::new(TileThreads(threads)))
}

// ─────────────────────────────────────────────────────────────────────────────

async fn connect(
    config: connector::Config,
    server_name: String,
    port: u16,
    gate: Option<(gateway::Gate, String, String)>,
    cliprdr_factory: Option<&(dyn CliprdrBackendFactory + Send)>,
    decoder: Option<Box<dyn H264Decoder>>,
    hooks: &Hooks,
) -> Result<(ConnectionResult, UpgradedFramed), Stop> {
    let (asking, paused) = watch::channel(false);
    let domain = config.domain.clone();
    let started = begin(config, (&server_name, port), gate.as_ref(), cliprdr_factory, decoder, hooks, &asking);
    let started = within_unless(CONNECT_LIMIT, paused, started).await?;
    let (mut connector, should_upgrade, tls_stream, tls_cert) = started;

    // 비밀번호를 보내기 전에 서버를 확인합니다. 사용자의 대답을 기다리므로 시간을 제한하지 않습니다.
    let der = tls_cert.to_der().map_err(|e| format!("인증서를 읽지 못했습니다: {e}"))?;
    let fingerprint = gateway::fingerprint(&der);
    let route = hooks.route.label();
    let trust = hooks.trust.via(&gate.map_or(route.clone(), |(gate, ..)| gate.gateway.after(&route)));
    trust.check(Kind::Rdp, &server_name, port, fingerprint, Recorded::None).await?;

    let server_public_key = ironrdp_tls::extract_tls_server_public_key(&tls_cert)
        .ok_or_else(|| "missing server public key in TLS certificate".to_string())?
        .to_owned();

    let upgraded = mark_as_upgraded(should_upgrade, &mut connector);

    // Phase 2: post-TLS finalization
    let mut upgraded_framed: UpgradedFramed = Framed::new(tls_stream);
    let mut network_client = ironrdp_tokio::reqwest::ReqwestNetworkClient::new();

    let finalize = async {
        connect_finalize(
            upgraded,
            connector,
            &mut upgraded_framed,
            &mut network_client,
            server_name.into(),
            server_public_key,
            None,
        )
        .await
        .map_err(|e| {
            warn!("[RDP] 로그인하지 못했습니다: {e:?}");
            login_error(&e, domain.as_deref())
        })?
        .into_connected()
        .map_err(|e| format!("connect_finalize failed: {}", e))
    };
    let connection_result = within(CONNECT_LIMIT, finalize).await?;

    Ok((connection_result, upgraded_framed))
}

/// 서버가 로그인을 거부한 이유를 사용자가 고칠 수 있는 말로 바꿉니다. 모르는 이유는 원래 오류를 붙여 알립니다.
fn login_error(error: &connector::ConnectorError, domain: Option<&str>) -> String {
    let status = match error.kind() {
        // NLA를 통과한 뒤에 서버가 거부했습니다.
        ConnectorErrorKind::AccessDenied => {
            return "이 계정에는 원격 데스크톱으로 접속할 권한이 없습니다.".to_owned();
        }
        ConnectorErrorKind::Credssp(e) => e.nstatus,
        _ => None,
    };
    let text = match status {
        Some(
            NStatusCode::LOGON_FAILURE
            | NStatusCode::NO_SUCH_USER
            | NStatusCode::WRONG_PASSWORD
            | NStatusCode::INVALID_ACCOUNT_NAME,
        ) => {
            let wrong = "사용자 이름이나 비밀번호가 맞지 않습니다.";
            // 회사 도메인으로 로그인할 때는 Microsoft 계정 안내가 맞지 않습니다.
            if domain.is_some_and(|d| !d.eq_ignore_ascii_case("MicrosoftAccount")) {
                return wrong.to_owned();
            }
            return format!(
                "{wrong} Microsoft 계정이면 사용자 이름을 MicrosoftAccount\\이메일로 쓰고, PIN이 아닌 계정 비밀번호를 입력하세요."
            );
        }
        Some(NStatusCode::PASSWORD_EXPIRED | NStatusCode::PASSWORD_MUST_CHANGE) => {
            "비밀번호가 만료됐거나 바꿔야 합니다. 서버에서 비밀번호를 바꾼 뒤 다시 접속하세요."
        }
        Some(NStatusCode::ACCOUNT_DISABLED) => "사용이 중지된 계정입니다.",
        Some(NStatusCode::ACCOUNT_LOCKED_OUT) => "로그인에 여러 번 실패해 계정이 잠겼습니다. 잠시 뒤에 다시 시도하세요.",
        // 비밀번호가 없는 계정도 여기에 해당합니다.
        Some(NStatusCode::ACCOUNT_RESTRICTION) => {
            "서버의 계정 제한 때문에 로그인할 수 없습니다. 비밀번호가 없는 계정으로는 접속할 수 없습니다."
        }
        Some(NStatusCode::INVALID_LOGON_HOURS) => "지금은 이 계정으로 로그인할 수 없는 시간입니다.",
        Some(NStatusCode::LOGON_TYPE_NOT_GRANTED) => "이 계정에는 원격 데스크톱으로 접속할 권한이 없습니다.",
        Some(code) => return format!("서버가 로그인을 거부했습니다(오류 코드 0x{:08X}).", code.0),
        None => return format!("RDP 로그인을 마치지 못했습니다: {}", error.report()),
    };
    text.to_owned()
}

/// 서버에 접속해 TLS를 시작합니다. 비밀번호는 아직 보내지 않습니다.
async fn begin(
    config: connector::Config,
    (server_name, port): (&str, u16),
    gate: Option<&(gateway::Gate, String, String)>,
    cliprdr_factory: Option<&(dyn CliprdrBackendFactory + Send)>,
    decoder: Option<Box<dyn H264Decoder>>,
    hooks: &Hooks,
    asking: &watch::Sender<bool>,
) -> Result<(connector::ClientConnector, ironrdp_tokio::ShouldUpgrade, TlsStream, x509_cert::Certificate), Failure> {
    let stream = match gate {
        Some((gate, user, password)) => gate.open(server_name, port, (user, password), hooks, asking).await?,
        None => hooks.route.open(server_name, port, &hooks.trust, &hooks.prompts, asking).await?,
    };
    // 서버가 기록에만 쓰는 값입니다. 다른 서버를 거치면 이 컴퓨터의 주소가 뜻이 없으므로 알리지 않습니다.
    let client_addr = std::net::SocketAddr::from(([0, 0, 0, 0], 0));

    let mut dynamic_channels =
        DrdynvcClient::new().with_dynamic_channel(DisplayControlClient::new(|_| Ok(Vec::new())));
    if config.support_dyn_vc_gfx_protocol {
        dynamic_channels = dynamic_channels.with_dynamic_channel(graphics_pipeline_client(decoder));
    }
    // xrdp는 재생하지 않는다고 알려도 소리를 보내고, 채널이 없으면 클립보드까지 맡는 chansrv가 죽습니다.
    // 그래서 소리를 껐을 때도 채널은 열고, 받을 수 있는 형식이 없다고 알립니다.
    let sound: Box<dyn RdpsndClientHandler> = match config.audio_playback_mode {
        Some(AudioPlaybackMode::Client) => Box::new(RdpsndBackend::new()),
        _ => Box::new(NoopRdpsndBackend),
    };
    let mut connector = connector::ClientConnector::new(config, client_addr)
        .with_static_channel(Rdpsnd::new(sound))
        .with_static_channel(dynamic_channels);

    if let Some(factory) = cliprdr_factory {
        connector = connector.with_static_channel(Cliprdr::new(factory.build_cliprdr_backend()));
    }

    // Phase 1: pre-TLS handshake
    let mut framed: ironrdp_tokio::TokioFramed<Stream> = Framed::new(stream);
    let should_upgrade = connect_begin(&mut framed, &mut connector)
        .await
        .map_err(|e| format!("connect_begin failed: {}", e))?;

    // TLS upgrade via ironrdp-tls (replaces manual tls_upgrade + NoCertificateVerification)
    let initial_stream = framed.into_inner_no_leftover();
    let (tls_stream, tls_cert) = ironrdp_tls::upgrade(initial_stream, server_name)
        .await
        .map_err(|e| format!("TLS upgrade failed: {}", e))?;

    Ok((connector, should_upgrade, tls_stream, tls_cert))
}

/// 서버에 알릴 PC 키보드의 종류, 세부 종류, 배열입니다.
///
/// 서버는 이 값으로 한/영과 한자 키를 해석합니다. 한국어 101키 A형(3)은 오른쪽 Alt가 한/영,
/// 오른쪽 Ctrl이 한자입니다. 세부 종류를 알 수 없으면 가장 흔한 A형으로 알립니다.
fn pc_keyboard() -> (KeyboardType, u32, u32) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyboardLayout, GetKeyboardType};
        const KOREAN: u32 = 0x0412;
        let (layout, kind, subtype) = unsafe { (GetKeyboardLayout(0) as usize, GetKeyboardType(0), GetKeyboardType(1)) };
        let layout = (layout & 0xffff) as u32;
        if layout == KOREAN {
            let subtype = if kind == 8 && (3..=6).contains(&subtype) { subtype as u32 } else { 3 };
            return (KeyboardType::KOREAN, subtype, KOREAN);
        }
        (KeyboardType::IBM_ENHANCED, 0, layout)
    }
    #[cfg(not(windows))]
    (KeyboardType::IBM_ENHANCED, 0, 0)
}

// `enable_audio_playback` is deprecated but still has to be initialized.
#[allow(deprecated)]
fn build_config(login: Login, options: &Options) -> connector::Config {
    let Login { user, password, width, height, .. } = login;
    let (domain, user) = split_domain(&user);
    let (domain, username) = (domain.map(str::to_owned), user.to_owned());
    let mut perf_flags = PerformanceFlags::empty();
    if options.font_smoothing {
        perf_flags |= PerformanceFlags::ENABLE_FONT_SMOOTHING;
    }
    if options.desktop_composition {
        perf_flags |= PerformanceFlags::ENABLE_DESKTOP_COMPOSITION;
    }

    let keyboard = pc_keyboard();
    // 표시하지 않으면 xrdp는 비밀번호를 받고도 로그인 창을 다시 띄웁니다.
    let autologon = !password.is_empty();

    connector::Config {
        credentials: Credentials::UsernamePassword { username, password },
        domain,
        enable_tls: true,
        enable_credssp: options.nla,
        enable_standard_rdp_security: false,
        keyboard_type: keyboard.0,
        keyboard_subtype: keyboard.1,
        keyboard_layout: keyboard.2,
        keyboard_functional_keys_count: 12,
        connection_type: ConnectionType::Lan,
        ime_file_name: String::new(),
        dig_product_id: String::new(),
        desktop_size: connector::DesktopSize {
            width,
            height,
        },
        bitmap: Some(BitmapConfig {
            lossy_compression: false,
            color_depth: options.color_depth,
            codecs: BitmapCodecs(vec![
                Codec {
                    id: 3, // CODEC_ID_REMOTEFX
                    property: CodecProperty::RemoteFx(RemoteFxContainer::ClientContainer(
                        RfxClientCapsContainer {
                            capture_flags: CaptureFlags::empty(),
                            caps_data: RfxCaps(RfxCapset(vec![RfxICap {
                                flags: RfxICapFlags::empty(),
                                entropy_bits: EntropyBits::Rlgr3,
                            }])),
                        },
                    )),
                },
            ]),
            drawing_orders: false,
        }),
        client_build: 0,
        client_name: CLIENT_NAME.to_owned(),
        client_dir: "C:\\Windows\\System32\\mstscax.dll".to_owned(),
        alternate_shell: String::new(),
        work_dir: String::new(),
        remote_application_mode: false,
        rail_support_level: RailSupportLevel::empty(),
        #[cfg(windows)]
        platform: MajorPlatformType::WINDOWS,
        #[cfg(target_os = "macos")]
        platform: MajorPlatformType::MACINTOSH,
        #[cfg(target_os = "ios")]
        platform: MajorPlatformType::IOS,
        #[cfg(target_os = "linux")]
        platform: MajorPlatformType::UNIX,
        #[cfg(target_os = "android")]
        platform: MajorPlatformType::ANDROID,
        #[cfg(target_os = "freebsd")]
        platform: MajorPlatformType::UNIX,
        #[cfg(target_os = "dragonfly")]
        platform: MajorPlatformType::UNIX,
        #[cfg(target_os = "openbsd")]
        platform: MajorPlatformType::UNIX,
        #[cfg(target_os = "netbsd")]
        platform: MajorPlatformType::UNIX,
        enable_server_pointer: false,
        request_data: None,
        autologon,
        enable_audio_playback: options.audio,
        audio_playback_mode: Some(if options.audio {
            AudioPlaybackMode::Client
        } else {
            AudioPlaybackMode::Disabled
        }),
        enable_audio_capture: false,
        redirect_multiple_audio_devices: false,
        pointer_software_rendering: true,
        performance_flags: perf_flags,
        desktop_scale_factor: 0,
        desktop_physical_size: None,
        desktop_orientation: None,
        device_scale_factor: None,
        monitor_layout: None,
        monitor_extended_layout: None,
        relative_mouse_input: false,
        hardware_id: None,
        license_cache: None,
        timezone_info: TimezoneInfo::default(),
        dynamic_time_zone: None,
        compression_type: None,
        multitransport_flags: None,
        support_dyn_vc_gfx_protocol: options.graphics_pipeline,
        rdp_version: RdpVersion::V5_PLUS,
    }
}

#[cfg(test)]
mod tests {
    use ironrdp_dvc::DvcProcessor as _;
    use ironrdp_egfx::pdu::GfxPdu;

    use super::*;

    #[test]
    fn the_domain_is_sent_apart_from_the_user() {
        let login = Login {
            host: "h".into(), port: 3389, user: r"CORP\kim".into(), password: "p".into(), width: 800, height: 600, gateway: None,
        };
        let config = build_config(login, &Options::from(&SettingsData::default()));
        assert_eq!(config.domain.as_deref(), Some("CORP"));
        let Credentials::UsernamePassword { username, .. } = config.credentials else { panic!() };
        assert_eq!(username, "kim");
    }

    #[test]
    fn a_new_size_sends_the_whole_screen_once() {
        let image = DecodedImage::new(PixelFormat::RgbA32, 8, 4);
        let area = InclusiveRectangle { left: 1, top: 1, right: 2, bottom: 3 };
        let (mut full, mut rect) = (true, Some(area.clone()));
        let update = take_update(&image, &mut full, &mut rect);
        assert!(matches!(update, Some(FrameUpdate::Full { width: 8, height: 4, rgba }) if rgba.len() == 128));
        assert!(take_update(&image, &mut full, &mut rect).is_none());
        let update = take_update(&image, &mut full, &mut Some(area));
        assert!(matches!(update, Some(FrameUpdate::Rect { x: 1, y: 1, width: 2, height: 3, rgba }) if rgba.len() == 24));
    }

    #[test]
    fn rejected_logins_are_explained() {
        use connector::sspi::{self, ErrorKind};

        let rejected = |code| {
            let e = sspi::Error::new_with_nstatus(ErrorKind::InvalidToken, "CredSSP server returned an error status", code);
            connector::ConnectorError::new("CredSSP", ConnectorErrorKind::Credssp(e))
        };
        let wrong = "사용자 이름이나 비밀번호가 맞지 않습니다.";
        let failure = rejected(NStatusCode::LOGON_FAILURE);
        assert_eq!(login_error(&failure, Some("CORP")), wrong);
        for domain in [None, Some("microsoftaccount")] {
            let text = login_error(&failure, domain);
            assert!(text.starts_with(wrong) && text.contains(r"MicrosoftAccount\이메일") && text.contains("PIN"), "{text}");
        }
        assert!(login_error(&rejected(NStatusCode::ACCOUNT_LOCKED_OUT), None).contains("잠겼습니다"));
        assert!(login_error(&rejected(NStatusCode::NO_LOGON_SERVERS), None).contains("0xC000005E"));
        let denied = connector::ConnectorError::new("CredSSP", ConnectorErrorKind::AccessDenied);
        assert!(login_error(&denied, None).contains("권한이 없습니다"));
        // 모르는 오류는 원래 내용을 남깁니다.
        let other = connector::ConnectorError::new("CredSSP", ConnectorErrorKind::Reason("뜻밖의 응답".into()));
        assert!(login_error(&other, None).contains("뜻밖의 응답"));
    }

    fn offered(decoder: Option<Box<dyn H264Decoder>>) -> Vec<CapabilitySet> {
        let messages = graphics_pipeline_client(decoder).start(1).unwrap();
        assert_eq!(messages.len(), 1);
        let encoded = ironrdp_core::encode_vec(messages[0].as_ref()).unwrap();
        let GfxPdu::CapabilitiesAdvertise(offered) = ironrdp_core::decode(&encoded).unwrap() else {
            panic!("GFX 기능 알림이 아닙니다.");
        };
        offered.0.iter().map(|set| set.parsed().unwrap().unwrap()).collect()
    }

    /// 해독기가 없는데 H.264를 쓰는 버전이 하나라도 남으면 서버가 앱이 풀 수 없는 화면을 보냅니다.
    #[test]
    fn h264_is_offered_only_with_a_decoder() {
        assert_eq!(offered(None), GfxCapabilities { avc: false }.capabilities());
        if let Some(decoder) = h264::decoder((1920, 1080)) {
            let offered = offered(Some(decoder));
            assert_eq!(offered, GfxCapabilities { avc: true }.capabilities());
            assert_eq!(offered[0], CapabilitySet::V10_7 { flags: CapabilitiesV107Flags::empty() });
        }
        assert!(h264::decoder((5120, 1440)).is_none());
    }
}
