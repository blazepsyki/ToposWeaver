// SPDX-License-Identifier: MIT OR Apache-2.0

//! 탭과 분할 배치를 기억하고 다시 엽니다.

use std::sync::Arc;

use gpui::{prelude::*, *};
use gpui_component::button::Button;
use gpui_component::dock::{BasePanelView, DockLayout, PanelInfo, PanelState, panel_handle};
use gpui_component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_component::notification::Notification;
use gpui_component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName;
use topos_core::connection::Secrets;
use topos_core::layout::{Area, Detached, Layout, Pane, Part, Tab};
use topos_core::profile::Protocol;

use crate::home::Home;
use crate::live::{self, Live, Open};
use crate::session_panel::SessionPanel;
use crate::store::{Store, store};
use crate::workspace::{self, Workspace};
use crate::{dialogs, paint};

type Handle = Arc<dyn BasePanelView>;

// ── 기억하기 ────────────────────────────────────────────────────────────

fn tab(live: &Live, cx: &App) -> Tab {
    match live.profile.filter(|id| store(cx).profiles.get(*id).is_some()) {
        Some(id) => Tab::Session(id),
        None => Tab::Address { name: live.name.clone(), target: live.target.clone() },
    }
}

/// 라이브러리가 내놓은 배치에서 세션만 남깁니다. 시작 화면, 설정, 전송 탭은 뺍니다.
fn pane(state: &PanelState, cx: &App) -> Option<Pane> {
    match &state.info {
        PanelInfo::Panel(_) => None,
        PanelInfo::Tabs { active_index } => {
            let (mut tabs, mut active) = (Vec::new(), 0);
            for (i, child) in state.children.iter().enumerate() {
                let PanelInfo::Panel(info) = &child.info else { continue };
                let Some(live) = info["session"].as_u64().and_then(|id| store(cx).live(id)) else { continue };
                if i <= *active_index {
                    active = tabs.len();
                }
                tabs.push(tab(live.read(cx), cx));
            }
            (!tabs.is_empty()).then_some(Pane::Tabs { tabs, active })
        }
        PanelInfo::Stack { sizes, axis } => {
            let parts = state.children.iter().enumerate().filter_map(|(i, child)| {
                let size = sizes.get(i).map_or(100., |size| f32::from(*size));
                Some(Part { size, pane: pane(child, cx)? })
            });
            Pane::split(*axis == 1, parts.collect())
        }
    }
}

fn area(bounds: WindowBounds) -> Area {
    // 전체 화면은 기억하지 않고, 전체 화면을 끝냈을 때의 자리만 기억합니다.
    let maximized = matches!(bounds, WindowBounds::Maximized(_));
    let Bounds { origin, size } = bounds.get_bounds();
    let [x, y, width, height] = [origin.x, origin.y, size.width, size.height].map(f32::from);
    Area { x, y, width, height, maximized }
}

/// 모니터를 떼었거나 해상도가 바뀌어 제목 줄이 보이지 않을 자리면 쓰지 않습니다.
pub fn bounds(area: Area, cx: &App) -> Option<WindowBounds> {
    let bounds = Bounds::new(point(px(area.x), px(area.y)), size(px(area.width), px(area.height)));
    let title = Bounds::new(bounds.origin, size(bounds.size.width, px(30.)));
    let visible = cx.displays().iter().any(|display| {
        let seen = display.bounds().intersect(&title).size;
        seen.width >= px(100.) && seen.height >= px(20.)
    });
    let usable = visible && area.width >= 200. && area.height >= 150.;
    usable.then_some(if area.maximized { WindowBounds::Maximized(bounds) } else { WindowBounds::Windowed(bounds) })
}

