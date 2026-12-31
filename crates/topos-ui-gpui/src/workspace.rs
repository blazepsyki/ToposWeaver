// SPDX-License-Identifier: MIT OR Apache-2.0

//! 주 창입니다. 양쪽 아이콘 줄, 접을 수 있는 옆 패널, 자유롭게 나누는 가운데 탭 영역으로 이루어집니다.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{prelude::*, *};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::dock::*;
use gpui_component::notification::Notification;
use gpui_component::{
    ActiveTheme as _, Icon, Placement, Root, Selectable as _, Sizable as _, TitleBar, WindowExt as _, h_flex, v_flex,
};
use gpui_kit_assets::IconName;
use topos_core::connection::Secrets;
use topos_core::files::data_dir;
use topos_core::profile::{Profile, Protocol, Target};
use topos_core::settings::SettingsData;

use crate::files::Files;
use crate::files_tab::FilesTab;
use crate::home::Home;
use crate::info::Info;
use crate::live::{self, Live, Open};
use crate::menu_bar::{self, MenuBar};
use crate::pane::SwitchPane;
use crate::session_panel::{BackTab, Copy, FindText, Interrupt, Paste, SessionPanel, Tab, hwnd};
use crate::settings_view::SettingsView;
use crate::sidebar::Sidebar;
use crate::status::Status;
use crate::store::{LeftPanel, RightPanel, Store, change_prefs, store};
use crate::tunnels::TunnelsPanel;
use crate::{dialogs, editor, edits, keyhook, layouts, paint, quick_open, theme, web_login};

actions!(
    workspace,
    [QuickOpen, NewSession, CloseTab, SplitRight, SplitDown, ToggleBroadcast, ToggleOverview, NextTab, PreviousTab]
);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-shift-p", QuickOpen, None),
        KeyBinding::new("ctrl-shift-n", NewSession, None),
        KeyBinding::new("ctrl-shift-w", CloseTab, None),
        KeyBinding::new("ctrl-shift-e", SplitRight, None),
        KeyBinding::new("ctrl-shift-o", SplitDown, None),
        KeyBinding::new("ctrl-shift-b", ToggleBroadcast, None),
        KeyBinding::new("ctrl-shift-a", ToggleOverview, None),
        KeyBinding::new("ctrl-tab", NextTab, None),
        KeyBinding::new("ctrl-shift-tab", PreviousTab, None),
        KeyBinding::new("ctrl-shift-c", Copy, Some("Session")),
        // 메뉴에는 나중에 정한 단축키가 보입니다.
        KeyBinding::new("shift-insert", Paste, Some("Session")),
        KeyBinding::new("ctrl-shift-v", Paste, Some("Session")),
        KeyBinding::new("ctrl-shift-f", FindText, Some("Session")),
        KeyBinding::new("ctrl-c", Interrupt, Some("Session")),
        KeyBinding::new("tab", Tab, Some("Session")),
        KeyBinding::new("shift-tab", BackTab, Some("Session")),
        KeyBinding::new("tab", SwitchPane, Some("Files")),
    ]);
}

#[derive(Clone, Copy)]
pub enum Arrange {
    Tabs,
    Columns,
    Rows,
    Grid,
}

const LOGO: &[u8] = include_bytes!("../../../assets/icons/ToposWeaver.svg");

pub struct Workspace {
    pub dock: Entity<DockArea>,
    _skin: Rc<DockSkin>,
    sidebar: Entity<Sidebar>,
    info: Entity<Info>,
    files: Entity<Files>,
    tunnels: Entity<TunnelsPanel>,
    status: Entity<Status>,
    menu: Entity<MenuBar>,
    /// 제목 줄의 로고입니다.
    logo: Arc<Image>,
    _questions: [Task<()>; 3],
    pub focus: FocusHandle,
    overview: bool,
    _tick: Task<()>,
    _focus_lost: Subscription,
}

/// 작업 공간의 창에서 `f`를 실행합니다. 별도 창에서 주 창을 바꿀 때 씁니다.
pub fn with_workspace(cx: &mut App, f: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>)) {
    let Some((workspace, window)) = store(cx).workspace.clone() else { return };
    let _ = window.update(cx, |_, window, cx| workspace.update(cx, |workspace, cx| f(workspace, window, cx)));
}

/// `focus`가 고른 곳에서 단축키와 같은 동작을 실행합니다. 동작이 작업 공간을 다시 쓰므로 `with_workspace` 안에서 부르면
/// 앱이 종료됩니다.
pub fn dispatch(action: &dyn Action, focus: impl FnOnce(&Workspace, &App) -> Option<FocusHandle>, cx: &mut App) {
    let Some((workspace, window)) = store(cx).workspace.clone() else { return };
    let _ = window.update(cx, |_, window, cx| {
        if let Some(focus) = workspace.upgrade().and_then(|w| focus(w.read(cx), cx)) {
            focus.dispatch_action(action, window, cx);
        }
    });
}

/// 주 창에 알립니다. 세션을 처리하는 중에도 부를 수 있습니다.
pub fn tell(note: Notification, cx: &mut App) {
    cx.defer(move |cx| with_workspace(cx, |_, window, cx| window.push_notification(note, cx)));
}

// ── 세션 열기와 닫기 ────────────────────────────────────────────────────

/// 저장한 세션을 엽니다. 필요하면 로그인 정보를 먼저 묻습니다.
pub fn open_profile(id: u64, window: &mut Window, cx: &mut App) {
    let Some(p) = store(cx).profiles.get(id).cloned() else { return };
    let Profile { name, target, options, via, .. } = p;
    let route = match live::route(&via, cx) {
        Ok(route) => route,
        Err(e) => return live::no_route(e, window, cx),
    };
    start(Open { name, target, profile: Some(id), options, via, route, secrets: Secrets::default(), gate: String::new(), keep: None, quiet: false }, window, cx);
}

/// 저장하지 않은 주소를 엽니다.
pub fn open_target(target: Target, window: &mut Window, cx: &mut App) {
    open_named(target.address(), target, window, cx);
}

pub fn open_named(name: String, target: Target, window: &mut Window, cx: &mut App) {
    let options: SettingsData = store(cx).settings.clone();
    let (via, route, secrets) = Default::default();
    start(Open { name, target, profile: None, options, via, route, secrets, gate: String::new(), keep: None, quiet: false }, window, cx);
}

