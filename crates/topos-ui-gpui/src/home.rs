// SPDX-License-Identifier: MIT OR Apache-2.0

//! 시작 화면입니다. 주소 입력, 연결 중인 화면, 즐겨찾기와 최근 세션을 보여 줍니다.

use gpui::{prelude::*, *};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::dock::{BasePanel, Panel, PanelEvent};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{ActiveTheme as _, Icon, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName;
use topos_core::local_shell::{LocalShellOption, detect_local_shells};
use topos_core::profile::{Profile, Protocol, Target};

use crate::sidebar::profile_row;
use crate::store::{Store, store};
use crate::{dialogs, editor, layouts, theme, workspace};

const RECENT: usize = 6;
const PROTOCOLS: [Protocol; 4] = [Protocol::Ssh, Protocol::Rdp, Protocol::Vnc, Protocol::Telnet];

pub struct Home {
    focus: FocusHandle,
    address: Entity<InputState>,
    protocol: Protocol,
    error: Option<String>,
    shells: Vec<LocalShellOption>,
    _subs: Vec<Subscription>,
    _tick: Task<()>,
}

impl Home {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let address = cx.new(|cx| InputState::new(window, cx).placeholder("사용자@주소:포트  또는  COM3:115200"));
        let subs = vec![
            cx.observe_global::<Store>(|_, cx| cx.notify()),
            cx.subscribe_in(&address, window, |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    this.error = None;
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.connect(window, cx),
                _ => {}
            }),
        ];
        let tick = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_secs(1)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });
        Self {
            focus: cx.focus_handle(),
            address,
            protocol: Protocol::Ssh,
            error: None,
            shells: detect_local_shells(),
            _subs: subs,
            _tick: tick,
        }
    }

    fn connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match Target::parse(&self.address.read(cx).value(), self.protocol) {
            Ok(target) => {
                self.address.update(cx, |input, cx| input.set_value("", window, cx));
                workspace::open_target(target, window, cx);
            }
            Err(e) => self.error = Some(e),
        }
        cx.notify();
    }

    fn address_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        v_flex()
            .gap_2()
            .child(h_flex().flex_wrap().gap_1().children(PROTOCOLS.map(|p| {
                Button::new(p.label())
                    .small()
                    .ghost()
                    .selected(self.protocol == p)
                    .icon(Icon::new(theme::protocol_icon(p)).text_color(theme::protocol_color(p, cx)))
                    .label(p.label())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.protocol = p;
                        cx.notify();
                    }))
            })))
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&self.address).large()))
                    .child(Button::new("connect").large().primary().label("연결").on_click(
                        cx.listener(|this, _, window, cx| this.connect(window, cx)),
                    )),
            )
            .children(self.error.clone().map(|e| div().text_sm().text_color(cx.theme().danger).child(e)))
    }

    fn shells(&self) -> impl IntoElement + use<> {
        h_flex().flex_wrap().gap_2().children(self.shells.iter().enumerate().map(|(i, shell)| {
            let target = Target::Local { program: shell.program.clone(), args: shell.args.clone() };
            let name = shell.name.clone();
            Button::new(("shell", i)).icon(IconName::SquareTerminal).label(shell.name.clone()).on_click(
                move |_, window, cx| workspace::open_named(name.clone(), target.clone(), window, cx),
            )
        }))
    }
}

fn section(title: &'static str, body: impl IntoElement, cx: &App) -> impl IntoElement {
    v_flex()
        .gap_2()
        .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(cx.theme().muted_foreground).child(title))
        .child(body)
}

fn profiles(list: Vec<Profile>, cx: &App) -> impl IntoElement + use<> {
    let rows: Vec<_> = list
        .iter()
        .map(|p| {
            div()
                .w(px(300.))
                .max_w_full()
                .rounded(cx.theme().radius_lg)
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().sidebar)
                .child(profile_row(p, cx))
        })
        .collect();
    h_flex().flex_wrap().gap_2().children(rows)
}

impl EventEmitter<PanelEvent> for Home {}

impl Focusable for Home {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl BasePanel for Home {
    fn panel_name(&self) -> &'static str {
        "home"
    }

    fn closable(&self, _: &App) -> bool {
        false
    }
}

impl Panel for Home {
    fn title(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex().gap_2().child(Icon::new(IconName::House).xsmall()).child("시작").child(workspace::view_close(cx))
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }
}

impl Render for Home {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = store(cx);
        let lives: Vec<_> = store.lives.iter().map(|(_, live)| live.clone()).collect();
        let list = store.profiles.list();
        let empty = list.is_empty();
        let mut favorites: Vec<_> = list.iter().filter(|p| p.favorite).cloned().collect();
        favorites.sort_by_key(|p| p.name.to_lowercase());
        let mut recent: Vec<_> = list.iter().filter(|p| p.last_used.is_some() && !p.favorite).cloned().collect();
        recent.sort_by_key(|p| std::cmp::Reverse(p.last_used));
        recent.truncate(RECENT);

        div().id("home").size_full().track_focus(&self.focus).overflow_y_scroll().child(
            v_flex()
                .max_w(px(1000.))
                .mx_auto()
                .p_8()
                .gap_8()
                .child(self.address_bar(cx))
                .when(!lives.is_empty(), |page| {
                    let cards = lives.into_iter().map(|live| workspace::live_card(live, px(240.), px(150.), cx));
                    let cards: Vec<_> = cards.collect();
                    page.child(section("열린 세션", h_flex().flex_wrap().items_start().gap_3().children(cards), cx))
                })
                .children(layouts::list(cx).map(|list| section("배치", list, cx)))
                .when(!favorites.is_empty(), |page| page.child(section("즐겨찾기", profiles(favorites, cx), cx)))
                .when(!recent.is_empty(), |page| page.child(section("최근 접속", profiles(recent, cx), cx)))
                .child(section("이 PC의 셸", self.shells(), cx))
                .when(empty, |page| {
                    page.child(section(
                        "저장한 세션이 없습니다",
                        h_flex()
                            .gap_2()
                            .child(Button::new("new").primary().icon(IconName::Plus).label("새 세션 만들기").on_click(
                                |_, window, cx| editor::open(None, window, cx),
                            ))
                            .child(
                                Button::new("import").icon(IconName::FileInput).label("MobaXterm 세션 가져오기").on_click(
                                    |_, window, cx| dialogs::import_sessions(window, cx),
                                ),
                            ),
                        cx,
                    ))
                }),
        )
    }
}