fn current(workspace: &Workspace, cx: &mut App) -> Layout {
    let windows: Vec<_> = store(cx).detached.iter().map(|(id, window)| (*id, *window)).collect();
    let detached = windows.into_iter().filter_map(|(id, window)| {
        let area = window.update(cx, |_, window, _| area(window.window_bounds())).ok()?;
        Some(Detached { tab: tab(store(cx).live(id)?.read(cx), cx), area })
    });
    let detached = detached.collect();
    Layout { name: String::new(), pane: pane(&workspace.dock.read(cx).dump(cx).center, cx), detached }
}

/// 바뀐 것이 있으면 저장합니다. 앱이 갑자기 끝나도 남도록 자주 부릅니다.
pub fn remember(workspace: &Workspace, window: &Window, cx: &mut App) {
    let window = area(window.window_bounds());
    // 아무 세션도 열지 않았으면 지난번 배치를 지우지 않습니다.
    let last = (store(cx).next_id > 1).then(|| current(workspace, cx));
    let known = store(cx).layouts.data();
    if known.window == Some(window) && last.as_ref().is_none_or(|last| *last == known.last) {
        return;
    }
    if let Err(e) = cx.global_mut::<Store>().layouts.remember(window, last) {
        log::warn!("배치를 저장하지 못했습니다: {e}");
    }
}

fn with_current(cx: &mut App, then: impl FnOnce(Layout, &mut Window, &mut App) + 'static) {
    cx.defer(move |cx| {
        workspace::with_workspace(cx, |workspace, window, cx| {
            let layout = current(workspace, cx);
            window.defer(cx, move |window, cx| then(layout, window, cx));
        });
    });
}

/// 지금 배치에 이름을 붙여 저장합니다.
pub fn save_current(_: &mut Window, cx: &mut App) {
    with_current(cx, save_as);
}

fn check(name: &str, cx: &App) -> Result<(), &'static str> {
    match name {
        "" => Err("이름을 입력하십시오."),
        name if store(cx).layouts.named(name).is_some() => Err("같은 이름의 배치가 있습니다."),
        _ => Ok(()),
    }
}

fn save_as(layout: Layout, window: &mut Window, cx: &mut App) {
    dialogs::ask_name("배치 저장", "", "저장", window, cx, move |name, window, cx| {
        check(&name, cx)?;
        let result = cx.global_mut::<Store>().layouts.save(Layout { name, ..layout.clone() });
        dialogs::report(result, window, cx);
        Ok(())
    });
}

// ── 다시 열기 ───────────────────────────────────────────────────────────

/// 저장한 로그인 정보로 연결을 시작합니다. 물어야 하는 세션은 탭만 열어 둡니다.
fn revive(tab: &Tab, viewport: (u16, u16), cx: &mut App) -> Result<Entity<Live>, String> {
    let (name, target, options, via, profile) = match tab {
        Tab::Session(id) => {
            let p = store(cx).profiles.get(*id).cloned().ok_or("지워진 세션입니다.")?;
            (p.name, p.target, p.options, p.via, Some(*id))
        }
        Tab::Address { name, target } => {
            (name.clone(), target.clone(), store(cx).settings.clone(), Default::default(), None)
        }
    };
    let route = live::route(&via, cx).map_err(|e| format!("{name}: {e}"))?;
    let entry = live::entry(&target, &route).filter(|_| target.protocol() != Protocol::Ssh);
    let password = entry.and_then(|entry| store(cx).vault.get(&entry)).unwrap_or_default();
    let secrets = Secrets::password(password);
    Ok(live::open(Open { name, target, profile, options, via, route, secrets, gate: String::new(), keep: None, quiet: true }, viewport, cx))
}

struct Builder<'a> {
    workspace: &'a Workspace,
    viewport: (u16, u16),
    /// 이미 열려 있던 탭입니다. 첫 묶음의 뒤에 둡니다.
    others: Vec<Handle>,
    failures: Vec<String>,
    first: Option<FocusHandle>,
}