/// 필요한 로그인 정보를 먼저 받고 새 탭에 연결합니다.
pub fn start(mut open: Open, window: &mut Window, cx: &mut App) {
    let handle = window.window_handle();
    // 보관한 비밀번호가 있으면 묻지 않습니다. SSH는 로그인하면서 필요할 때 찾습니다.
    let entry = live::entry(&open.target, &open.route).filter(|_| open.target.protocol() != Protocol::Ssh);
    if let Some(password) = entry.and_then(|entry| store(cx).vault.get(&entry)) {
        open.secrets = Secrets::password(password);
        return launch(open, None, handle, cx);
    }
    if open.target.needs_login() {
        dialogs::login(open.target.clone(), &open.route.label(), window, cx, move |entered, cx| {
            let secrets = Secrets::password(entered.password);
            launch(Open { target: entered.target, secrets, keep: entered.keep, ..open }, None, handle, cx);
        });
    } else {
        launch(open, None, handle, cx);
    }
}

/// 게이트웨이에 웹 로그인이 필요하면 `window`에서 먼저 받고 연결합니다. `after`가 있으면 그 탭 바로 뒤에 엽니다.
fn launch(open: Open, after: Option<u64>, window: AnyWindowHandle, cx: &mut App) {
    let (target, token) = (open.target.clone(), open.gate.clone());
    web_login::ensure(&target, token, window, cx, move |gate, cx| {
        let beside = after.or(store(cx).active);
        launch_beside(Open { gate, ..open }, beside, after.is_some(), cx);
    });
}

/// `id` 탭과 같은 곳에 하나 더 연결해 그 탭 바로 뒤에 넣습니다.
pub fn duplicate(id: u64, window: &mut Window, cx: &mut App) {
    let Some(live) = store(cx).live(id).cloned() else { return };
    let open = live.read(cx).again();
    if live.read(cx).needs_login {
        return start(open, window, cx);
    }
    launch(open, Some(id), window.window_handle(), cx);
}

/// `beside` 세션의 묶음에서 바로 뒤나(`next`) 맨 뒤에 탭을 엽니다.
fn launch_beside(open: Open, beside: Option<u64>, next: bool, cx: &mut App) {
    if let Some(id) = open.profile {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        if let Err(e) = cx.global_mut::<Store>().profiles.update(id, |p| p.last_used = Some(now)) {
            log::warn!("최근 접속 시각을 저장하지 못했습니다: {e}");
        }
    }
    with_workspace(cx, |workspace, window, cx| {
        workspace.set_overview(false, window, cx);
        let viewport = workspace.remote_viewport(window, cx);
        let live = live::open(open, viewport, cx);
        let ix = beside.filter(|_| next).and_then(|id| workspace.tab_index(id, cx)).map(|at| at + 1);
        workspace.add_session(live, beside, ix, window, cx);
    });
}

/// 연결 중인 세션이면 확인을 받고 닫습니다.
pub fn request_close(id: u64, window: &mut Window, cx: &mut App) {
    let Some(live) = store(cx).live(id).cloned() else { return };
    let live = live.read(cx);
    if !live.is_open() || !store(cx).prefs.confirm_close {
        return cx.defer(move |cx| close_now(id, cx));
    }
    let name = live.name.clone();
    window.open_alert_dialog(cx, move |alert, _, _| {
        alert
            .confirm()
            .title(format!("'{name}' 연결을 끊고 닫겠습니까?"))
            .description("실행 중인 프로그램이 종료될 수 있습니다. 설정에서 이 확인을 끌 수 있습니다.")
            .ok_text("끊고 닫기")
            .cancel_text("취소")
            .on_ok(move |_, _, cx| {
                cx.defer(move |cx| close_now(id, cx));
                true
            })
    });
}

pub fn close_now(id: u64, cx: &mut App) {
    let detached = cx.global_mut::<Store>().detached.remove(&id);
    cx.global_mut::<Store>().full_from_tab.remove(&id);
    if let Some(window) = detached {
        let _ = window.update(cx, |_, window, _| window.remove_window());
    }
    with_workspace(cx, |workspace, window, cx| {
        workspace.remove_session(id, window, cx);
        live::close(id, cx);
        workspace.keep_home(window, cx);
    });
}

/// 누른 탭과 같은 묶음에서 닫을 탭들입니다.
#[derive(Clone, Copy, PartialEq)]
pub enum Near {
    Others,
    Right,
    All,
}

/// `id` 세션의 탭 묶음에서 여러 탭을 닫습니다. 끊기는 연결이 있으면 한 번만 확인합니다.
pub fn close_near(id: u64, near: Near, window: &mut Window, cx: &mut App) {
    let Some(workspace) = store(cx).workspace.as_ref().and_then(|(w, _)| w.upgrade()) else { return };
    let (mut sessions, mut views, mut sending) = (Vec::new(), Vec::new(), false);
    for panel in workspace.read(cx).near(id, near, cx) {
        match panel.view().downcast::<SessionPanel>() {
            Ok(session) => sessions.push(session.read(cx).id),
            Err(view) => {
                sending |= view.clone().downcast::<FilesTab>().is_ok();
                views.push(view);
            }
        }
    }
    let connected = sessions.iter().filter(|id| store(cx).live(**id).is_some_and(|live| live.read(cx).is_open())).count();
    let running = if sending { store(cx).transfers.read(cx).running() } else { 0 };
    let close = move |cx: &mut App| {
        let (sessions, views) = (sessions.clone(), views.clone());
        cx.defer(move |cx| {
            let hidden = near == Near::Others || store(cx).active.is_some_and(|active| sessions.contains(&active));
            with_workspace(cx, |workspace, window, cx| {
                for view in views {
                    workspace.remove_view(view, window, cx);
                }
            });
            for id in sessions {
                close_now(id, cx);
            }
            with_workspace(cx, |workspace, window, cx| workspace.keep_home(window, cx));
            if hidden && near != Near::All {
                reveal(id, cx);
            }
        });
    };
    let open = open_text(&[("연결", connected), ("파일 전송", running)]);
    if open.is_empty() || !store(cx).prefs.confirm_close {
        return close(cx);
    }
    let detail = "실행 중인 프로그램이 종료될 수 있습니다. 설정에서 이 확인을 끌 수 있습니다.";
    dialogs::confirm(format!("{open}를 끊고 닫겠습니까?"), detail, "끊고 닫기", false, window, cx, move |_, cx| close(cx));
}

