//! RDP 클라이언트: ironrdp 0.19.

use crate::{Input, MouseButton, Session, Spec, Status};
use anyhow::{Context as _, anyhow};
use ironrdp::connector::{self, Credentials, connection_activation::ConnectionActivationState};
use ironrdp::graphics::image_processing::PixelFormat;
use ironrdp::input::{Database, MouseButton as RdpButton, MousePosition, Operation, Scancode, WheelRotations};
use ironrdp::pdu::gcc;
use ironrdp::pdu::geometry::Rectangle as _;
use ironrdp::pdu::rdp::capability_sets::{self, MajorPlatformType};
use ironrdp::pdu::rdp::client_info::{PerformanceFlags, TimezoneInfo};
use ironrdp::session::image::DecodedImage;
use ironrdp::session::{ActiveStageBuilder, ActiveStageOutput};
use ironrdp_tokio::{FramedWrite as _, TokioFramed, connect_begin, connect_finalize, mark_as_upgraded, single_sequence_step};
use std::sync::Arc;
use tokio::sync::mpsc;

#[allow(deprecated)]
fn config(user: String, password: String, w: u16, h: u16) -> anyhow::Result<connector::Config> {
    let autologon = !password.is_empty();
    // 시험 서버 crate가 켜는 QOI 계열은 디코더를 넣지 않았으므로 RemoteFX만 알립니다.
    let mut codecs = capability_sets::client_codecs_capabilities(&[]).map_err(|e| anyhow!(e))?;
    codecs.0.retain(|c| matches!(c.property, capability_sets::CodecProperty::RemoteFx(_)));
    Ok(connector::Config {
        desktop_size: connector::DesktopSize { width: w, height: h },
        monitor_layout: None,
        desktop_scale_factor: 0,
        desktop_physical_size: None,
        desktop_orientation: None,
        device_scale_factor: None,
        monitor_extended_layout: None,
        relative_mouse_input: false,
        enable_tls: true,
        enable_credssp: true,
        enable_standard_rdp_security: false,
        credentials: Credentials::UsernamePassword { username: user, password: password.into() },
        domain: None,
        client_build: 0,
        client_name: "ToposProto".into(),
        // 한국어 키보드. 서버가 한/영, 한자 키를 해석하는 기준입니다.
        keyboard_type: gcc::KeyboardType::KOREAN,
        keyboard_subtype: korean_subtype(),
        keyboard_functional_keys_count: 12,
        keyboard_layout: 0x0412,
        connection_type: gcc::ConnectionType::Lan,
        ime_file_name: String::new(),
        bitmap: Some(connector::BitmapConfig {
            lossy_compression: false,
            color_depth: 32,
            codecs,
            drawing_orders: false,
        }),
        dig_product_id: String::new(),
        client_dir: "C:\\Windows\\System32\\mstscax.dll".into(),
        alternate_shell: String::new(),
        work_dir: String::new(),
        remote_application_mode: false,
        rail_support_level: capability_sets::RailSupportLevel::empty(),
        platform: MajorPlatformType::WINDOWS,
        hardware_id: None,
        request_data: None,
        // 표시하지 않으면 xrdp는 비밀번호를 받고도 로그인 창을 다시 띄웁니다.
        autologon,
        enable_audio_playback: false,
        enable_audio_capture: false,
        redirect_multiple_audio_devices: false,
        audio_playback_mode: None,
        performance_flags: PerformanceFlags::ENABLE_FONT_SMOOTHING,
        license_cache: None,
        timezone_info: TimezoneInfo::default(),
        dynamic_time_zone: None,
        compression_type: None,
        enable_server_pointer: false,
        pointer_software_rendering: true,
        multitransport_flags: None,
        rdp_version: gcc::RdpVersion::V10_7,
        support_dyn_vc_gfx_protocol: false,
    })
}