impl Builder<'_> {
    fn revive(&mut self, tab: &Tab, cx: &mut App) -> Option<Entity<Live>> {
        revive(tab, self.viewport, cx).map_err(|e| self.failures.push(e)).ok()
    }

    fn build(&mut self, pane: &Pane, window: &mut Window, cx: &mut App) -> Option<DockLayout> {
        match pane {
            Pane::Tabs { tabs, active } => {
                let mut made: Vec<(Handle, FocusHandle)> = Vec::new();
                let mut front = 0;
                for (i, tab) in tabs.iter().enumerate() {
                    let Some(live) = self.revive(tab, cx) else { continue };
                    let panel = cx.new(|cx| SessionPanel::new(live, false, window, cx));
                    if i <= *active {
                        front = made.len();
                    }
                    let focus = panel.read(cx).focus_handle(cx);
                    made.push((panel_handle(panel), focus));
                }
                let focus = made.get(front)?.1.clone();
                self.first.get_or_insert(focus);
                let panels = made.into_iter().map(|(panel, _)| panel).chain(std::mem::take(&mut self.others));
                Some(panels.fold(DockLayout::tabs(), |layout, panel| layout.panel_view(panel, cx)).active_index(front))
            }
            Pane::Split { down, parts } => {
                let parts: Vec<_> =
                    parts.iter().filter_map(|part| Some((self.build(&part.pane, window, cx)?, px(part.size)))).collect();
                let split = if *down { DockLayout::v_split() } else { DockLayout::h_split() };
                (!parts.is_empty()).then(|| parts.into_iter().fold(split, |split, (one, size)| split.child(one, Some(size))))
            }
        }
    }
}

/// 배치의 세션을 모두 엽니다. 이미 열린 세션은 그대로 두고 첫 묶음에 함께 놓습니다.
pub fn open(layout: Layout, cx: &mut App) {
    cx.defer(move |cx| workspace::with_workspace(cx, |workspace, window, cx| show(layout, workspace, window, cx)));
}

fn show(layout: Layout, workspace: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) {
    workspace.set_overview(false, window, cx);
    let others = workspace.panels(cx).into_iter().filter(|p| p.view().downcast::<Home>().is_err()).collect();
    let viewport = workspace.remote_viewport(window, cx);
    let mut builder = Builder { workspace, viewport, others, failures: Vec::new(), first: None };
    let center = layout.pane.as_ref().and_then(|pane| builder.build(pane, window, cx));
    for Detached { tab, area } in &layout.detached {
        if let Some(live) = builder.revive(tab, cx) {
            let bounds = bounds(*area, cx);
            cx.defer(move |cx| workspace::open_detached(live, bounds, cx));
        }
    }
    let Builder { failures, first, workspace, .. } = builder;
    if let Some(center) = center {
        let center = DockLayout::h_split().child(center, None);
        workspace.dock.update(cx, |dock, cx| dock.set_center(center, window, cx));
    }
    if let Some(focus) = first {
        window.focus(&focus, cx);
    }
    if !failures.is_empty() {
        workspace::tell(Notification::warning(failures.join("\n")).title("열지 못한 세션이 있습니다"), cx);
    }
    if store(cx).previous.as_ref() == Some(&layout) {
        cx.global_mut::<Store>().previous = None;
    }
    cx.notify();
}

/// 설정했으면 지난번 배치를 엽니다.
pub fn restore(cx: &mut App) {
    if store(cx).prefs.restore_layout && let Some(layout) = store(cx).previous.clone() {
        open(layout, cx);
    }
}

// ── 목록 ────────────────────────────────────────────────────────────────

/// 배치에 있는 세션의 수와 이름입니다.
pub fn summary(layout: &Layout, cx: &App) -> String {
    let names = layout.tabs().into_iter().map(|tab| match tab {
        Tab::Session(id) => store(cx).profiles.get(*id).map_or("지워진 세션".into(), |p| p.name.clone()),
        Tab::Address { name, .. } => name.clone(),
    });
    let names: Vec<_> = names.collect();
    format!("{}개 · {}", names.len(), names.join(", "))
}