/// `연결 2개, 터널 1개`처럼 적습니다. 없는 것은 뺍니다.
fn open_text(counts: &[(&str, usize)]) -> String {
    let open: Vec<_> = counts.iter().filter(|(_, n)| *n > 0).map(|(name, n)| format!("{name} {n}개")).collect();
    open.join(", ")
}

/// 열린 세션을 앞으로 가져옵니다.
pub fn reveal(id: u64, cx: &mut App) {
    if let Some(window) = store(cx).detached.get(&id).copied() {
        let _ = window.update(cx, |_, window, _| window.activate_window());
        return;
    }
    with_workspace(cx, |workspace, window, cx| {
        workspace.set_overview(false, window, cx);
        if let Some(panel) = workspace.session(id, cx) {
            let focus = panel.read(cx).focus_handle(cx);
            workspace.dock.update(cx, |dock, cx| dock.select_panel(panel.entity_id().into(), window, cx));
            window.focus(&focus, cx);
        }
    });
}

// ── 별도 창 ─────────────────────────────────────────────────────────────

struct Detached(Entity<SessionPanel>);

impl Render for Detached {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().bg(cx.theme().background).text_color(cx.theme().foreground).child(self.0.clone())
    }
}

/// 탭을 별도 창으로 옮깁니다. 연결은 그대로이며, 창을 닫으면 탭으로 돌아옵니다.
pub fn detach(id: u64, cx: &mut App) {
    if store(cx).detached.contains_key(&id) {
        return;
    }
    if let Some(live) = take_tab(id, cx) {
        open_detached(live, None, cx);
    }
}

/// 별도 창으로 옮길 세션의 탭을 치웁니다.
fn take_tab(id: u64, cx: &mut App) -> Option<Entity<Live>> {
    let live = store(cx).live(id).cloned()?;
    with_workspace(cx, |workspace, window, cx| {
        workspace.remove_session(id, window, cx);
        workspace.keep_home(window, cx);
    });
    Some(live)
}

/// 전체 화면을 켜거나 끕니다. 탭에서 켰으면 끌 때 탭으로 돌아가고, 별도 창에서 켰으면 그 창으로 돌아갑니다.
pub fn toggle_full(id: u64, cx: &mut App) {
    if let Some(window) = store(cx).detached.get(&id).copied() {
        if !store(cx).full_from_tab.contains(&id) {
            let _ = window.update(cx, |_, window, _| window.toggle_fullscreen());
            return;
        }
        attach(id, cx);
        if !store(cx).background {
            with_workspace(cx, |_, window, _| window.activate_window());
        }
        return;
    }
    let mut display = None;
    with_workspace(cx, |_, window, cx| display = window.display(cx).map(|d| d.id()));
    if let Some(live) = take_tab(id, cx) {
        cx.global_mut::<Store>().full_from_tab.insert(id);
        let bounds = Bounds::centered(display, size(px(1000.), px(680.)), cx);
        open_window(live, WindowBounds::Fullscreen(bounds), display, cx);
    }
}

/// 이 창에서 쓰는 세션의 전체 화면을 켜거나 끕니다.
pub fn toggle_full_in(target: isize, cx: &mut App) {
    let windows: Vec<_> = store(cx).detached.iter().map(|(id, window)| (*id, *window)).collect();
    let detached = windows.into_iter().find(|(_, window)| window.update(cx, |_, w, _| hwnd(w)).ok() == Some(target));
    let mut id = detached.map(|(id, _)| id);
    if id.is_none() {
        with_workspace(cx, |workspace, window, cx| {
            let focused = workspace.sessions(cx).into_iter().find(|p| p.read(cx).focus_handle(cx).is_focused(window));
            id = focused.filter(|_| hwnd(window) == target).map(|p| p.read(cx).id);
        });
    }
    if let Some(id) = id {
        toggle_full(id, cx);
    }
}

/// 세션을 별도 창에서 엽니다. `bounds`가 없으면 화면 가운데에 둡니다.
pub fn open_detached(live: Entity<Live>, bounds: Option<WindowBounds>, cx: &mut App) {
    let centered = || WindowBounds::Windowed(Bounds::centered(None, size(px(1000.), px(680.)), cx));
    let bounds = bounds.unwrap_or_else(centered);
    open_window(live, bounds, None, cx);
}

fn open_window(live: Entity<Live>, bounds: WindowBounds, display_id: Option<DisplayId>, cx: &mut App) {
    let id = live.read(cx).id;
    let options = WindowOptions {
        window_bounds: Some(bounds),
        display_id,
        titlebar: Some(TitlebarOptions {
            title: Some(format!("{} - ToposWeaver", live.read(cx).name).into()),
            ..Default::default()
        }),
        focus: !store(cx).background,
        inactive_frame_interval: None,
        ..Default::default()
    };
    cx.open_window(options, move |window, cx| {
        let panel = cx.new(|cx| SessionPanel::new(live, true, window, cx));
        cx.global_mut::<Store>().detached.insert(id, Window::window_handle(window));
        window.focus(&panel.read(cx).focus_handle(cx), cx);
        window.on_window_should_close(cx, move |_, cx| {
            cx.defer(move |cx| attach(id, cx));
            false
        });
        let view = cx.new(|_| Detached(panel));
        cx.new(|cx| Root::new(view, window, cx))
    })
    .detach();
}

/// 별도 창의 세션을 탭으로 되돌립니다.
pub fn attach(id: u64, cx: &mut App) {
    let Some(old) = cx.global_mut::<Store>().detached.remove(&id) else { return };
    cx.global_mut::<Store>().full_from_tab.remove(&id);
    let _ = old.update(cx, |_, window, _| window.remove_window());
    let Some(live) = store(cx).live(id).cloned() else { return };
    with_workspace(cx, |workspace, window, cx| workspace.add_session(live, None, None, window, cx));
}

// ── 작업 공간 ───────────────────────────────────────────────────────────

pub fn tab_close<F>(id: u64, close: F, cx: &App) -> impl IntoElement + use<F>
where
    F: Fn(&mut Window, &mut App) + 'static,
{
    let hover = cx.theme().secondary_active;
    div()
        .id(("close-tab", id))
        .flex_none()
        .p_0p5()
        .rounded_sm()
        .hover(move |s| s.bg(hover))
        .child(Icon::new(IconName::X).xsmall())
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            close(window, cx);
        })
}

