// SPDX-License-Identifier: MIT OR Apache-2.0

//! SSH 터널을 만들고 켜고 끄는 패널입니다. 터널마다 따로 연결하므로 세션 탭을 닫아도 유지되고, 끊기면 다시
//! 연결합니다.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

use gpui::{prelude::*, *};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::checkbox::Checkbox;
use gpui_component::input::{Input, InputState};
use gpui_component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_component::notification::Notification;
use gpui_component::{ActiveTheme as _, Selectable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName;
use tokio::task::AbortHandle;
use topos_core::profile::Protocol;
use topos_core::tunnel::{Tunnel, TunnelKind, TunnelStore};
use topos_protocols::route::Account;
use topos_protocols::tunnel::{Access, Status, Traffic, keep};

use crate::store::{RightPanel, Store, change_prefs, store};
use crate::live::{self, Place, Server};
use crate::{dialogs, paint, workspace};

enum State {
    Connecting,
    Open,
    /// 이 이유로 끊겼고, 적힌 초가 지나면 다시 연결합니다.
    Waiting(String, u64),
    Ended(String),
}

struct Running {
    state: State,
    traffic: Arc<Traffic>,
    server: Server,
    worker: AbortHandle,
    _watch: Task<()>,
}

pub struct Tunnels {
    pub saved: TunnelStore,
    running: BTreeMap<u64, Running>,
}

impl Tunnels {
    pub fn new() -> Self {
        Self { saved: TunnelStore::load(TunnelStore::default_path()), running: BTreeMap::new() }
    }

    /// 켜져 있는 터널의 수입니다.
    pub fn open_count(&self) -> usize {
        self.running.values().filter(|r| !matches!(r.state, State::Ended(_))).count()
    }

    /// 켠 터널이 로그인할 때 쓰는 계정입니다.
    pub fn accounts(&self) -> impl Iterator<Item = Account> {
        self.running.values().flat_map(|Running { server: Server { login, route, .. }, .. }| {
            let (entry, key_file) = (login.entry(&route.label()), login.key_file.clone());
            let own = Account { entry, key_file, secrets: login.secrets.clone() };
            route.accounts().into_iter().chain([own])
        })
    }

    fn stop(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(running) = self.running.remove(&id) {
            running.worker.abort();
        }
        cx.notify();
    }

    /// `unattended`이면 앱을 시작하면서 켜는 것이므로 묻지 않습니다.
    fn start(&mut self, id: u64, server: Server, unattended: bool, cx: &mut Context<Self>) {
        self.stop(id, cx);
        let Some(tunnel) = self.saved.get(id).cloned() else { return };
        let traffic = Arc::new(Traffic::default());
        let access = Access {
            login: server.login.clone(),
            route: server.route.clone(),
            trust: store(cx).trust.clone(),
            prompts: store(cx).prompts.clone(),
        };
        let (name, count) = (tunnel.name.clone(), traffic.clone());
        let (report, mut reported) = tokio::sync::mpsc::unbounded_channel();
        let worker = store(cx).rt.spawn(keep(access, tunnel, unattended, count, move |status| _ = report.send(status)));
        let abort = worker.abort_handle();
        let watch = cx.spawn(async move |this, cx| {
            let set = |state: State, cx: &mut AsyncApp| {
                let _ = this.update(cx, |this, cx| {
                    if let Some(running) = this.running.get_mut(&id) {
                        running.state = state;
                    }
                    cx.notify();
                });
            };
            let mut opened = false;
            while let Some(status) = reported.recv().await {
                opened |= status == Status::Open;
                let state = match status {
                    Status::Open => State::Open,
                    Status::Waiting(reason, secs) => State::Waiting(reason, secs),
                };
                set(state, cx);
            }
            let reason = worker.await.unwrap_or_else(|e| e.to_string());
            set(State::Ended(reason.clone()), cx);
            if opened || unattended {
                cx.update(|cx| stopped(name, reason, cx));
            }
        });
        let running = Running { state: State::Connecting, traffic, server, worker: abort, _watch: watch };
        self.running.insert(id, running);
        cx.notify();
    }
}

/// 앱을 시작할 때 켜기로 한 터널을 켭니다. 켜지 못한 이유는 알림으로 보여 줍니다.
pub fn start_saved(cx: &mut App) {
    let tunnels = store(cx).tunnels.clone();
    let list = tunnels.read(cx).saved.list().iter().filter(|t| t.auto_start);
    let list: Vec<_> = list.map(|t| (t.id, t.name.clone(), t.session)).collect();
    for (id, name, session) in list {
        match live::known_ssh_login(session, cx) {
            Ok(server) => tunnels.update(cx, |t, cx| t.start(id, server, true, cx)),
            Err(e) => stopped(name, e, cx),
        }
    }
}

/// 사용자가 끄지 않은 터널이 꺼진 이유를 알립니다. 패널이 닫혀 있을 수 있습니다.
fn stopped(name: String, reason: String, cx: &mut App) {
    workspace::with_workspace(cx, move |_, window, cx| {
        let title = format!("터널 '{name}'이(가) 꺼졌습니다");
        // 누르면 터널 패널을 엽니다.
        let note = Notification::error(reason).title(title).autohide(false).on_click(|_, window, cx| {
            let result = change_prefs(cx, |p| p.right_side = Some(RightPanel::Tunnels));
            dialogs::report(result, window, cx);
        });
        window.push_notification(note, cx);
    });
}

fn toggle(id: u64, window: &mut Window, cx: &mut App) {
    let tunnels = store(cx).tunnels.clone();
    let on = tunnels.read(cx).running.get(&id).is_some_and(|r| !matches!(r.state, State::Ended(_)));
    if on {
        return tunnels.update(cx, |t, cx| t.stop(id, cx));
    }
    let Some(session) = tunnels.read(cx).saved.get(id).map(|t| t.session) else { return };
    if store(cx).profiles.get(session).is_none() {
        return edit(Some(id), window, cx);
    }
    live::with_ssh_login(Place::Profile(session), window, cx, move |server, cx| {
        tunnels.update(cx, |t, cx| t.start(id, server, false, cx));
    });
}

// ── 패널 ────────────────────────────────────────────────────────────────

pub struct TunnelsPanel;

impl TunnelsPanel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        cx.observe_global::<Store>(|_, cx| cx.notify()).detach();
        cx.observe(&store(cx).tunnels.clone(), |_, _, cx| cx.notify()).detach();
        Self
    }
}

