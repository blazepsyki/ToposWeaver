// SPDX-License-Identifier: MIT OR Apache-2.0

//! 왼쪽에 이 컴퓨터, 오른쪽에 서버를 두는 전송 탭입니다. 터미널과 따로 연결하므로 터미널을 닫아도
//! 전송이 이어지고, 큰 파일을 보내도 터미널이 느려지지 않습니다.

use std::time::Duration;

use gpui::{prelude::*, *};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::dock::{BasePanel, Panel, PanelEvent, PanelState};
use gpui_component::notification::Notification;
use gpui_component::{ActiveTheme as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName;
use topos_core::profile::{Protocol, Target};
use topos_protocols::route::Route;
use topos_protocols::sftp::Sftp;
use topos_protocols::ssh::Client;

use crate::live::{self, Link, Place, Server};
use crate::pane::{Fs, Pane, PaneEvent, spawn};
use crate::store::{Store, store};
use crate::transfer::{self, Finished, Work};
use crate::{dialogs, edits, theme, workspace};

pub struct FilesTab {
    server: String,
    access: Server,
    link: Link,
    local: Entity<Pane>,
    remote: Entity<Pane>,
    /// 아래 단추가 적용될 쪽입니다.
    remote_active: bool,
    connection: Task<()>,
    _subs: Vec<Subscription>,
}

/// SSH 서버의 전송 탭을 엽니다. 같은 계정의 세션이 열려 있으면 비밀번호를 다시 묻지 않습니다.
pub fn open(place: Place, window: &mut Window, cx: &mut App) {
    live::with_ssh_login(place, window, cx, |server, cx| {
        workspace::with_workspace(cx, |workspace, window, cx| {
            let tab = cx.new(|cx| FilesTab::new(server, window, cx));
            workspace.add_view(tab, window, cx);
        });
    });
}

/// 화면만 보내는 VNC에서 파일을 보낼 때 씁니다. 같은 길로 가는 같은 주소의 SSH 세션을 저장했으면 그 설정을 씁니다.
pub fn open_for_host(host: &str, route: Route, window: &mut Window, cx: &mut App) {
    let label = route.label();
    let saved = store(cx).profiles.list().iter().find(|p| {
        matches!(&p.target, Target::Ssh { host: h, .. } if h.eq_ignore_ascii_case(host))
            && live::route(&p.via, cx).is_ok_and(|r| r.label() == label)
    });
    let new = || Target::Ssh { host: host.to_owned(), port: 22, user: String::new() };
    let place = saved.map(|p| Place::Profile(p.id)).unwrap_or_else(|| Place::New(new(), route));
    open(place, window, cx);
}

impl FilesTab {
    fn new(access: Server, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let local = cx.new(|cx| Pane::new(false, window, cx));
        let remote = cx.new(|cx| Pane::new(false, window, cx));
        local.update(cx, |pane, cx| pane.attach(Fs::Local, window, cx));
        let (transfers, edits) = (store(cx).transfers.clone(), store(cx).edits.clone());
        let subs = vec![
            cx.observe_global::<Store>(|_, cx| cx.notify()),
            cx.observe(&edits, |_, _, cx| cx.notify()),
            cx.observe(&transfers, |_, _, cx| cx.notify()),
            cx.subscribe_in(&transfers, window, |this, _, _: &Finished, window, cx| {
                for pane in [&this.local, &this.remote] {
                    pane.update(cx, |pane, cx| pane.refresh(window, cx));
                }
            }),
            cx.subscribe_in(&local, window, |this, _, e, window, cx| this.pane_event(false, e, window, cx)),
            cx.subscribe_in(&remote, window, |this, _, e, window, cx| this.pane_event(true, e, window, cx)),
        ];
        let mut this = Self {
            server: access.name.clone(),
            access,
            link: Link::Connecting,
            local,
            remote,
            remote_active: false,
            connection: Task::ready(()),
            _subs: subs,
        };
        this.connect(window, cx);
        this
    }

    fn connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.link = Link::Connecting;
        self.remote.update(cx, |pane, cx| pane.detach(cx));
        let Server { login, route, .. } = self.access.clone();
        let (trust, prompts) = (store(cx).trust.clone(), store(cx).prompts.clone());
        let opened = spawn(cx, async move {
            let client = Client::connect(login, route, trust, prompts).await?;
            let sftp = Sftp::open(&client).await?;
            Ok((client, sftp))
        });
        self.connection = cx.spawn_in(window, async move |this, cx| {
            let client = match opened.await {
                Ok((client, sftp)) => {
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.link = Link::Connected;
                        this.remote.update(cx, |pane, cx| pane.attach(Fs::Remote(sftp), window, cx));
                        cx.notify();
                    });
                    client
                }
                Err(e) => {
                    let _ = this.update(cx, |this, cx| {
                        this.link = Link::Ended(Some(e));
                        cx.notify();
                    });
                    return;
                }
            };
            while !client.is_closed() {
                cx.background_executor().timer(Duration::from_secs(1)).await;
            }
            let _ = this.update(cx, |this, cx| {
                this.link = Link::Ended(Some("서버와 연결이 끊겼습니다.".into()));
                this.remote.update(cx, |pane, cx| pane.detach(cx));
                cx.notify();
            });
        });
        cx.notify();
    }

    fn pane_event(&mut self, remote: bool, event: &PaneEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            PaneEvent::Copy => self.send(remote, false, window, cx),
            PaneEvent::Move => self.send(remote, true, window, cx),
            PaneEvent::Edit(entry) => {
                if let Some(fs) = self.remote.read(cx).fs().cloned() {
                    edits::open(self.access.clone(), &fs, entry.clone(), window, cx);
                }
            }
            PaneEvent::Switch => {
                let other = if remote { &self.local } else { &self.remote };
                window.focus(&other.focus_handle(cx), cx);
            }
            PaneEvent::DropRows(from) => {
                // 옆 패널처럼 이 탭 밖의 목록에서 온 것은 받지 않습니다.
                let other = if remote { &self.local } else { &self.remote };
                if *from == other.entity_id() {
                    self.send(!remote, false, window, cx);
                }
            }
            PaneEvent::DropFiles(paths) => {
                let remote_pane = self.remote.read(cx);
                match (remote, remote_pane.fs().cloned(), remote_pane.dir().cloned()) {
                    (true, Some(fs), Some(crate::pane::At::Remote(to))) => {
                        let work = Work::Upload { items: paths.clone(), to };
                        transfer::request(self.access.clone(), &fs, work, false, window, cx);
                    }
                    _ => window.push_notification(Notification::warning("서버로 보내려면 오른쪽 목록에 놓으십시오."), cx),
                }
            }
        }
    }

    /// 한쪽에서 고른 항목을 다른 쪽이 보고 있는 폴더로 보냅니다.
    fn send(&mut self, from_remote: bool, remove_source: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (from, to) = if from_remote { (&self.remote, &self.local) } else { (&self.local, &self.remote) };
        let rows = from.read(cx).selection();
        let fs = self.remote.read(cx).fs().cloned();
        let (Some(fs), Some(dir)) = (fs, to.read(cx).dir().cloned()) else { return };
        let Some(work) = Work::new(rows.clone(), &dir) else {
            let text = if rows.is_empty() { "보낼 항목을 먼저 고르십시오." } else { "받을 폴더를 먼저 여십시오." };
            return window.push_notification(Notification::warning(text), cx);
        };
        let server = self.access.clone();
        if !remove_source {
            return transfer::request(server, &fs, work, false, window, cx);
        }
        let (title, detail) = if from_remote {
            (format!("{}개 항목을 이 컴퓨터로 옮기겠습니까?", rows.len()), "다 받은 뒤 서버의 원본을 지웁니다.")
        } else {
            (format!("{}개 항목을 서버로 옮기겠습니까?", rows.len()), "다 보낸 뒤 이 컴퓨터의 원본을 휴지통으로 보냅니다.")
        };
        dialogs::confirm(title, detail, "옮기기", false, window, cx, move |window, cx| {
            transfer::request(server.clone(), &fs, work.clone(), true, window, cx);
        });
    }

    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let panel = cx.entity();
        let close = move |cx: &mut App| {
            let panel = panel.clone();
            cx.defer(move |cx| {
                workspace::with_workspace(cx, |workspace, window, cx| workspace.close_view(panel, window, cx));
            });
        };
        let running = store(cx).transfers.read(cx).running();
        if running == 0 || !store(cx).prefs.confirm_close {
            return close(cx);
        }
        let detail = "이 탭에서 시작한 전송이 끊깁니다. 전송 목록에서 이어서 전송할 수 있습니다.";
        dialogs::confirm(format!("전송 {running}개가 진행 중입니다. 탭을 닫겠습니까?"), detail, "닫기", true, window, cx, move |_, cx| {
            close(cx)
        });
    }

    fn keys(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let key = |name: &'static str, label: &'static str| Button::new(name).small().ghost().label(label);
        let pane = if self.remote_active { self.remote.clone() } else { self.local.clone() };
        let (rename, edit, mkdir, remove) = (pane.clone(), pane.clone(), pane.clone(), pane);
        h_flex()
            .flex_none()
            .flex_wrap()
            .px_2()
            .py_1()
            .gap_1()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(key("f2", "F2 이름 바꾸기").on_click(move |_, window, cx| rename.update(cx, |p, cx| p.rename(window, cx))))
            .when(self.remote_active, |keys| {
                keys.child(key("f4", "F4 편집").on_click(move |_, window, cx| edit.update(cx, |p, cx| p.edit(window, cx))))
            })
            .child(key("f5", "F5 복사").on_click(cx.listener(|this, _, window, cx| this.send(this.remote_active, false, window, cx))))
            .child(key("f6", "F6 이동").on_click(cx.listener(|this, _, window, cx| this.send(this.remote_active, true, window, cx))))
            .child(key("f7", "F7 새 폴더").on_click(move |_, window, cx| mkdir.update(cx, |p, cx| p.create_dir(window, cx))))
            .child(key("f8", "F8 지우기").on_click(move |_, window, cx| remove.update(cx, |p, cx| p.remove(window, cx))))
            .child(div().flex_1())
            .child(div().text_xs().text_color(cx.theme().muted_foreground).child(if self.remote_active {
                "서버 쪽에 적용 · Tab으로 전환"
            } else {
                "이 컴퓨터 쪽에 적용 · Tab으로 전환"
            }))
    }
}

