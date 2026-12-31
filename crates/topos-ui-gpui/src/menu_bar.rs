// SPDX-License-Identifier: MIT OR Apache-2.0

//! 제목 줄의 메뉴입니다. 열 때마다 지금 상태로 항목을 만들어, 쓸 수 없는 항목은 흐리게 보입니다.
//!
//! 창이 좁으면 뒤쪽 메뉴부터 `…` 안의 하위 메뉴로 옮깁니다. 모두 옮기면 `…` 대신 ☰를 보여 줍니다.
//!
//! `gpui_component::menu::AppMenuBar`는 항목이 고정되고 키보드로 열 수 없어 팝업만 가져다 씁니다.

use gpui::{prelude::*, *};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::menu::{PopupMenu, PopupMenuItem};
use gpui_component::{ActiveTheme as _, Selectable as _, Sizable as _, WindowExt as _, h_flex};
use gpui_kit_assets::IconName;

use crate::commands::{Command, Entry, MENUS, Menu};

actions!(menu_bar, [Left, Right]);

/// `Alt`와 함께 눌러 여는 메뉴의 순서입니다.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = menu_bar, no_json)]
pub struct Open(pub usize);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("left", Left, Some("MenuBar")),
        KeyBinding::new("right", Right, Some("MenuBar")),
    ]);
    // 터미널과 원격 화면에서는 Alt 조합도 서버로 보냅니다.
    cx.bind_keys(MENUS.iter().enumerate().map(|(ix, menu)| {
        KeyBinding::new(menu.key, Open(ix), Some("Workspace && !Session"))
    }));
}

/// 접은 메뉴를 모은 `…`(☰) 메뉴의 번호입니다.
const MORE: usize = MENUS.len();
const MORE_WIDTH: Pixels = px(28.);
/// 제목 줄에서 로고, 여백, 창 단추가 쓰는 너비입니다.
const TITLE_REST: Pixels = px(156.);
/// 찾기 칸은 이 너비까지 먼저 줄고, 그다음에 메뉴를 접습니다. 모두 접으면 남는 만큼 더 줄어듭니다.
const FINDER: std::ops::RangeInclusive<Pixels> = px(200.)..=px(440.);

fn label(menu: &Menu) -> SharedString {
    format!("{}({})", menu.name, menu.key.trim_start_matches("alt-").to_uppercase()).into()
}

/// 창 너비에 맞는 메뉴 수와 찾기 칸의 너비입니다.
pub fn fit(window: &Window) -> (usize, Pixels) {
    let font = window.text_style().font();
    let size = rems(0.875).to_pixels(window.rem_size());
    let widths = MENUS.each_ref().map(|menu| {
        let label = label(menu);
        let run = TextRun { len: label.len(), font: font.clone(), ..Default::default() };
        window.text_system().shape_line(label, size, &[run], None).width().ceil() + px(16.)
    });
    arrange(&widths, window.viewport_size().width - TITLE_REST)
}

fn arrange(widths: &[Pixels], room: Pixels) -> (usize, Pixels) {
    let bar = |shown: usize| {
        let menus = widths[..shown].iter().fold(px(0.), |sum, width| sum + *width);
        if shown < widths.len() { menus + MORE_WIDTH } else { menus }
    };
    let shown = (0..=widths.len()).rev().find(|shown| room - bar(*shown) >= *FINDER.start()).unwrap_or(0);
    (shown, (room - bar(shown)).clamp(px(0.), *FINDER.end()))
}

pub struct MenuBar {
    open: Option<(usize, Entity<PopupMenu>, Subscription)>,
    /// 메뉴를 열기 전에 쓰던 곳입니다. 메뉴의 동작을 여기로 보내고, 닫으면 돌아갑니다.
    back: Option<FocusHandle>,
}

impl MenuBar {
    pub fn new() -> Self {
        Self { open: None, back: None }
    }

    pub fn show(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_active_dialog(cx) || self.open.as_ref().is_some_and(|(open, ..)| *open == ix) {
            return;
        }
        if self.open.is_none() {
            self.back = window.focused(cx);
        }
        let back = self.back.clone();
        let hidden = fit(window).0..MENUS.len();
        let menu = PopupMenu::build(window, cx, |menu, window, cx| {
            let menu = menu.when_some(back, PopupMenu::action_context);
            let Some(entry) = MENUS.get(ix) else {
                return MENUS[hidden].iter().fold(menu.accessibility_label("더 보기"), |menu, entry| {
                    menu.submenu(label(entry), window, cx, |menu, window, cx| {
                        let entries = (entry.entries)(cx);
                        fill(menu.min_w(px(240.)), entries, window, cx)
                    })
                });
            };
            let entries = (entry.entries)(cx);
            fill(menu.accessibility_label(entry.name).min_w(px(240.)), entries, window, cx)
        });
        let closed = cx.subscribe(&menu, |this, menu, _: &DismissEvent, cx| {
            // 다른 메뉴로 옮긴 뒤에 이전 메뉴가 닫힌 것은 무시합니다.
            if this.open.as_ref().is_some_and(|(_, open, _)| *open == menu) {
                this.open = None;
                cx.notify();
            }
        });
        window.focus(&menu.focus_handle(cx), cx);
        self.open = Some((ix, menu, closed));
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = None;
        if let Some(back) = self.back.take() {
            window.focus(&back, cx);
        }
        cx.notify();
    }