/// 시작 화면과 설정 탭의 닫기 단추입니다.
pub fn view_close<P: Panel>(cx: &mut Context<P>) -> impl IntoElement + use<P> {
    let panel = cx.entity();
    let id = panel.entity_id().as_u64();
    let close = move |_: &mut Window, cx: &mut App| {
        let panel = panel.clone();
        cx.defer(move |cx| with_workspace(cx, |workspace, window, cx| workspace.close_view(panel, window, cx)));
    };
    tab_close(id, close, cx)
}

impl Workspace {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (dock, skin) = DockSkin::dock_area("main", None, window, cx);
        skin.set_panel_style(PanelStyle::TabBar, cx);
        skin.set_toggle_button_visible(false, cx);
        dock.update(cx, |dock, cx| dock.set_center_emptiable(true, window, cx));
        cx.global_mut::<Store>().workspace = Some((cx.weak_entity(), Window::window_handle(window)));
        // 연결 시간과 미리보기를 갱신합니다.
        let tick = cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_secs(1)).await;
                let refresh = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                    layouts::remember(this, window, cx);
                    // 연결 시간과 터널의 연결 수가 바뀝니다.
                    this.info.update(cx, |_, cx| cx.notify());
                    this.tunnels.update(cx, |_, cx| cx.notify());
                    if this.overview {
                        cx.notify();
                    }
                };
                if this.update_in(cx, refresh).is_err() {
                    break;
                }
            }
        });
        cx.observe_global::<Store>(|_, cx| cx.notify()).detach();
        let mut questions = cx.global_mut::<Store>().questions.take();
        let notices = std::mem::take(&mut cx.global_mut::<Store>().notices);
        let questions = cx.spawn_in(window, async move |_, cx| {
            if !notices.is_empty() {
                let text = format!("{}\n\n자료 폴더: {}", notices.join("\n\n"), data_dir().display());
                let note = Notification::warning(text).title("설정을 읽거나 저장할 수 없습니다").autohide(false);
                let _ = cx.update(|window, cx| window.push_notification(note, cx));
            }
            let _ = cx.update(|window, cx| {
                if let Some(left) = edits::clean() {
                    window.push_notification(left, cx);
                }
            });
            while let Some(question) = async { questions.as_mut()?.recv().await }.await {
                let _ = cx.update(|window, cx| dialogs::trust(question, window, cx));
            }
        });
        let mut asked = cx.global_mut::<Store>().asked.take();
        let prompts = cx.spawn_in(window, async move |_, cx| {
            while let Some(prompt) = async { asked.as_mut()?.recv().await }.await {
                let _ = cx.update(|window, cx| dialogs::prompt(prompt, window, cx));
            }
        });
        let mut failures = cx.global_mut::<Store>().vault_failures.take();
        let failures = cx.spawn_in(window, async move |_, cx| {
            while let Some(text) = async { failures.as_mut()?.recv().await }.await {
                let note = Notification::error(text).title("비밀번호를 보관하지 못했습니다");
                let _ = cx.update(|window, cx| window.push_notification(note, cx));
            }
        });
        let this = Self {
            dock,
            _skin: skin,
            sidebar: cx.new(|cx| Sidebar::new(window, cx)),
            info: cx.new(Info::new),
            files: cx.new(|cx| Files::new(window, cx)),
            tunnels: cx.new(TunnelsPanel::new),
            status: cx.new(Status::new),
            menu: cx.new(|_| MenuBar::new()),
            logo: Arc::new(Image::from_bytes(ImageFormat::Svg, LOGO.to_vec())),
            _questions: [questions, prompts, failures],
            focus: cx.focus_handle(),
            overview: false,
            _tick: tick,
            // 포커스를 가진 화면이 사라져도 단축키를 쓸 수 있게 합니다. 대화 상자의 포커스는 Root가 되돌립니다.
            _focus_lost: cx.on_focus_lost(window, |this, window, cx| {
                if !window.has_active_dialog(cx) {
                    window.focus(&this.focus, cx);
                }
            }),
        };
        this.keep_home(window, cx);
        window.focus(&this.focus, cx);
        window.on_window_should_close(cx, confirm_quit);
        this
    }

    pub fn panels(&self, cx: &App) -> Vec<Arc<dyn gpui_component::dock::BasePanelView>> {
        let dock = self.dock.read(cx);
        let ids = dock.layout(DockPlacement::Center).into_iter().flat_map(|tree| tree.panels());
        ids.filter_map(|id| dock.panel(id).cloned()).collect()
    }

    fn sessions(&self, cx: &App) -> Vec<Entity<SessionPanel>> {
        self.panels(cx).into_iter().filter_map(|p| p.view().downcast().ok()).collect()
    }

    fn session(&self, id: u64, cx: &App) -> Option<Entity<SessionPanel>> {
        self.sessions(cx).into_iter().find(|p| p.read(cx).id == id)
    }

    /// 마지막으로 쓴 세션의 탭입니다.
    pub fn active(&self, cx: &App) -> Option<Entity<SessionPanel>> {
        self.session(store(cx).active?, cx)
    }

    /// 새 원격 화면이 들어갈 자리의 픽셀 크기입니다.
    pub fn remote_viewport(&self, window: &Window, cx: &App) -> (u16, u16) {
        // 탭 줄과 도구 띠의 높이, 양쪽 테두리의 너비입니다.
        const TAB_AND_BAR: f32 = 61.;
        const BORDERS: f32 = 2.;
        let area = self.dock.read(cx).bounds().size;
        let device = |v: f32| (v * window.scale_factor()).clamp(640., 8192.) as u16;
        (device(f32::from(area.width) - BORDERS), device(f32::from(area.height) - TAB_AND_BAR))
    }

    /// `beside` 세션이 있는 탭 묶음에 넣고, 없으면 첫 묶음에 넣습니다. `ix`가 없으면 맨 뒤에 둡니다.
    fn add_session(
        &mut self,
        live: Entity<Live>,
        beside: Option<u64>,
        ix: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let node = beside.and_then(|id| self.session(id, cx)).and_then(|p| self.node_of(p.entity_id(), cx));
        let panel = cx.new(|cx| SessionPanel::new(live, false, window, cx));
        let focus = panel.read(cx).focus_handle(cx);
        self.dock.update(cx, |dock, cx| {
            let id: PanelId = panel.entity_id().into();
            dock.add_panel_view(panel_handle(panel), DockPlacement::Center, None, window, cx);
            if let Some(node) = node {
                dock.move_panel(id, InsertTarget::Tabs { node, ix, activate: true }, window, cx);
            }
            dock.select_panel(id, window, cx);
        });
        window.focus(&focus, cx);
    }

    fn node_of(&self, panel: EntityId, cx: &App) -> Option<NodeId> {
        self.dock.read(cx).layout(DockPlacement::Center)?.find_panel_node(panel.into())
    }

    fn remove_session(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(panel) = self.session(id, cx) {
            self.dock.update(cx, |dock, cx| dock.remove_panel(panel, window, cx));
        }
    }

    /// 탭이 하나도 없으면 시작 화면을 보여 줍니다.
    fn keep_home(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.panels(cx).is_empty() {
            self.show(Home::new, window, cx);
        }
    }

    /// 시작 화면이나 설정처럼 하나만 있는 탭을 보여 주고, 없으면 만듭니다.
    fn show<P: Panel>(
        &self,
        create: impl FnOnce(&mut Window, &mut Context<P>) -> P,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let found = self.panels(cx).into_iter().find_map(|p| p.view().downcast::<P>().ok());
        let panel = found.unwrap_or_else(|| cx.new(|cx| create(window, cx)));
        let focus = panel.read(cx).focus_handle(cx);
        self.put(panel, window, cx);
        window.focus(&focus, cx);
    }

    /// 새 탭을 추가하고 앞으로 가져옵니다.
    pub fn add_view<P: Panel>(&mut self, panel: Entity<P>, window: &mut Window, cx: &mut Context<Self>) {
        self.set_overview(false, window, cx);
        let focus = panel.read(cx).focus_handle(cx);
        self.put(panel, window, cx);
        window.focus(&focus, cx);
    }

    fn put<P: Panel>(&self, panel: Entity<P>, window: &mut Window, cx: &mut Context<Self>) {
        self.dock.update(cx, |dock, cx| {
            let id: PanelId = panel.entity_id().into();
            dock.add_panel_view(panel_handle(panel), DockPlacement::Center, None, window, cx);
            dock.select_panel(id, window, cx);
        });
    }

    pub fn close_view<P: Panel>(&mut self, panel: Entity<P>, window: &mut Window, cx: &mut Context<Self>) {
        self.dock.update(cx, |dock, cx| dock.remove_panel(panel, window, cx));
        self.keep_home(window, cx);
    }

    /// 세션이 아닌 탭을 뺍니다.
    fn remove_view(&self, view: AnyView, window: &mut Window, cx: &mut Context<Self>) {
        self.dock.update(cx, |dock, cx| {
            let view = match view.downcast::<Home>() {
                Ok(home) => return dock.remove_panel(home, window, cx),
                Err(view) => view,
            };
            match view.downcast::<SettingsView>() {
                Ok(settings) => dock.remove_panel(settings, window, cx),
                Err(view) => {
                    if let Ok(files) = view.downcast::<FilesTab>() {
                        dock.remove_panel(files, window, cx);
                    }
                }
            }
        });
    }

    /// 마지막으로 쓴 탭을 옆으로 나눕니다.
    fn split(&mut self, placement: Placement, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = store(cx).active {
            self.split_tab(id, placement, window, cx);
        }
    }

    pub fn split_tab(&mut self, id: u64, placement: Placement, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = self.session(id, cx) else { return };
        let Some(node) = self.node_of(panel.entity_id(), cx) else { return };
        self.dock.update(cx, |dock, cx| dock.split_at(node, panel.entity_id().into(), placement, window, cx));
    }

    /// 활성 탭을 옆으로 나눌 수 있는지입니다. 묶음에 탭이 둘 이상 있어야 합니다.
    pub fn can_split(&self, cx: &App) -> bool {
        store(cx).active.is_some_and(|id| !self.near(id, Near::Others, cx).is_empty())
    }

    /// `id` 세션과 같은 묶음에 있는 탭들입니다.
    pub fn near(&self, id: u64, near: Near, cx: &App) -> Vec<Arc<dyn gpui_component::dock::BasePanelView>> {
        let Some((panels, at)) = self.group(id, cx) else { return Vec::new() };
        let wanted = panels.into_iter().enumerate().filter(|(i, _)| match near {
            Near::Others => *i != at,
            Near::Right => *i > at,
            Near::All => true,
        });
        wanted.filter_map(|(_, id)| self.dock.read(cx).panel(id).cloned()).collect()
    }

    fn tab_index(&self, id: u64, cx: &App) -> Option<usize> {
        self.group(id, cx).map(|(_, at)| at)
    }

    /// `id` 세션이 있는 묶음의 탭들과 그 안의 자리입니다.
    fn group(&self, id: u64, cx: &App) -> Option<(Vec<PanelId>, usize)> {
        let panel = self.session(id, cx)?.entity_id();
        let tree = self.dock.read(cx).layout(DockPlacement::Center)?;
        let PaneRef::Tabs { panels, .. } = tree.find_node(self.node_of(panel, cx)?)?.kind() else { return None };
        let at = panels.iter().position(|p| *p == PanelId::from(panel))?;
        Some((panels.to_vec(), at))
    }

    /// 열린 세션을 한 번에 배치합니다. 시작 화면과 설정은 첫 묶음에 함께 둡니다.
    pub fn arrange(&mut self, how: Arrange, window: &mut Window, cx: &mut Context<Self>) {
        let panels = self.panels(cx);
        let (sessions, others): (Vec<_>, Vec<_>) =
            panels.into_iter().partition(|p| p.view().downcast::<SessionPanel>().is_ok());
        if sessions.is_empty() {
            return;
        }
        let per_row = match how {
            Arrange::Tabs => 0,
            Arrange::Columns => sessions.len(),
            Arrange::Rows => 1,
            Arrange::Grid => (sessions.len() as f32).sqrt().ceil() as usize,
        };
        let mut others = Some(others);
        let mut group = |sessions: &[Arc<dyn gpui_component::dock::BasePanelView>], cx: &App| {
            let mut tabs = DockLayout::tabs();
            for panel in sessions.iter().chain(others.take().iter().flatten()) {
                tabs = tabs.panel_view(panel.clone(), cx);
            }
            tabs
        };
        let center = if per_row == 0 {
            DockLayout::h_split().child(group(&sessions, cx), None)
        } else {
            sessions.chunks(per_row).fold(DockLayout::v_split(), |rows, row| {
                let columns = row.iter().fold(DockLayout::h_split(), |columns, one| {
                    columns.child(group(std::slice::from_ref(one), cx), None)
                });
                rows.child(columns, None)
            })
        };
        self.dock.update(cx, |dock, cx| dock.set_center(center, window, cx));
        self.set_overview(false, window, cx);
        cx.notify();
    }

    fn cycle(&mut self, step: isize, cx: &mut Context<Self>) {
        let ids: Vec<u64> = store(cx).lives.iter().map(|(id, _)| *id).collect();
        let Some(at) = ids.iter().position(|id| Some(*id) == store(cx).active) else { return };
        let next = ids[(at as isize + step).rem_euclid(ids.len() as isize) as usize];
        cx.defer(move |cx| reveal(next, cx));
    }

    pub fn set_overview(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.overview != on {
            self.overview = on;
            if on {
                // 가려진 원격 화면으로 키가 가지 않게 합니다.
                window.focus(&self.focus, cx);
            }
            cx.notify();
        }
    }

    pub fn open_home(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_overview(false, window, cx);
        self.show(Home::new, window, cx);
    }

    pub fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_overview(false, window, cx);
        self.show(SettingsView::new, window, cx);
    }

    pub fn open_about(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_settings(window, cx);
        let settings = self.panels(cx).into_iter().find_map(|p| p.view().downcast::<SettingsView>().ok());
        if let Some(settings) = settings {
            settings.update(cx, |settings, cx| settings.show_about(window, cx));
        }
    }

    pub fn toggle_overview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let on = !self.overview && !store(cx).lives.is_empty();
        self.set_overview(on, window, cx);
    }

    // ── 그리기 ──────────────────────────────────────────────────────────

    /// 제목 줄 가운데의 세션 이동 단추와 찾기 칸입니다.
    fn finder(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        use gpui_component::Disableable as _;
        let several = store(cx).lives.len() > 1;
        let hover = cx.theme().secondary_hover;
        let arrow = |name, icon, tip| Button::new(name).small().compact().ghost().icon(icon).tooltip(tip).disabled(!several);
        h_flex()
            // TitleBar의 자식은 내용보다 좁아지지 않아서 너비를 직접 정합니다.
            .w(menu_bar::fit(window).1)
            .gap_1()
            .child(arrow("previous", IconName::ArrowLeft, "이전 세션 (Ctrl+Shift+Tab)").on_click(
                cx.listener(|this, _, _, cx| this.cycle(-1, cx)),
            ))
            .child(arrow("next", IconName::ArrowRight, "다음 세션 (Ctrl+Tab)").on_click(
                cx.listener(|this, _, _, cx| this.cycle(1, cx)),
            ))
            .child(
                h_flex()
                    .id("quick-open")
                    .flex_1()
                    .min_w_0()
                    .h_6()
                    .px_2()
                    .gap_2()
                    .justify_center()
                    .rounded(cx.theme().radius)
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().background)
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .child(Icon::new(IconName::Search).xsmall())
                    .child(div().min_w_0().truncate().child("세션 찾기와 빠른 실행 (Ctrl+Shift+P)"))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(|_, window, cx| quick_open::open("", window, cx)),
            )
    }

    fn left_strip(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let left = store(cx).prefs.left_panel;
        let dark = cx.theme().is_dark();
        strip(cx)
            .border_r_1()
            .child(strip_button("home", IconName::House, "시작 화면", Placement::Right).on_click(
                cx.listener(|this, _, window, cx| this.open_home(window, cx)),
            ))
            .child(
                strip_button("sessions", IconName::Server, "세션 목록", Placement::Right)
                    .selected(left == Some(LeftPanel::Sessions))
                    .on_click(|_, window, cx| toggle_left(window, cx)),
            )
            .child(strip_button("new", IconName::Plus, "새 세션 (Ctrl+Shift+N)", Placement::Right).on_click(
                |_, window, cx| editor::open(None, window, cx),
            ))
            .child(strip_button("import", IconName::FileInput, "세션 가져오기 (내보낸 .json, MobaXterm 파일)", Placement::Right).on_click(
                |_, window, cx| dialogs::import_sessions(window, cx),
            ))
            .child(div().flex_1())
            .child(
                strip_button(
                    "theme",
                    if dark { IconName::Sun } else { IconName::Moon },
                    if dark { "밝은 테마로 바꾸기" } else { "어두운 테마로 바꾸기" },
                    Placement::Right,
                )
                .on_click(|_, window, cx| toggle_theme(window, cx)),
            )
            .child(strip_button("settings", IconName::Settings, "설정", Placement::Right).on_click(
                cx.listener(|this, _, window, cx| this.open_settings(window, cx)),
            ))
    }

    fn right_strip(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let any = !store(cx).lives.is_empty();
        let split = self.can_split(cx);
        let terminals = store(cx).lives.iter().any(|(_, live)| live.read(cx).is_terminal());
        let tool = |name, icon, tip, enabled: bool| {
            use gpui_component::Disableable as _;
            strip_button(name, icon, tip, Placement::Left).disabled(!enabled)
        };
        let shown = store(cx).prefs.right_side;
        let panel = |name, icon, tip, panel: RightPanel| {
            tool(name, icon, tip, true).selected(shown == Some(panel)).on_click(move |_, window, cx| toggle_right(panel, window, cx))
        };
        strip(cx)
            .border_l_1()
            .child(panel("info", IconName::Info, "세션 정보", RightPanel::Info))
            .child(panel("files", IconName::FolderOpen, "원격 파일", RightPanel::Files))
            .child(panel("tunnels", IconName::Waypoints, "SSH 터널", RightPanel::Tunnels))
            .child(panel("status", IconName::Activity, "서버 상태", RightPanel::Status))
            .child(div().w_5().h_px().my_1().bg(cx.theme().border))
            .child(tool("right", IconName::Columns2, "현재 탭을 오른쪽에 나란히 (Ctrl+Shift+E)", split).on_click(
                cx.listener(|this, _, window, cx| this.split(Placement::Right, window, cx)),
            ))
            .child(tool("down", IconName::Rows2, "현재 탭을 아래에 나란히 (Ctrl+Shift+O)", split).on_click(
                cx.listener(|this, _, window, cx| this.split(Placement::Bottom, window, cx)),
            ))
            .child(
                tool("overview", IconName::LayoutGrid, "열린 세션 전체 보기 (Ctrl+Shift+A)", any)
                    .selected(self.overview)
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_overview(window, cx))),
            )
            .child(
                tool("broadcast", IconName::RadioTower, "여러 터미널에 동시 입력 (Ctrl+Shift+B)", terminals)
                    .selected(store(cx).broadcast.is_some())
                    .on_click(|_, _, cx| toggle_broadcast(cx)),
            )
    }

    /// 열린 세션을 모두 작은 화면으로 보여 줍니다.
    fn overview(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let lives: Vec<_> = store(cx).lives.iter().map(|(_, live)| live.clone()).collect();
        let arrange = |name, icon, label, how| {
            Button::new(name).small().icon(icon).label(label).on_click(
                cx.listener(move |this: &mut Self, _, window, cx| this.arrange(how, window, cx)),
            )
        };
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .child(
                h_flex()
                    .flex_none()
                    .p_3()
                    .gap_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(div().flex_1().child(format!("열린 세션 {}개", lives.len())))
                    .child(arrange("tabs", IconName::PanelTop, "한 묶음으로", Arrange::Tabs))
                    .child(arrange("columns", IconName::Columns2, "가로로 나란히", Arrange::Columns))
                    .child(arrange("rows", IconName::Rows2, "세로로 나란히", Arrange::Rows))
                    .child(arrange("grid", IconName::LayoutGrid, "바둑판", Arrange::Grid))
                    .child(Button::new("save-layout").small().icon(IconName::Save).label("배치 저장").on_click(
                        |_, window, cx| layouts::save_current(window, cx),
                    ))
                    .child(Button::new("back").small().ghost().icon(IconName::X).tooltip("닫기 (Esc)").on_click(
                        cx.listener(|this, _, window, cx| this.set_overview(false, window, cx)),
                    )),
            )
            .child(
                div().id("overview").flex_1().min_h_0().overflow_y_scroll().p_4().child(
                    h_flex().flex_wrap().items_start().gap_4().children(lives.into_iter().map(|live| live_card(live, px(320.), px(200.), cx))),
                ),
            )
    }
}

