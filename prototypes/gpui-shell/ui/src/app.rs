//! 창, 도킹 배치, 스킨. 세션 연결은 SessionManager가 갖습니다.

use crate::session_panel::SessionPanel;
use gpui::{prelude::*, *};
use gpui_component::dock::*;
use gpui_component::{ActiveTheme as _, Root, Sizable as _, Theme, ThemeRegistry, button::{Button, ButtonVariants as _}};
use raw_window_handle::RawWindowHandle;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use topos_proto_core::{Session, SessionManager, Spec, Status};

pub const LAYOUT_VERSION: usize = 1;

pub struct AppState {
    pub manager: Arc<SessionManager>,
    pub specs: BTreeMap<String, Spec>,
    pub workspace: Option<(WeakEntity<Workspace>, AnyWindowHandle)>,
    pub detached: BTreeMap<String, AnyWindowHandle>,
    pub skins: PathBuf,
    pub layout_file: PathBuf,
}
impl Global for AppState {}

pub fn hwnd(window: &Window) -> isize {
    match raw_window_handle::HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => h.hwnd.get(),
        _ => 0,
    }
}

/// 세션을 얻습니다. 이미 연결돼 있으면 그 연결을 그대로 씁니다.
pub fn session(id: &str, cx: &App) -> Option<Arc<Session>> {
    let st = cx.global::<AppState>();
    st.manager.get(id).or_else(|| Some(st.manager.open(id, st.specs.get(id)?.clone())))
}

pub fn session_panel(id: &str, window: &mut Window, cx: &mut App) -> Option<Entity<SessionPanel>> {
    let s = session(id, cx)?;
    Some(cx.new(|cx| SessionPanel::new(s, window, cx)))
}

pub fn register(cx: &mut App) {
    register_panel(cx, "session", |ctx, window, cx| {
        let id = match ctx.info() {
            PanelInfo::Panel(v) => v["session"].as_str().unwrap_or_default().to_string(),
            _ => String::new(),
        };
        match session_panel(&id, window, cx) {
            Some(p) => panel_handle(p),
            None => panel_handle(cx.new(|cx| Missing { id, focus: cx.focus_handle() })),
        }
    });
    register_panel(cx, "sessions", |_, window, cx| panel_handle(cx.new(|cx| SessionList::new(window, cx))));
}

/// 배치에는 있지만 설정에서 사라진 세션 자리.
struct Missing {
    id: String,
    focus: FocusHandle,
}
impl EventEmitter<PanelEvent> for Missing {}
impl Focusable for Missing {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl BasePanel for Missing {
    fn panel_name(&self) -> &'static str {
        "session"
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut s = PanelState::new("session");
        s.info = PanelInfo::panel(serde_json::json!({ "session": self.id }));
        s
    }
}
impl Panel for Missing {}
impl Render for Missing {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().p_4().child(format!("세션 '{}'을(를) 찾을 수 없습니다.", self.id))
    }
}

pub struct SessionList {
    focus: FocusHandle,
    _tick: Task<()>,
}
impl SessionList {
    pub fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        let tick = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(500)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });
        Self { focus: cx.focus_handle(), _tick: tick }
    }
}
impl EventEmitter<PanelEvent> for SessionList {}
impl Focusable for SessionList {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl BasePanel for SessionList {
    fn panel_name(&self) -> &'static str {
        "sessions"
    }
    fn closable(&self, _: &App) -> bool {
        false
    }
}
impl Panel for SessionList {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        "세션"
    }
}
impl Render for SessionList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let st = cx.global::<AppState>();
        let rows: Vec<_> = st
            .specs
            .keys()
            .map(|id| {
                let s = match st.manager.get(id).map(|s| s.status()) {
                    None => "닫힘".to_string(),
                    Some(Status::Connecting) => "연결 중".into(),
                    Some(Status::Connected) => "연결됨".into(),
                    Some(Status::Closed(_)) => "끊김".into(),
                };
                (id.clone(), s)
            })
            .collect();
        let muted = cx.theme().muted_foreground;
        div().flex().flex_col().gap_1().size_full().children(rows.into_iter().map(|(id, s)| {
            let open = id.clone();
            div()
                .flex()
                .justify_between()
                .items_center()
                .child(Button::new(SharedString::from(id.clone())).label(id).small().ghost().on_click(move |_, _, cx| {
                    let id = open.clone();
                    cx.defer(move |cx| reveal(&id, cx));
                }))
                .child(div().text_xs().text_color(muted).child(s))
        }))
    }
}

pub struct Workspace {
    pub dock: Entity<DockArea>,
    _skin: std::rc::Rc<DockSkin>,
}