    fn step(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some((ix, ..)) = self.open else { return };
        let shown = fit(window).0;
        // 접힌 메뉴를 단축키로 열었으면 `…` 자리에 있는 것으로 봅니다.
        let count = if shown < MENUS.len() { shown + 1 } else { shown };
        let at = (ix.min(count - 1) + if back { count - 1 } else { 1 }) % count;
        self.show(if at < shown { at } else { MORE }, window, cx);
    }

    fn button(&self, ix: usize, shown: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        // 접힌 메뉴를 단축키로 열면 `…` 아래에 띄웁니다.
        let menu = self.open.as_ref().filter(|(open, ..)| *open == ix || (ix == MORE && *open >= shown));
        let menu = menu.map(|(_, menu, _)| menu.clone());
        let open = menu.is_some();
        let button = Button::new("menu").small().compact().ghost();
        div()
            .id(ix)
            .relative()
            .on_hover(cx.listener(move |this, hovered, window, cx| {
                if *hovered && this.open.is_some() && !open {
                    this.show(ix, window, cx);
                }
            }))
            .child(
                match MENUS.get(ix) {
                    Some(menu) => button.px_2().label(label(menu)),
                    None => button.w(MORE_WIDTH).icon(if shown == 0 { IconName::Menu } else { IconName::Ellipsis }),
                }
                .selected(open)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        // 창을 끄는 것으로 이어지지 않게 합니다.
                        window.prevent_default();
                        cx.stop_propagation();
                        if open { this.close(window, cx) } else { this.show(ix, window, cx) }
                    }),
                ),
            )
            .children(menu.map(|menu| {
                let popup = div().occlude().top_1().child(menu);
                deferred(anchored().anchor(Anchor::TopLeft).snap_to_window_with_margin(px(8.)).child(popup))
                    .with_priority(1)
            }))
    }
}

impl Render for MenuBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = fit(window).0;
        // `…`를 연 채 창을 넓혀도 닫을 때까지 남겨 둡니다.
        let more = shown < MENUS.len() || self.open.as_ref().is_some_and(|(ix, ..)| *ix == MORE);
        h_flex()
            .flex_none()
            .key_context("MenuBar")
            .on_action(cx.listener(|this, _: &Left, window, cx| this.step(true, window, cx)))
            .on_action(cx.listener(|this, _: &Right, window, cx| this.step(false, window, cx)))
            .children((0..shown).chain(more.then_some(MORE)).map(|ix| self.button(ix, shown, cx)))
            .text_color(cx.theme().foreground)
    }
}

// ── 항목 ────────────────────────────────────────────────────────────────

pub fn fill(menu: PopupMenu, entries: Vec<Entry>, window: &mut Window, cx: &mut Context<PopupMenu>) -> PopupMenu {
    entries.into_iter().fold(menu, |menu, entry| match entry {
        Entry::Command(command) => menu.item(item(&command)),
        Entry::Separator => menu.separator(),
        Entry::Submenu(name, list) => menu.submenu(name, window, cx, move |menu, _, _| {
            let menu = menu.scrollable(list.len() > 12);
            list.iter().fold(menu, |menu, command| menu.item(item(command)))
        }),
    })
}

fn item(command: &Command) -> PopupMenuItem {
    let run = command.run.clone();
    PopupMenuItem::new(command.label.clone())
        .disabled(!command.enabled)
        .checked(command.checked)
        .when_some(command.icon.clone(), PopupMenuItem::icon)
        .when_some(command.keys.as_ref(), |item, keys| item.action(keys.boxed_clone()))
        .on_click(move |_, window, cx| {
            // 메뉴가 닫히고 포커스가 돌아간 뒤에 실행합니다.
            let run = run.clone();
            window.defer(cx, move |window, cx| run(window, cx));
        })
}

#[cfg(test)]
mod tests {
    use super::{MORE_WIDTH, arrange};
    use gpui::px;

    #[test]
    fn collapses_menus_only_after_the_search_box_shrinks() {
        let widths = [px(50.); 6];
        assert_eq!(arrange(&widths, px(1000.)), (6, px(440.)));
        assert_eq!(arrange(&widths, px(500.)), (6, px(200.)));
        // 하나만 접어도 `…`가 자리를 차지합니다.
        assert_eq!(arrange(&widths, px(499.)), (5, px(499.) - px(250.) - MORE_WIDTH));
        assert_eq!(arrange(&widths, px(244.)), (0, px(244.) - MORE_WIDTH));
        assert_eq!(arrange(&widths, px(100.)), (0, px(100.) - MORE_WIDTH));
    }
}