/// 열린 세션의 미리보기 카드입니다. 누르면 그 세션으로 갑니다.
pub fn live_card(entity: Entity<Live>, width: Pixels, height: Pixels, cx: &App) -> impl IntoElement + use<> {
    let live = entity.read(cx);
    let id = live.id;
    let active = store(cx).active == Some(id);
    let hover = cx.theme().ring;
    v_flex()
        .id(("card", id))
        .group("card")
        .flex_none()
        .w(width)
        .max_w_full()
        .rounded(cx.theme().radius_lg)
        .overflow_hidden()
        .border_1()
        .border_color(if active { cx.theme().ring } else { cx.theme().border })
        .bg(cx.theme().sidebar)
        .cursor_pointer()
        .hover(move |s| s.border_color(hover))
        .on_click(move |_, _, cx| cx.defer(move |cx| reveal(id, cx)))
        .child(
            div()
                .h(height)
                .w_full()
                .p_1()
                .bg(if live.is_terminal() { cx.theme().background } else { black() })
                .child(paint::preview(entity.clone())),
        )
        .child(
            h_flex()
                .p_2()
                .gap_2()
                .border_t_1()
                .border_color(cx.theme().border)
                .child(
                    Icon::new(theme::protocol_icon(live.protocol()))
                        .small()
                        .text_color(theme::protocol_color(live.protocol(), cx)),
                )
                .child(paint::two_lines(live.name.clone(), live.target.address(), cx))
                .child(div().text_xs().text_color(cx.theme().muted_foreground).child(paint::status_text(live)))
                .child(paint::status_dot(live, cx))
                .child(tab_close(id, move |window, cx| request_close(id, window, cx), cx)),
        )
}

