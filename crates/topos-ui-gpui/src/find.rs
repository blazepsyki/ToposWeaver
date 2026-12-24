// SPDX-License-Identifier: MIT OR Apache-2.0

//! 터미널의 이전 출력에서 글을 찾는 띠입니다. 결과는 터미널에 표시합니다.

use gpui::{prelude::*, *};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Escape, Input, InputEvent, InputState};
use gpui_component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, h_flex};
use gpui_kit_assets::IconName;
use topos_terminal::{Found, Terminal};

use crate::live::Live;

pub struct Closed;

pub struct Find {
    live: Entity<Live>,
    input: Entity<InputState>,
    found: Found,
    _sub: Subscription,
}

impl EventEmitter<Closed> for Find {}

impl Find {
    pub fn new(live: Entity<Live>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("이전 출력에서 찾기"));
        input.focus_handle(cx).focus(window, cx);
        let sub = cx.subscribe(&input, |this, _, event: &InputEvent, cx| match event {
            InputEvent::Change => this.look(cx),
            InputEvent::PressEnter { shift, .. } => this.step(!shift, cx),
            _ => {}
        });
        Self { live, input, found: Found::default(), _sub: sub }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.input.focus_handle(cx).focus(window, cx);
    }

    fn on_terminal(&mut self, cx: &mut Context<Self>, act: impl FnOnce(&mut Terminal) -> Found) {
        self.found = self.live.update(cx, |live, cx| {
            cx.notify();
            live.session.terminal_mut().map(act).unwrap_or_default()
        });
        cx.notify();
    }

    fn look(&mut self, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value();
        self.on_terminal(cx, |t| t.search(&text));
    }

    fn step(&mut self, older: bool, cx: &mut Context<Self>) {
        self.on_terminal(cx, |t| t.find(older));
        // 다시 연결하면 터미널이 새로 생겨 찾던 글을 모릅니다.
        if self.found.total == 0 {
            self.look(cx);
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.on_terminal(cx, |t| {
            t.end_search();
            Found::default()
        });
        cx.emit(Closed);
    }
}

impl Render for Find {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let empty = self.input.read(cx).value().is_empty();
        let Found { index, total } = self.found;
        let text = match total {
            _ if empty => String::new(),
            0 => "없음".into(),
            _ => format!("{index}/{total}"),
        };
        let missing = total == 0 && !empty;
        let button = |name, icon, tip| Button::new(name).xsmall().ghost().icon(icon).tooltip(tip);
        h_flex()
            .occlude()
            .p_1()
            .gap_1()
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .shadow_md()
            .capture_action(cx.listener(|this, _: &Escape, _, cx| {
                cx.stop_propagation();
                this.close(cx);
            }))
            .child(div().w(px(220.)).child(Input::new(&self.input).small().prefix(Icon::new(IconName::Search).xsmall())))
            .child(
                div()
                    .min_w(px(56.))
                    .text_xs()
                    .text_center()
                    .text_color(if missing { cx.theme().danger } else { cx.theme().muted_foreground })
                    .child(text),
            )
            .child(
                button("older", IconName::ChevronUp, "위쪽 결과 (Enter)")
                    .disabled(total == 0)
                    .on_click(cx.listener(|this, _, _, cx| this.step(true, cx))),
            )
            .child(
                button("newer", IconName::ChevronDown, "아래쪽 결과 (Shift+Enter)")
                    .disabled(total == 0)
                    .on_click(cx.listener(|this, _, _, cx| this.step(false, cx))),
            )
            .child(button("close", IconName::X, "닫기 (Esc)").on_click(cx.listener(|this, _, _, cx| this.close(cx))))
    }
}