fn row(tunnel: &Tunnel, running: Option<&Running>, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let id = tunnel.id;
    let server = store(cx).profiles.get(tunnel.session).map(|p| p.name.clone());
    let on = running.is_some_and(|r| !matches!(r.state, State::Ended(_)));
    let (tint, status) = match running {
        None => (theme.muted_foreground, "꺼짐".to_owned()),
        Some(r) => match &r.state {
            State::Connecting => (theme.warning, "연결 중".into()),
            State::Open if tunnel.kind == TunnelKind::Remote => (theme.success, "켜짐".into()),
            State::Open => {
                let (open, total) = (r.traffic.open.load(Relaxed), r.traffic.total.load(Relaxed));
                (theme.success, format!("켜짐 · 연결 {open}개 (모두 {total}개)"))
            }
            State::Waiting(reason, secs) => (theme.warning, format!("{reason} {secs}초 뒤 다시 연결합니다.")),
            State::Ended(reason) => (theme.danger, reason.clone()),
        },
    };
    let missing = server.is_none();
    v_flex()
        .id(("tunnel", id))
        .p_2()
        .gap_1()
        .rounded(theme.radius)
        .border_1()
        .border_color(theme.border)
        .child(
            h_flex()
                .gap_2()
                .child(div().flex_none().size_2().rounded_full().bg(tint))
                .child(paint::two_lines(tunnel.name.clone(), tunnel.route(), cx))
                .child(
                    Button::new(("toggle", id))
                        .xsmall()
                        .map(|b| if on { b.label("끄기") } else { b.primary().label("켜기") })
                        .on_click(move |_, window, cx| toggle(id, window, cx)),
                ),
        )
        .child(
            div()
                .text_xs()
                .text_color(if missing { theme.danger } else { theme.muted_foreground })
                .child(match server {
                    Some(name) => {
                        let auto = if tunnel.auto_start { " · 앱을 시작할 때 켬" } else { "" };
                        format!("{} · {name}{auto}", tunnel.kind.label())
                    }
                    None => "저장한 SSH 세션이 없습니다. 편집에서 다시 고르십시오.".into(),
                }),
        )
        .child(div().text_xs().text_color(tint).child(status))
        .context_menu(move |menu, _, _| {
            menu.item(
                PopupMenuItem::new("편집").icon(IconName::Pencil).on_click(move |_, window, cx| edit(Some(id), window, cx)),
            )
            .separator()
            .item(PopupMenuItem::new("삭제").icon(IconName::Trash).danger().on_click(move |_, window, cx| {
                let detail = "켜져 있으면 연결도 끊습니다.";
                dialogs::confirm("이 터널을 삭제하겠습니까?".into(), detail, "삭제", true, window, cx, move |window, cx| {
                    let tunnels = store(cx).tunnels.clone();
                    let result = tunnels.update(cx, |t, cx| {
                        t.stop(id, cx);
                        t.saved.remove(id)
                    });
                    dialogs::report(result, window, cx);
                });
            }))
        })
}