fn strip(cx: &App) -> Div {
    v_flex().flex_none().w_11().h_full().py_2().gap_1().items_center().bg(cx.theme().tab_bar).border_color(cx.theme().border)
}

fn strip_button(name: &'static str, icon: IconName, tip: &'static str, side: Placement) -> Button {
    Button::new(name).ghost().icon(Icon::new(icon).size_5()).tooltip(tip).tooltip_placement(side)
}

pub fn toggle_left(window: &mut Window, cx: &mut App) {
    let result = change_prefs(cx, |p| {
        p.left_panel = if p.left_panel.is_some() { None } else { Some(LeftPanel::Sessions) };
    });
    dialogs::report(result, window, cx);
}

pub fn toggle_right(panel: RightPanel, window: &mut Window, cx: &mut App) {
    let result = change_prefs(cx, |p| p.right_side = (p.right_side != Some(panel)).then_some(panel));
    dialogs::report(result, window, cx);
}

pub fn toggle_theme(window: &mut Window, cx: &mut App) {
    let name = if cx.theme().is_dark() { theme::LIGHT } else { theme::DARK };
    let result = change_prefs(cx, |p| p.theme = name.into());
    dialogs::report(result, window, cx);
    crate::apply_look(cx);
}

pub fn toggle_broadcast(cx: &mut App) {
    let store = cx.global_mut::<Store>();
    store.broadcast = if store.broadcast.is_some() { None } else { Some(Default::default()) };
}

