//! VNC 클라이언트: vnc-rs.

use crate::{Input, MouseButton, Session, Spec, Status};
use anyhow::{Context as _, anyhow};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use vnc::{ClientKeyEvent, ClientMouseEvent, PixelFormat, VncConnector, VncEncoding, VncEvent, X11Event};

/// Windows 가상 키를 X11 keysym으로 바꿉니다. 한/영과 한자는 전용 keysym이 있습니다.
pub fn keysym(vk: u16, extended: bool) -> Option<u32> {
    Some(match vk {
        0x15 => 0xFF31, // VK_HANGUL -> Hangul
        0x19 => 0xFF34, // VK_HANJA  -> Hangul_Hanja
        0x08 => 0xFF08,
        0x09 => 0xFF09,
        0x0D => if extended { 0xFF8D } else { 0xFF0D },
        0x1B => 0xFF1B,
        0x20 => 0x20,
        0x21..=0x28 => [0xFF55, 0xFF56, 0xFF57, 0xFF50, 0xFF51, 0xFF52, 0xFF53, 0xFF54][(vk - 0x21) as usize],
        0x2D => 0xFF63,
        0x2E => 0xFFFF,
        0x30..=0x39 => vk as u32,
        0x41..=0x5A => vk as u32 + 0x20,
        0x5B => 0xFFEB,
        0x5C => 0xFFEC,
        0x60..=0x69 => 0xFFB0 + (vk - 0x60) as u32,
        0x6A => 0xFFAA,
        0x6B => 0xFFAB,
        0x6D => 0xFFAD,
        0x6E => 0xFFAE,
        0x6F => 0xFFAF,
        0x70..=0x7B => 0xFFBE + (vk - 0x70) as u32,
        0x14 => 0xFFE5,
        0x10 | 0xA0 => 0xFFE1,
        0xA1 => 0xFFE2,
        0x11 => if extended { 0xFFE4 } else { 0xFFE3 },
        0x12 => if extended { 0xFFEA } else { 0xFFE9 },
        0xBA => 0x3B,
        0xBB => 0x3D,
        0xBC => 0x2C,
        0xBD => 0x2D,
        0xBE => 0x2E,
        0xBF => 0x2F,
        0xC0 => 0x60,
        0xDB => 0x5B,
        0xDC => 0x5C,
        0xDD => 0x5D,
        0xDE => 0x27,
        _ => return None,
    })
}

pub(crate) async fn run(s: &Arc<Session>, mut rx: mpsc::UnboundedReceiver<Input>) -> anyhow::Result<()> {
    let Spec::Vnc { host, port, password } = s.spec.clone() else { return Err(anyhow!("VNC 설정이 아닙니다")) };
    let tcp = tokio::net::TcpStream::connect((host.as_str(), port)).await.context("VNC 접속")?;
    tcp.set_nodelay(true)?;
    let vnc = VncConnector::new(tcp)
        .set_auth_method(async move { Ok(password) })
        .add_encoding(VncEncoding::Zrle)
        .add_encoding(VncEncoding::CopyRect)
        .add_encoding(VncEncoding::Raw)
        .add_encoding(VncEncoding::DesktopSizePseudo)
        .allow_shared(true)
        .set_pixel_format(PixelFormat::bgra())
        .build()?
        .try_start()
        .await?
        .finish()?;
    s.set_status(Status::Connected);

    let mut mouse = (0u16, 0u16, 0u8);
    let mut held: Vec<u32> = vec![];
    // 이전 요청에 대한 화면이 와야 다음 요청을 보내 밀림을 막습니다. 응답이 없으면 1초마다 다시 요청합니다.
    let mut retry = tokio::time::interval(Duration::from_secs(1));
    loop {
        tokio::select! {
            ev = vnc.recv_event() => {
                let mut next = Some(ev?);
                let mut drew = false;
                while let Some(ev) = next {
                    drew |= apply(s, ev)?;
                    next = vnc.poll_event().await?;
                }
                if drew {
                    s.notify();
                    vnc.input(X11Event::Refresh).await?;
                }
            }
            _ = retry.tick() => vnc.input(X11Event::Refresh).await?,
            input = rx.recv() => match input {
                None | Some(Input::Close) => break,
                Some(Input::Key { vk, extended, down, .. }) => {
                    if let Some(k) = keysym(vk, extended) {
                        held.retain(|h| *h != k);
                        if down { held.push(k) }
                        vnc.input(X11Event::KeyEvent(ClientKeyEvent { keycode: k, down })).await?;
                    }
                }
                Some(Input::ReleaseAll) => {
                    for k in held.drain(..) {
                        vnc.input(X11Event::KeyEvent(ClientKeyEvent { keycode: k, down: false })).await?;
                    }
                }
                Some(Input::MouseMove { x, y }) => {
                    (mouse.0, mouse.1) = (x, y);
                    pointer(&vnc, mouse).await?;
                }
                Some(Input::MouseButton { button, down }) => {
                    let bit = match button { MouseButton::Left => 1, MouseButton::Middle => 2, MouseButton::Right => 4 };
                    if down { mouse.2 |= bit } else { mouse.2 &= !bit }
                    pointer(&vnc, mouse).await?;
                }
                Some(Input::Wheel { delta }) => {
                    let bit = if delta > 0 { 8 } else { 16 };
                    pointer(&vnc, (mouse.0, mouse.1, mouse.2 | bit)).await?;
                    pointer(&vnc, mouse).await?;
                }
                Some(_) => {}
            }
        }
    }
    let _ = vnc.close().await;
    Ok(())
}

async fn pointer(vnc: &vnc::VncClient, m: (u16, u16, u8)) -> anyhow::Result<()> {
    vnc.input(X11Event::PointerEvent(ClientMouseEvent { position_x: m.0, position_y: m.1, bottons: m.2 })).await?;
    Ok(())
}

fn apply(s: &Session, ev: VncEvent) -> anyhow::Result<bool> {
    let mut scr = s.screen.lock().unwrap();
    match ev {
        VncEvent::SetResolution(r) => scr.resize(r.width as usize, r.height as usize),
        VncEvent::RawImage(r, data) => {
            let (w, h) = (r.width as usize, r.height as usize);
            scr.blit(&data, w * 4, 0, 0, r.x as usize, r.y as usize, w, h);
            s.count(data.len());
            return Ok(true);
        }
        VncEvent::Copy(d, r) => {
            scr.copy_within(r.x as usize, r.y as usize, d.x as usize, d.y as usize, d.width as usize, d.height as usize);
            return Ok(true);
        }
        VncEvent::Error(e) => return Err(anyhow!(e)),
        _ => {}
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::keysym;
    #[test]
    fn korean_and_common_keys() {
        assert_eq!(keysym(0x15, false), Some(0xFF31));
        assert_eq!(keysym(0x19, true), Some(0xFF34));
        assert_eq!(keysym(0x41, false), Some(b'a' as u32));
        assert_eq!(keysym(0x70, false), Some(0xFFBE));
        assert_eq!(keysym(0x25, true), Some(0xFF51));
        assert_eq!(keysym(0x2E, true), Some(0xFFFF));
    }
}