impl Render for TunnelsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tunnels = store(cx).tunnels.read(cx);
        let rows: Vec<_> = tunnels.saved.list().iter().map(|t| row(t, tunnels.running.get(&t.id), cx).into_any_element()).collect();
        let error = tunnels.saved.error().map(str::to_owned);
        let theme = cx.theme();
        v_flex()
            .size_full()
            .bg(theme.sidebar)
            .child(
                h_flex().flex_none().px_3().py_2().child(div().flex_1().text_sm().child("SSH 터널")).child(
                    Button::new("add").xsmall().ghost().icon(IconName::Plus).tooltip("새 터널").on_click(
                        |_, window, cx| edit(None, window, cx),
                    ),
                ),
            )
            .children(error.map(|e| {
                div().m_2().p_2().rounded(theme.radius).text_xs().bg(theme.danger.opacity(0.15)).child(format!(
                    "터널 파일을 읽지 못해 저장을 막았습니다. 파일을 고치거나 다른 곳으로 옮긴 뒤 앱을 다시 시작하십시오. {e}"
                ))
            }))
            .child(
                v_flex()
                    .id("tunnels")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_2()
                    .pb_2()
                    .gap_2()
                    .when(rows.is_empty(), |list| {
                        list.child(div().p_1().text_sm().text_color(theme.muted_foreground).child(
                            "저장한 터널이 없습니다. 오른쪽 위 단추로 만들고, 만든 뒤에는 오른쪽 단추 메뉴에서 편집합니다.",
                        ))
                    })
                    .children(rows),
            )
    }
}

// ── 편집 ────────────────────────────────────────────────────────────────

struct Editor {
    id: u64,
    kind: TunnelKind,
    session: u64,
    name: Entity<InputState>,
    listen_host: Entity<InputState>,
    listen_port: Entity<InputState>,
    target_host: Entity<InputState>,
    target_port: Entity<InputState>,
    auto_start: bool,
    error: Option<String>,
    scroll: ScrollHandle,
}

/// 고를 수 있는 SSH 세션입니다. 번호, 이름, 주소 순서이고 이름으로 정렬합니다.
pub fn ssh_sessions(cx: &App) -> Vec<(u64, String, String)> {
    let profiles = store(cx).profiles.list().iter().filter(|p| p.target.protocol() == Protocol::Ssh);
    let mut sessions: Vec<_> = profiles.map(|p| (p.id, p.name.clone(), p.target.address())).collect();
    sessions.sort_by_key(|(_, name, _)| name.to_lowercase());
    sessions
}