/// 연결 중인 세션이 있으면 확인을 받고 앱을 끝냅니다.
pub fn confirm_quit(window: &mut Window, cx: &mut App) -> bool {
    if let Some(workspace) = store(cx).workspace.as_ref().and_then(|(workspace, _)| workspace.upgrade()) {
        workspace.update(cx, |workspace, cx| layouts::remember(workspace, window, cx));
    }
    let open = open_text(&[
        ("연결", store(cx).lives.iter().filter(|(_, live)| live.read(cx).is_open()).count()),
        ("터널", store(cx).tunnels.read(cx).open_count()),
        ("파일 전송", store(cx).transfers.read(cx).running()),
    ]);
    // 저장하지 않은 편집은 확인을 꺼 두었어도 알립니다.
    let unsent = store(cx).edits.read(cx).unsent();
    if unsent == 0 && (open.is_empty() || !store(cx).prefs.confirm_close) {
        cx.quit();
        return true;
    }
    if !window.has_active_dialog(cx) {
        let title = if open.is_empty() { "종료하겠습니까?".into() } else { format!("{open}를 끊고 종료하겠습니까?") };
        let mut detail = Vec::new();
        if unsent > 0 {
            detail.push(format!("편집한 파일 {unsent}개를 서버에 올리지 못했습니다. 파일은 자료 폴더의 edit 폴더에 남습니다."));
        }
        if !open.is_empty() {
            detail.push("실행 중인 프로그램이 종료될 수 있습니다.".into());
        }
        let detail = detail.join(" ");
        window.open_alert_dialog(cx, move |alert, _, _| {
            alert
                .confirm()
                .title(title.clone())
                .description(detail.clone())
                .ok_text("종료")
                .cancel_text("취소")
                .on_ok(|_, _, cx| {
                    cx.quit();
                    true
                })
        });
    }
    false
}