impl Workspace {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (dock, skin) = DockSkin::dock_area("main", Some(LAYOUT_VERSION), window, cx);
        cx.global_mut::<AppState>().workspace = Some((cx.weak_entity(), Window::window_handle(window)));
        let this = Self { dock, _skin: skin };
        let file = cx.global::<AppState>().layout_file.clone();
        if let Err(e) = this.load(&file, window, cx) {
            log::info!("저장된 배치를 쓰지 않습니다: {e:#}");
            this.reset(window, cx);
        }
        this
    }

    /// 기본 배치: 왼쪽에 세션 목록, 가운데에 터미널과 원격 화면.
    pub fn reset(&self, window: &mut Window, cx: &mut Context<Self>) {
        let ids: Vec<String> = cx.global::<AppState>().specs.keys().cloned().collect();
        let (mut terms, mut remotes) = (DockLayout::tabs(), DockLayout::tabs());
        let (mut nt, mut nr) = (0, 0);
        for id in ids {
            let Some(p) = session_panel(&id, window, cx) else { continue };
            let term = p.read(cx).session.is_terminal();
            let h = panel_handle(p);
            if term {
                terms = terms.panel_view(h, cx);
                nt += 1;
            } else {
                remotes = remotes.panel_view(h, cx);
                nr += 1;
            }
        }
        let mut center = DockLayout::h_split();
        if nt > 0 {
            center = center.child(terms, None);
        }
        if nr > 0 {
            center = center.child(remotes, None);
        }
        let list = panel_handle(cx.new(|cx| SessionList::new(window, cx)));
        let left = DockLayout::tabs().panel_view(list, cx);
        self.dock.update(cx, |d, cx| {
            d.set_center(center, window, cx);
            d.set_dock(DockPlacement::Left, left, window, cx);
            d.set_dock_size(DockPlacement::Left, px(200.), window, cx);
        });
    }

    pub fn load(&self, file: &std::path::Path, window: &mut Window, cx: &mut Context<Self>) -> anyhow::Result<()> {
        let state: DockAreaState = serde_json::from_str(&std::fs::read_to_string(file)?)?;
        anyhow::ensure!(state.version == Some(LAYOUT_VERSION), "배치 버전이 다릅니다");
        self.dock.update(cx, |d, cx| d.load(state, window, cx))
    }

    pub fn save(&self, file: &std::path::Path, cx: &App) -> anyhow::Result<()> {
        let state = self.dock.read(cx).dump(cx);
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(file, serde_json::to_string_pretty(&state)?)?;
        Ok(())
    }

    /// 도킹 영역에 있는 세션 패널의 ID.
    pub fn find(&self, id: &str, cx: &App) -> Option<PanelId> {
        self.panels(cx).into_iter().find(|(s, _)| s == id).map(|(_, p)| p)
    }

    pub fn panels(&self, cx: &App) -> Vec<(String, PanelId)> {
        let d = self.dock.read(cx);
        let mut out = vec![];
        for place in [DockPlacement::Center, DockPlacement::Left, DockPlacement::Right, DockPlacement::Bottom] {
            for p in d.layout(place).into_iter().flat_map(|t| t.panels()) {
                if let Some(e) = d.panel(p).and_then(|v| v.view().downcast::<SessionPanel>().ok()) {
                    out.push((e.read(cx).session.id.clone(), p));
                }
            }
        }
        out
    }

    pub fn entity(&self, id: &str, cx: &App) -> Option<Entity<SessionPanel>> {
        let p = self.find(id, cx)?;
        self.dock.read(cx).panel(p)?.view().downcast().ok()
    }
}

impl Render for Workspace {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let st = cx.global::<AppState>();
        let (file, layouts) = (st.layout_file.clone(), st.skins.join("layouts"));
        let presets: Vec<PathBuf> = std::fs::read_dir(layouts)
            .map(|d| d.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "json")).collect())
            .unwrap_or_default();
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .font_family(cx.theme().font_family.clone())
            .child(
                div()
                    .flex()
                    .gap_1()
                    .p_1()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(Button::new("save").label("배치 저장").small().on_click(cx.listener(move |this, _, _, cx| {
                        if let Err(e) = this.save(&file, cx) {
                            log::error!("배치 저장 실패: {e:#}");
                        }
                    })))
                    .child(Button::new("reset").label("기본 배치").small().on_click(cx.listener(|this, _, window, cx| this.reset(window, cx))))
                    .children(presets.into_iter().map(|p| {
                        let name = p.file_stem().unwrap().to_string_lossy().to_string();
                        Button::new(SharedString::from(format!("preset-{name}"))).label(format!("배치: {name}")).small().on_click(cx.listener(
                            move |this, _, window, cx| {
                                if let Err(e) = this.load(&p, window, cx) {
                                    log::error!("배치 적용 실패: {e:#}");
                                }
                            },
                        ))
                    }))
                    .child(Button::new("theme").label("테마 바꾸기").small().on_click(|_, _, cx| next_theme(cx)))
                    .child(div().ml_2().text_sm().text_color(cx.theme().muted_foreground).child(cx.theme().theme_name().clone())),
            )
            .child(div().flex_1().min_h_0().child(self.dock.clone()))
    }
}