/// SSH 세션을 고르는 목록입니다. `sessions`는 [`ssh_sessions`]의 값입니다.
pub fn pick_session(
    sessions: Vec<(u64, String, String)>,
    chosen: u64,
    scroll: &ScrollHandle,
    cx: &App,
    choose: impl Fn(u64, &mut App) + Clone + 'static,
) -> AnyElement {
    let theme = cx.theme();
    let (active, hover, radius) = (theme.list_active, theme.list_hover, theme.radius);
    let none = sessions.is_empty();
    v_flex()
        .id("sessions")
        .max_h(px(140.))
        .overflow_y_scroll()
        .track_scroll(scroll)
        .p_1()
        .rounded(radius)
        .border_1()
        .border_color(theme.border)
        .children(sessions.into_iter().map(|(id, name, address)| {
            let (on, choose) = (chosen == id, choose.clone());
            h_flex()
                .id(("session", id))
                .px_2()
                .py_1()
                .gap_2()
                .rounded(radius)
                .cursor_pointer()
                .when(on, |r| r.bg(active))
                .when(!on, |r| r.hover(move |s| s.bg(hover)))
                .child(paint::two_lines(name, address, cx))
                .on_click(move |_, _, cx| choose(id, cx))
        }))
        .when(none, |list| {
            let text = "저장한 SSH 세션이 없습니다. 세션을 먼저 만드십시오.";
            list.child(div().p_1().text_sm().text_color(theme.muted_foreground).child(text))
        })
        .into_any_element()
}

fn edit(id: Option<u64>, window: &mut Window, cx: &mut App) {
    let old = id.and_then(|id| store(cx).tunnels.read(cx).saved.get(id).cloned());
    let title = if old.is_some() { "터널 편집" } else { "새 터널" };
    // 지금 쓰는 세션을 저장한 적이 있으면 그 세션을 먼저 골라 둡니다.
    let active = store(cx).active.and_then(|id| store(cx).live(id)).and_then(|l| l.read(cx).profile);
    let is_ssh = |id: &u64| store(cx).profiles.get(*id).is_some_and(|p| p.target.protocol() == Protocol::Ssh);
    let session = active.filter(is_ssh).unwrap_or(0);
    let t = old.unwrap_or(Tunnel {
        id: 0,
        name: String::new(),
        session,
        kind: TunnelKind::Local,
        listen_host: "127.0.0.1".into(),
        listen_port: 0,
        target_host: "127.0.0.1".into(),
        target_port: 0,
        auto_start: false,
    });
    let scroll = ScrollHandle::new();
    if let Some(ix) = ssh_sessions(cx).iter().position(|(id, ..)| *id == t.session) {
        scroll.scroll_to_item(ix);
    }
    let form = cx.new(|cx| {
        let mut input = |value: String, hint: &'static str| {
            cx.new(|cx| InputState::new(window, cx).default_value(value).placeholder(hint))
        };
        let port = |p: u16| if p == 0 { String::new() } else { p.to_string() };
        Editor {
            id: t.id,
            kind: t.kind,
            session: t.session,
            name: input(t.name, "비우면 주소를 이름으로 씁니다"),
            listen_host: input(t.listen_host, "127.0.0.1"),
            listen_port: input(port(t.listen_port), "예: 15432"),
            target_host: input(t.target_host, "예: 127.0.0.1"),
            target_port: input(port(t.target_port), "예: 5432"),
            auto_start: t.auto_start,
            error: None,
            scroll,
        }
    });
    window.open_dialog(cx, move |dialog, _, _| {
        dialog.w(px(560.)).overlay_closable(false).title(title).child(form.clone())
    });
}