/// 너비를 바꿀 수 있는 양쪽 패널입니다.
#[derive(Clone, Copy, PartialEq)]
enum Side {
    Left,
    Right,
}

const STRIP_WIDTH: f32 = 38.;
const SIDE_WIDTHS: std::ops::RangeInclusive<f32> = 180.0..=480.0;
/// 창이 좁으면 가운데에 이만큼 남도록 옆 패널을 잠시 줄입니다. 저장한 너비는 바꾸지 않습니다.
const CENTER_WIDTH: f32 = 200.;
const SIDE_LEAST: f32 = 120.;

impl Workspace {
    /// 다른 패널을 여닫거나 창 크기를 바꿔도 너비가 그대로인 옆 패널입니다.
    fn side(&self, side: Side, content: AnyView, window: &Window, cx: &App) -> Div {
        let prefs = &store(cx).prefs;
        let sides = prefs.left_panel.is_some() as u8 + prefs.right_side.is_some() as u8;
        let room = f32::from(window.viewport_size().width) - STRIP_WIDTH * 2. - CENTER_WIDTH;
        let most = (room / f32::from(sides.max(1))).max(SIDE_LEAST);
        let width = if side == Side::Left { prefs.left_width } else { prefs.right_width };
        let ring = cx.theme().ring;
        div()
            .relative()
            .flex_none()
            .h_full()
            .w(px(width.clamp(*SIDE_WIDTHS.start(), *SIDE_WIDTHS.end()).min(most)))
            .border_color(cx.theme().border)
            .map(|d| if side == Side::Left { d.border_r_1() } else { d.border_l_1() })
            .child(content)
            .child(
                div()
                    .id("handle")
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .w(px(5.))
                    .map(|d| if side == Side::Left { d.right_0() } else { d.left_0() })
                    .occlude()
                    .cursor_col_resize()
                    .hover(move |s| s.bg(ring.opacity(0.5)))
                    .on_drag(side, |_, _, _, cx| cx.new(|_| Empty)),
            )
    }

    fn resize_side(&mut self, e: &DragMoveEvent<Side>, _: &mut Window, cx: &mut Context<Self>) {
        let x = e.event.position.x;
        let side = *e.drag(cx);
        let width = if side == Side::Left { x - e.bounds.left() } else { e.bounds.right() - x };
        let width = (f32::from(width) - STRIP_WIDTH).clamp(*SIDE_WIDTHS.start(), *SIDE_WIDTHS.end());
        let prefs = &mut cx.global_mut::<Store>().prefs;
        *(if side == Side::Left { &mut prefs.left_width } else { &mut prefs.right_width }) = width;
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        keyhook::drop_unfocused(hwnd(window), window);
        let prefs = &store(cx).prefs;
        let left = prefs.left_panel.is_some();
        let right: Option<AnyView> = prefs.right_side.map(|panel| match panel {
            RightPanel::Info => self.info.clone().into(),
            RightPanel::Files => self.files.clone().into(),
            RightPanel::Tunnels => self.tunnels.clone().into(),
            RightPanel::Status => self.status.clone().into(),
        });
        let center = if self.overview { self.overview(cx).into_any_element() } else { self.dock.clone().into_any_element() };
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .key_context("Workspace")
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            // 빠른 실행과 메뉴는 항목을 만들 때 작업 공간을 읽으므로 `cx.listener`를 쓰지 않습니다.
            .on_action(|_: &QuickOpen, window, cx| quick_open::open("", window, cx))
            .on_action(cx.listener(|_, _: &NewSession, window, cx| editor::open(None, window, cx)))
            .on_action(cx.listener(|_, _: &CloseTab, window, cx| {
                if let Some(id) = store(cx).active {
                    request_close(id, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &SplitRight, window, cx| {
                if this.can_split(cx) {
                    this.split(Placement::Right, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &SplitDown, window, cx| {
                if this.can_split(cx) {
                    this.split(Placement::Bottom, window, cx);
                }
            }))
            .on_action(cx.listener(|_, _: &ToggleBroadcast, _, cx| toggle_broadcast(cx)))
            .on_action(cx.listener(|this, _: &ToggleOverview, window, cx| this.toggle_overview(window, cx)))
            .on_action({
                let menu = self.menu.clone();
                move |open: &menu_bar::Open, window, cx| menu.update(cx, |menu, cx| menu.show(open.0, window, cx))
            })
            .on_action(cx.listener(|this, _: &NextTab, _, cx| this.cycle(1, cx)))
            .on_action(cx.listener(|this, _: &PreviousTab, _, cx| this.cycle(-1, cx)))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if this.overview && e.keystroke.key == "escape" {
                    this.set_overview(false, window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                TitleBar::new().child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .gap_2()
                        .child(
                            h_flex()
                                .flex_1()
                                .gap_2()
                                .child(img(self.logo.clone()).flex_none().size_4())
                                .child(self.menu.clone()),
                        )
                        .child(self.finder(window, cx))
                        .child(div().flex_1().min_w_0()),
                ),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .on_drag_move(cx.listener(Self::resize_side))
                    .on_drop(cx.listener(|_, _: &Side, window, cx| {
                        let result = change_prefs(cx, |_| ());
                        dialogs::report(result, window, cx);
                    }))
                    .child(self.left_strip(cx))
                    .when(left, |row| row.child(self.side(Side::Left, self.sidebar.clone().into(), window, cx)))
                    .child(div().flex_1().min_w_0().h_full().child(center))
                    .when_some(right, |row, panel| row.child(self.side(Side::Right, panel, window, cx)))
                    .child(self.right_strip(cx)),
            )
    }
}