fn next_theme(cx: &mut App) {
    let now = cx.theme().theme_name().clone();
    let names: Vec<SharedString> = ThemeRegistry::global(cx).sorted_themes().iter().map(|t| t.name.clone()).collect();
    let i = names.iter().position(|n| *n == now).map_or(0, |i| (i + 1) % names.len());
    apply_theme(&names[i].clone(), cx);
}

pub fn apply_theme(name: &str, cx: &mut App) -> bool {
    let Some(cfg) = ThemeRegistry::global(cx).themes().get(name).cloned() else { return false };
    Theme::update(cx, |t| t.apply_config(&cfg));
    true
}

/// 테마 폴더를 지켜보다가 파일이 바뀌면 쓰고 있는 테마를 다시 적용합니다.
pub fn watch_themes(cx: &mut App) {
    let dir = cx.global::<AppState>().skins.join("themes");
    let started = std::cell::Cell::new(false);
    let r = ThemeRegistry::watch_dir(dir, cx, move |cx| {
        let name = if started.replace(true) { cx.theme().theme_name().to_string() } else { "Topos 어둡게".into() };
        apply_theme(&name, cx);
    });
    if let Err(e) = r {
        log::error!("테마 폴더 감시 실패: {e:#}");
    }
    // watch_dir의 콜백은 처음 한 번만 옵니다. 이후 변경은 레지스트리를 관찰해 적용합니다.
    cx.observe_global::<ThemeRegistry>(|cx| {
        let name = cx.theme().theme_name().to_string();
        let new = ThemeRegistry::global(cx).themes().get(name.as_str()).cloned();
        let t = Theme::global(cx);
        let cur = if t.is_dark() { &t.dark_theme } else { &t.light_theme };
        if let Some(new) = new
            && !std::rc::Rc::ptr_eq(&new, cur)
        {
            apply_theme(&name, cx);
        }
    })
    .detach();
}

fn with_workspace(cx: &mut App, f: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>)) {
    let Some((ws, win)) = cx.global::<AppState>().workspace.clone() else { return };
    let _ = win.update(cx, |_, window, cx| ws.update(cx, |ws, cx| f(ws, window, cx)));
}

/// 세션 패널을 보이게 합니다. 없으면 가운데에 추가합니다.
pub fn reveal(id: &str, cx: &mut App) {
    if let Some(w) = cx.global::<AppState>().detached.get(id).copied() {
        let _ = w.update(cx, |_, window, _| window.activate_window());
        return;
    }
    let id = id.to_string();
    with_workspace(cx, |ws, window, cx| {
        if let Some(p) = ws.find(&id, cx) {
            ws.dock.update(cx, |d, cx| d.select_panel(p, window, cx));
        } else if let Some(p) = session_panel(&id, window, cx) {
            ws.dock.update(cx, |d, cx| d.add_panel_view(panel_handle(p), DockPlacement::Center, None, window, cx));
        }
    });
}

struct Detached(Entity<SessionPanel>);
impl Render for Detached {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().bg(cx.theme().background).font_family(cx.theme().font_family.clone()).child(self.0.clone())
    }
}

/// 패널을 별도 창으로 옮깁니다. 세션은 그대로이고 창을 닫으면 도킹 영역으로 돌아갑니다.
pub fn detach(id: &str, cx: &mut App) {
    if cx.global::<AppState>().detached.contains_key(id) {
        return;
    }
    let sid = id.to_string();
    with_workspace(cx, |ws, window, cx| {
        if let Some(e) = ws.entity(&sid, cx) {
            // 도킹 영역은 PanelHandle로 감싼 패널을 갖지만 ID는 엔티티 ID와 같습니다.
            ws.dock.update(cx, |d, cx| d.remove_panel(e, window, cx));
        }
    });
    let sid = id.to_string();
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(200.), px(160.)), size(px(960.), px(580.))))),
        titlebar: Some(TitlebarOptions { title: Some(format!("{id} - ToposWeaver 시제품").into()), ..Default::default() }),
        focus: false,
        inactive_frame_interval: None,
        ..Default::default()
    };
    let task = cx.open_window(options, move |window, cx| {
        let p = session_panel(&sid, window, cx).expect("세션 없음");
        cx.global_mut::<AppState>().detached.insert(sid.clone(), Window::window_handle(window));
        window.on_window_should_close(cx, move |_, cx| {
            let sid = sid.clone();
            cx.defer(move |cx| {
                cx.global_mut::<AppState>().detached.remove(&sid);
                reveal(&sid, cx);
            });
            true
        });
        let view = cx.new(|_| Detached(p));
        cx.new(|cx| Root::new(view, window, cx))
    });
    task.detach();
}

/// 별도 창을 닫고 도킹 영역으로 되돌립니다.
pub fn attach(id: &str, cx: &mut App) {
    if let Some(w) = cx.global_mut::<AppState>().detached.remove(id) {
        let _ = w.update(cx, |_, window, _| window.remove_window());
        reveal(id, cx);
    }
}