fn card(id: impl Into<ElementId>, title: String, layout: &Layout, cx: &App) -> Stateful<Div> {
    let hover = cx.theme().list_hover;
    let chosen = layout.clone();
    h_flex()
        .id(id)
        .w(px(300.))
        .max_w_full()
        .p_2()
        .gap_2()
        .rounded(cx.theme().radius_lg)
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().sidebar)
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .on_click(move |_, _, cx| open(chosen.clone(), cx))
        .child(Icon::new(IconName::LayoutGrid))
        .child(paint::two_lines(title, summary(layout, cx), cx))
}

fn saved_card(index: usize, layout: &Layout, cx: &App) -> impl IntoElement + use<> {
    let (name, chosen) = (layout.name.clone(), layout.clone());
    card(("layout", index), name.clone(), layout, cx).context_menu(move |menu, _, cx| {
        let (chosen, replaced, renamed, deleted) = (chosen.clone(), name.clone(), name.clone(), name.clone());
        menu.item(PopupMenuItem::new("열기").icon(IconName::Play).on_click(move |_, _, cx| open(chosen.clone(), cx)))
            .when(!store(cx).lives.is_empty(), |menu| {
                menu.item(PopupMenuItem::new("지금 배치로 바꾸기").icon(IconName::Save).on_click(move |_, _, cx| {
                    let name = replaced.clone();
                    with_current(cx, move |layout, window, cx| {
                        let result = cx.global_mut::<Store>().layouts.save(Layout { name, ..layout });
                        dialogs::report(result, window, cx);
                    });
                }))
            })
            .item(PopupMenuItem::new("이름 변경").icon(IconName::Pencil).on_click(move |_, window, cx| {
                let old = renamed.clone();
                dialogs::ask_name("배치 이름 변경", &renamed, "변경", window, cx, move |name, window, cx| {
                    if name != old {
                        check(&name, cx)?;
                        let result = cx.global_mut::<Store>().layouts.rename(&old, name);
                        dialogs::report(result, window, cx);
                    }
                    Ok(())
                });
            }))
            .separator()
            .item(PopupMenuItem::new("삭제").icon(IconName::Trash).danger().on_click(move |_, window, cx| {
                let result = cx.global_mut::<Store>().layouts.delete(&deleted);
                dialogs::report(result, window, cx);
            }))
    })
}

/// 시작 화면에 보여 줄 배치 목록입니다. 보여 줄 것이 없으면 `None`입니다.
pub fn list(cx: &App) -> Option<impl IntoElement + use<>> {
    let store = store(cx);
    let saved: Vec<_> = store.layouts.data().saved.iter().enumerate().map(|(i, l)| saved_card(i, l, cx)).collect();
    let previous = store.previous.as_ref().map(|layout| {
        let kept = layout.clone();
        card("previous", "지난번 배치".into(), layout, cx).context_menu(move |menu, _, _| {
            let (chosen, kept) = (kept.clone(), kept.clone());
            menu.item(PopupMenuItem::new("열기").icon(IconName::Play).on_click(move |_, _, cx| open(chosen.clone(), cx)))
                .item(PopupMenuItem::new("이름을 붙여 저장").icon(IconName::Save).on_click(move |_, window, cx| {
                    save_as(kept.clone(), window, cx)
                }))
        })
    });
    let open = !store.lives.is_empty();
    if saved.is_empty() && previous.is_none() && !open {
        return None;
    }
    let save = open.then(|| {
        Button::new("save-layout").small().icon(IconName::Save).label("지금 배치 저장").on_click(|_, window, cx| save_current(window, cx))
    });
    Some(v_flex().items_start().gap_2().child(h_flex().w_full().flex_wrap().gap_2().children(previous).children(saved)).children(save))
}