pub(crate) async fn run(s: &Arc<Session>, mut rx: mpsc::UnboundedReceiver<Input>) -> anyhow::Result<()> {
    let Spec::Rdp { host, port, user, password, w, h } = s.spec.clone() else { return Err(anyhow!("RDP 설정이 아닙니다")) };
    let tcp = tokio::net::TcpStream::connect((host.as_str(), port)).await.context("RDP 접속")?;
    tcp.set_nodelay(true)?;
    let local = tcp.local_addr()?;
    let mut conn = connector::ClientConnector::new(config(user, password, w, h)?, local);
    let mut framed: TokioFramed<tokio::net::TcpStream> = TokioFramed::new(tcp);
    let upgrade = connect_begin(&mut framed, &mut conn).await.map_err(|e| anyhow!("connect_begin: {e:?}"))?;
    // 시제품은 인증서를 확인하지 않습니다. 제품에서는 확인 콜백을 써야 합니다.
    let (tls, cert) = ironrdp_tls::upgrade(framed.into_inner_no_leftover(), &host).await.context("TLS")?;
    let key = ironrdp_tls::extract_tls_server_public_key(&cert).context("서버 공개키 없음")?.to_owned();
    let upgraded = mark_as_upgraded(upgrade, &mut conn);
    let mut framed = TokioFramed::new(tls);
    let mut net = ironrdp_tokio::reqwest::ReqwestNetworkClient::new();
    let res = connect_finalize(upgraded, conn, &mut framed, &mut net, host.into(), key, None)
        .await
        .map_err(|e| anyhow!("connect_finalize: {e:?}"))?
        .into_connected()
        .map_err(|e| anyhow!("{e:?}"))?;

    let size = res.desktop_size;
    let factory = res.activation_factory.clone();
    let (io, uc) = (res.io_channel_id, res.user_channel_id);
    let mut stage = ActiveStageBuilder {
        static_channels: res.static_channels,
        user_channel_id: res.user_channel_id,
        io_channel_id: res.io_channel_id,
        message_channel_id: res.message_channel_id,
        share_id: res.share_id,
        compression_type: res.compression_type,
        enable_server_pointer: res.enable_server_pointer,
        pointer_software_rendering: res.pointer_software_rendering,
    }
    .build();
    let mut image = DecodedImage::new(PixelFormat::BgrA32, size.width, size.height);
    s.screen.lock().unwrap().resize(size.width as usize, size.height as usize);
    s.set_status(Status::Connected);

    let mut db = Database::new();
    loop {
        let outputs = tokio::select! {
            pdu = framed.read_pdu() => {
                let (action, payload) = pdu.context("RDP 수신")?;
                s.metrics.bytes.fetch_add(payload.len() as u64, std::sync::atomic::Ordering::Relaxed);
                match stage.process(&mut image, action, &payload, None) {
                    Ok(o) => o,
                    Err(e) => { log::warn!("RDP PDU 처리 실패: {e:?}"); continue }
                }
            }
            input = rx.recv() => {
                let events = match input {
                    None | Some(Input::Close) => return Ok(()),
                    Some(Input::ReleaseAll) => db.release_all(),
                    Some(i) => match operation(i) { Some(op) => db.apply([op]), None => continue },
                };
                stage.process_fastpath_input(&mut image, &events).map_err(|e| anyhow!("{e:?}"))?
            }
        };
        let mut drew = false;
        for out in outputs {
            match out {
                ActiveStageOutput::ResponseFrame(f) => framed.write_all(&f).await?,
                ActiveStageOutput::GraphicsUpdate(r) => {
                    let mut regions = stage.take_damage_regions();
                    if regions.is_empty() {
                        regions.push(r);
                    }
                    let mut scr = s.screen.lock().unwrap();
                    for r in regions {
                        let (x, y) = (r.left as usize, r.top as usize);
                        scr.blit(image.data(), image.stride(), x, y, x, y, r.width() as usize, r.height() as usize);
                    }
                    drew = true;
                }
                ActiveStageOutput::Terminate(reason) => return Err(anyhow!("서버가 연결을 끝냄: {reason}")),
                ActiveStageOutput::DeactivateAll => {
                    let mut seq = factory.create();
                    let mut buf = ironrdp::core::WriteBuf::new();
                    let size = loop {
                        if let ConnectionActivationState::Finalized {
                            desktop_size, share_id, static_channel_chunk_size, enable_server_pointer, pointer_software_rendering, ..
                        } = seq.connection_activation_state()
                        {
                            stage.reactivate(io, uc, share_id, enable_server_pointer, pointer_software_rendering, static_channel_chunk_size);
                            break desktop_size;
                        }
                        single_sequence_step(&mut framed, &mut seq, &mut buf).await.map_err(|e| anyhow!("재활성화: {e:?}"))?;
                    };
                    image = DecodedImage::new(PixelFormat::BgrA32, size.width, size.height);
                    s.screen.lock().unwrap().resize(size.width as usize, size.height as usize);
                    drew = true;
                }
                _ => {}
            }
        }
        if drew {
            s.count(0);
            s.notify();
        }
    }
}

fn operation(i: Input) -> Option<Operation> {
    Some(match i {
        Input::Key { scancode, extended, down, .. } => {
            let sc = Scancode::from_u8(extended, scancode);
            if down { Operation::KeyPressed(sc) } else { Operation::KeyReleased(sc) }
        }
        Input::MouseMove { x, y } => Operation::MouseMove(MousePosition { x, y }),
        Input::MouseButton { button, down } => {
            let b = match button {
                MouseButton::Left => RdpButton::Left,
                MouseButton::Middle => RdpButton::Middle,
                MouseButton::Right => RdpButton::Right,
            };
            if down { Operation::MouseButtonPressed(b) } else { Operation::MouseButtonReleased(b) }
        }
        Input::Wheel { delta } => Operation::WheelRotations(WheelRotations { is_vertical: true, rotation_units: delta }),
        _ => return None,
    })
}

/// 한국어 키보드의 세부 종류(3: 101키 A형, 4: B형, 5: C형, 6: 103키).
/// A형은 오른쪽 Alt가 한/영, 오른쪽 Ctrl이 한자이므로 서버에 PC의 실제 값을 알려야 합니다.
/// 원격 데스크톱 안에서 실행하면 0이 나올 수 있어, 알 수 없으면 가장 흔한 A형으로 봅니다.
fn korean_subtype() -> u32 {
    // 서버별 호환성을 비교할 때 값을 직접 지정합니다.
    if let Some(v) = std::env::var("TOPOS_RDP_KBD_SUBTYPE").ok().and_then(|v| v.parse().ok()) {
        return v;
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetKeyboardType;
        let (kind, sub) = unsafe { (GetKeyboardType(0), GetKeyboardType(1)) };
        log::info!("PC 키보드 종류 {kind}, 세부 종류 {sub}");
        if kind == 8 && (3..=6).contains(&sub) {
            return sub as u32;
        }
    }
    3
}
