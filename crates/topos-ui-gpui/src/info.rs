// SPDX-License-Identifier: MIT OR Apache-2.0

//! 마지막으로 쓴 세션의 정보를 보여 주는 오른쪽 패널입니다.

use gpui::{prelude::*, *};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName;
use topos_core::profile::{Protocol, Target};
use topos_core::session::Screen;
use topos_protocols::route::Hop;
use topos_protocols::trust::Kind;

use crate::live::{self, Link};
use crate::session_panel::protocol_badge;
use crate::store::{Store, store};
use crate::{editor, paint, workspace};

pub struct Info;

impl Info {
    pub fn new(cx: &mut Context<Self>) -> Self {
        cx.observe_global::<Store>(|_, cx| cx.notify()).detach();
        Self
    }
}

impl Render for Info {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let page = v_flex()
            .id("info")
            .size_full()
            .overflow_y_scroll()
            .p_3()
            .gap_3()
            .bg(cx.theme().sidebar)
            .child(div().text_sm().child("세션 정보"));
        let live = store(cx).active.and_then(|id| store(cx).live(id)).cloned();
        let Some(entity) = live else {
            return page.child(div().text_sm().text_color(muted).child("열린 세션이 없습니다."));
        };
        let live = entity.read(cx);
        let id = live.id;
        let protocol = live.protocol();
        let screen = match live.session.screen() {
            Screen::Terminal(t) => format!("{}칸 × {}줄", t.cols(), t.rows()),
            Screen::Remote { display, .. } => format!("{} × {}", display.width, display.height),
        };
        let (connected, status) = (live.link == Link::Connected, paint::status_text(live));
        let mut rows = vec![
            ("주소", live.target.address()),
            ("상태", if connected { format!("연결됨 {status}") } else { status }),
            ("화면 크기", screen),
        ];
        if let Some(t) = live.session.terminal() {
            rows.push(("이전 출력", format!("{}줄", t.history_len())));
            rows.extend(t.title().map(|title| ("프로그램이 정한 제목", title.to_owned())));
            rows.extend(live.session.recorder().map(|r| ("출력을 기록하는 파일", r.path().display().to_string())));
        }
        let via = live.target.path(&live.route.label());
        if !via.is_empty() {
            rows.insert(1, ("거치는 서버", via.clone()));
        }
        match protocol {
            Protocol::Ssh | Protocol::Rdp => {
                if let Target::Ssh { host, port, .. } | Target::Rdp { host, port, .. } = &live.target {
                    let (kind, label) =
                        if protocol == Protocol::Ssh { (Kind::Ssh, "서버 키 지문") } else { (Kind::Rdp, "인증서 지문") };
                    let saved = store(cx).trust.via(&via).saved(kind, host, *port);
                    // 저장한 것이 없는데 연결됐으면 known_hosts에 있던 키입니다.
                    let text = saved.or_else(|| connected.then(|| ".ssh/known_hosts의 키와 같음".into()));
                    rows.push((label, text.unwrap_or_else(|| "저장한 지문 없음".into())));
                }
            }
            Protocol::Telnet | Protocol::Vnc => {
                let last = matches!(live.route.0.last(), Some(Hop::Ssh(_)));
                rows.push(("암호화", if last { "경유 서버까지만 암호화" } else { "없음" }.into()));
            }
            Protocol::Serial | Protocol::Local => {}
        }
        if let Some(signals) = live.signals {
            let text = |signals: &[(&str, bool)]| {
                let text = signals.iter().map(|(name, on)| format!("{name} {}", if *on { "켜짐" } else { "꺼짐" }));
                text.collect::<Vec<_>>().join(", ")
            };
            let mut sent = vec![("DTR", signals.dtr)];
            sent.extend(signals.rts.map(|on| ("RTS", on)));
            rows.push(("보내는 신호", text(&sent)));
            rows.push(("받는 신호", signals.incoming.map_or("장치가 알려 주지 않음".into(), |s| text(&s))));
        }
        if let Link::Ended(Some(reason)) = &live.link {
            rows.push(("오류", reason.clone()));
        }
        let saved = live.profile.filter(|id| store(cx).profiles.get(*id).is_some());
        page.child(
            h_flex()
                .gap_2()
                .child(paint::status_dot(live, cx))
                .child(div().flex_1().min_w_0().truncate().child(live.name.clone()))
                .child(protocol_badge(protocol, cx)),
        )
        .children(rows.into_iter().map(|(label, value)| {
            v_flex()
                .child(div().text_xs().text_color(muted).child(label))
                .child(div().text_sm().child(value))
        }))
        .child(
            v_flex()
                .gap_2()
                .child(if live.is_open() {
                    let live = entity.clone();
                    Button::new("disconnect").small().icon(IconName::Unplug).label("끊기").on_click(move |_, _, cx| {
                        live.update(cx, |live, cx| live.disconnect(cx));
                    })
                } else {
                    let live = entity.clone();
                    Button::new("reconnect").small().primary().icon(IconName::RefreshCw).label("다시 연결").on_click(
                        move |_, window, cx| live::reconnect(&live, window, cx),
                    )
                })
                .children(live.can_break().then(|| {
                    let live = entity.clone();
                    Button::new("break").small().icon(IconName::Zap).label("Break 보내기").on_click(move |_, _, cx| {
                        live.read(cx).session.send_break();
                    })
                }))
                .child(match saved {
                    Some(profile) => Button::new("edit").small().icon(IconName::Pencil).label("세션 편집").on_click(
                        move |_, window, cx| editor::open(Some(profile), window, cx),
                    ),
                    None => {
                        let (target, via) = (live.target.clone(), live.via.clone());
                        Button::new("save").small().icon(IconName::Save).label("세션으로 저장").on_click(
                            move |_, window, cx| editor::save_as(target.clone(), via.clone(), window, cx),
                        )
                    }
                })
                .child(Button::new("close").small().ghost().icon(IconName::X).label("닫기").on_click(
                    move |_, window, cx| workspace::request_close(id, window, cx),
                )),
        )
    }
}