impl Editor {
    fn tunnel(&self, cx: &App) -> Tunnel {
        let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_owned();
        let port = |input: &Entity<InputState>| text(input).parse().unwrap_or(0);
        let mut tunnel = Tunnel {
            id: self.id,
            name: text(&self.name),
            session: self.session,
            kind: self.kind,
            listen_host: text(&self.listen_host),
            listen_port: port(&self.listen_port),
            target_host: text(&self.target_host),
            target_port: port(&self.target_port),
            auto_start: self.auto_start,
        };
        if tunnel.name.is_empty() {
            tunnel.name = match self.kind {
                TunnelKind::Dynamic => format!("SOCKS {}", tunnel.listen_port),
                _ => format!("{}:{}", tunnel.target_host, tunnel.target_port),
            };
        }
        tunnel
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        if store(cx).profiles.get(self.session).is_none() {
            return self.error = Some("접속할 SSH 세션을 고르십시오.".into());
        }
        let tunnel = self.tunnel(cx);
        let id = tunnel.id;
        let tunnels = store(cx).tunnels.clone();
        let saved = tunnels.update(cx, |t, cx| {
            t.saved.save(tunnel)?;
            // 바꾼 값은 다시 켤 때 적용되므로 이전 값으로 켜진 터널은 끕니다.
            t.stop(id, cx);
            Ok(())
        });
        match saved {
            Ok(()) => window.close_dialog(cx),
            Err(e) => self.error = Some(e),
        }
    }
}

impl Render for Editor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let label = |text: &'static str| div().text_xs().text_color(muted).child(text);
        let address = |title: &'static str, host: &Entity<InputState>, port: &Entity<InputState>| {
            v_flex().gap_1().child(label(title)).child(
                h_flex().gap_2().child(div().flex_1().child(Input::new(host))).child(div().w_24().child(Input::new(port))),
            )
        };
        let (help, listen) = match self.kind {
            TunnelKind::Local => ("이 컴퓨터의 포트에 접속하면 서버를 거쳐 연결할 주소로 이어집니다.", "이 컴퓨터에서 여는 주소와 포트"),
            TunnelKind::Remote => ("서버의 포트에 접속하면 이 컴퓨터를 거쳐 연결할 주소로 이어집니다.", "서버에서 여는 주소와 포트"),
            TunnelKind::Dynamic => ("브라우저 등에 SOCKS5 프록시로 지정하면 서버를 거쳐 접속합니다.", "이 컴퓨터에서 여는 주소와 포트"),
        };
        let public = self.tunnel(cx).is_public();
        let this = cx.entity();
        let sessions = pick_session(ssh_sessions(cx), self.session, &self.scroll, cx, move |id, cx| {
            this.update(cx, |this, cx| {
                this.session = id;
                this.error = None;
                cx.notify();
            })
        });
        v_flex()
            .gap_3()
            .child(h_flex().gap_1().children(TunnelKind::ALL.map(|kind| {
                Button::new(kind.label()).small().ghost().label(kind.label()).selected(self.kind == kind).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.kind = kind;
                        cx.notify();
                    }),
                )
            })))
            .child(div().text_xs().text_color(muted).child(help))
            .child(
                v_flex()
                    .gap_1()
                    .child(label("접속할 SSH 세션"))
                    .child(sessions),
            )
            .child(address(listen, &self.listen_host, &self.listen_port))
            .when(public, |form| {
                form.child(div().text_xs().text_color(cx.theme().warning).child(
                    "127.0.0.1이 아니면 같은 네트워크의 다른 컴퓨터에서도 이 포트에 접속할 수 있습니다.",
                ))
            })
            .when(self.kind != TunnelKind::Dynamic, |form| {
                form.child(address("연결할 주소와 포트", &self.target_host, &self.target_port))
            })
            .child(v_flex().gap_1().child(label("이름")).child(Input::new(&self.name)))
            .child(
                v_flex()
                    .gap_1()
                    .child(Checkbox::new("auto-start").label("앱을 시작할 때 켜기").checked(self.auto_start).on_click(
                        cx.listener(|this, on: &bool, _, cx| {
                            this.auto_start = *on;
                            cx.notify();
                        }),
                    ))
                    .when(self.auto_start, |d| {
                        d.child(label("시작할 때는 묻지 않으므로, 개인키나 저장한 비밀번호로 로그인할 수 있어야 켜집니다."))
                    }),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().min_w_0().text_sm().text_color(cx.theme().danger).children(self.error.clone()))
                    .child(Button::new("cancel").ghost().label("취소").on_click(|_, window, cx| window.close_dialog(cx)))
                    .child(Button::new("save").primary().label("저장").on_click(
                        cx.listener(|this, _, window, cx| this.save(window, cx)),
                    )),
            )
    }
}
