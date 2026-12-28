// SPDX-License-Identifier: MIT OR Apache-2.0

//! 제목 줄의 메뉴입니다. 열 때마다 지금 상태로 항목을 만들어, 쓸 수 없는 항목은 흐리게 보입니다.
//!
//! `gpui_component::menu::AppMenuBar`는 항목이 고정되고 키보드로 열 수 없어 팝업만 가져다 씁니다.

use gpui::{prelude::*, *};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::menu::{PopupMenu, PopupMenuItem};
use gpui_component::{ActiveTheme as _, Selectable as _, Sizable as _, WindowExt as _, h_flex};

use crate::commands::{Command, Entry, MENUS};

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
        let entries = (MENUS[ix].entries)(cx);
        let back = self.back.clone();
        let menu = PopupMenu::build(window, cx, |menu, window, cx| {
            let menu = menu.accessibility_label(MENUS[ix].name).min_w(px(240.)).when_some(back, PopupMenu::action_context);
            fill(menu, entries, window, cx)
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

    fn step(&mut self, step: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((ix, ..)) = self.open {
            self.show((ix + step) % MENUS.len(), window, cx);
        }
    }
}

impl Render for MenuBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.open.as_ref().map(|(ix, menu, _)| (*ix, menu.clone()));
        h_flex()
            .flex_none()
            .key_context("MenuBar")
            .on_action(cx.listener(|this, _: &Left, window, cx| this.step(MENUS.len() - 1, window, cx)))
            .on_action(cx.listener(|this, _: &Right, window, cx| this.step(1, window, cx)))
            .children(MENUS.iter().enumerate().map(|(ix, entry)| {
                let menu = open.clone().filter(|(open, _)| *open == ix).map(|(_, menu)| menu);
                let shown = menu.is_some();
                div()
                    .id(ix)
                    .relative()
                    .on_hover(cx.listener(move |this, hovered, window, cx| {
                        if *hovered && this.open.is_some() {
                            this.show(ix, window, cx);
                        }
                    }))
                    .child(
                        Button::new("menu")
                            .small()
                            .compact()
                            .ghost()
                            .px_2()
                            .label(format!("{}({})", entry.name, entry.key.trim_start_matches("alt-").to_uppercase()))
                            .selected(shown)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, window, cx| {
                                    // 창을 끄는 것으로 이어지지 않게 합니다.
                                    window.prevent_default();
                                    cx.stop_propagation();
                                    if shown { this.close(window, cx) } else { this.show(ix, window, cx) }
                                }),
                            ),
                    )
                    .children(menu.map(|menu| {
                        let popup = div().occlude().top_1().child(menu);
                        deferred(anchored().anchor(Anchor::TopLeft).snap_to_window_with_margin(px(8.)).child(popup))
                            .with_priority(1)
                    }))
            }))
            .text_color(cx.theme().foreground)
    }
}

// ── 항목 ────────────────────────────────────────────────────────────────

fn fill(menu: PopupMenu, entries: Vec<Entry>, window: &mut Window, cx: &mut Context<PopupMenu>) -> PopupMenu {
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