impl EventEmitter<PanelEvent> for FilesTab {}

impl Focusable for FilesTab {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.local.focus_handle(cx)
    }
}

impl BasePanel for FilesTab {
    fn panel_name(&self) -> &'static str {
        "files"
    }

    fn closable(&self, _: &App) -> bool {
        false
    }

    fn dump(&self, _: &App) -> PanelState {
        PanelState::new(self.panel_name())
    }
}

impl Panel for FilesTab {
    fn title(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tab = cx.entity();
        h_flex()
            .gap_2()
            .child(Icon::new(IconName::ArrowLeftRight).xsmall().text_color(theme::protocol_color(Protocol::Ssh, cx)))
            .child(div().max_w_48().truncate().child(format!("파일: {}", self.server)))
            .child(workspace::tab_close(
                tab.entity_id().as_u64(),
                move |window, cx| tab.update(cx, |tab, cx| tab.request_close(window, cx)),
                cx,
            ))
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }
}

impl Render for FilesTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 주소 칸처럼 목록이 아닌 곳으로 포커스가 옮겨 가면 마지막에 쓰던 쪽을 유지합니다.
        if self.remote.focus_handle(cx).is_focused(window) {
            self.remote_active = true;
        } else if self.local.focus_handle(cx).is_focused(window) {
            self.remote_active = false;
        }
        let theme = cx.theme();
        let (muted, border, ring) = (theme.muted_foreground, theme.border, theme.ring);
        let side = |title: String, icon, active: bool| {
            h_flex()
                .flex_none()
                .px_2()
                .py_1()
                .gap_2()
                .text_sm()
                .border_b_2()
                .border_color(if active { ring } else { transparent_black() })
                .child(Icon::new(icon).small().text_color(muted))
                .child(div().flex_1().min_w_0().truncate().child(title))
        };
        let ended = match &self.link {
            Link::Connected => None,
            Link::Connecting | Link::Reconnecting(_) => Some((format!("{}에 연결하고 있습니다.", self.server), false)),
            Link::Ended(reason) => Some((reason.clone().unwrap_or_default(), true)),
        };
        v_flex()
            .size_full()
            .bg(theme.background)
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .border_r_1()
                            .border_color(border)
                            .child(side("이 컴퓨터".into(), IconName::HardDrive, !self.remote_active))
                            .child(div().flex_1().min_h_0().child(self.local.clone())),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(side(self.server.clone(), IconName::Server, self.remote_active))
                            .children(ended.map(|(text, ended)| {
                                h_flex().flex_none().p_2().gap_2().text_sm().child(div().flex_1().min_w_0().child(text)).when(
                                    ended,
                                    |row| {
                                        row.child(Button::new("again").small().primary().label("다시 연결").on_click(
                                            cx.listener(|this, _, window, cx| this.connect(window, cx)),
                                        ))
                                    },
                                )
                            }))
                            .child(div().flex_1().min_h_0().child(self.remote.clone())),
                    ),
            )
            .children(edits::list(cx))
            .children(transfer::list(cx))
            .child(self.keys(cx))
    }
}
