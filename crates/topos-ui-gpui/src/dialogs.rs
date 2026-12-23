// SPDX-License-Identifier: MIT OR Apache-2.0

//! 로그인, 가져오기, 삭제 확인처럼 짧게 묻는 창입니다.

use std::cell::Cell;

use gpui::{prelude::*, *};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::notification::Notification;
use gpui_component::{ActiveTheme as _, WindowExt as _, h_flex, v_flex};
use topos_core::moba_import::{self, Import};

use crate::live::Open;
use crate::store::{Store, store};
use crate::workspace;

/// 저장에 실패했으면 이유를 알립니다.
pub fn report(result: Result<(), String>, window: &mut Window, cx: &mut App) {
    if let Err(e) = result {
        window.push_notification(Notification::error(e).title("저장하지 못했습니다"), cx);
    }
}

// ── 로그인 ──────────────────────────────────────────────────────────────

struct Login {
    open: Option<Open>,
    user: Option<Entity<InputState>>,
    password: Entity<InputState>,
    error: Option<&'static str>,
    _subs: Vec<Subscription>,
}

pub fn login(open: Open, window: &mut Window, cx: &mut App) {
    let title = format!("{} 로그인", open.target.address());
    let form = cx.new(|cx: &mut Context<Login>| {
        let user = open.target.user().map(str::to_owned);
        let user = user.map(|user| cx.new(|cx| InputState::new(window, cx).default_value(user)));
        let password = cx.new(|cx| InputState::new(window, cx).masked(true));
        let enter = |this: &mut Login, _: &Entity<InputState>, event: &InputEvent, window: &mut Window, cx: &mut Context<Login>| {
            if let InputEvent::PressEnter { .. } = event {
                this.connect(window, cx);
            }
        };
        let subs = user.iter().chain([&password]).map(|input| cx.subscribe_in(input, window, enter)).collect();
        Login { open: Some(open), user, password, error: None, _subs: subs }
    });
    let focus = Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if focus.replace(false) {
            let form = form.read(cx);
            let empty_user = form.user.as_ref().filter(|u| u.read(cx).value().is_empty());
            empty_user.unwrap_or(&form.password).focus_handle(cx).focus(window, cx);
        }
        dialog.w(px(420.)).overlay_closable(false).title(title.clone()).child(form.clone())
    });
}

impl Login {
    fn connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let user = self.user.as_ref().map(|u| u.read(cx).value().trim().to_owned());
        if user.as_deref() == Some("") {
            self.error = Some("사용자 이름을 입력하십시오.");
            return cx.notify();
        }
        let Some(mut open) = self.open.take() else { return };
        if let Some(user) = user {
            open.target.set_user(user);
        }
        open.password = self.password.read(cx).value().to_string();
        window.close_dialog(cx);
        cx.defer(move |cx| workspace::launch(open, cx));
    }
}

impl Render for Login {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let label = |text: &'static str| div().text_xs().text_color(muted).child(text);
        v_flex()
            .gap_3()
            .children(
                self.user.as_ref().map(|user| v_flex().gap_1().child(label("사용자 이름")).child(Input::new(user))),
            )
            .child(v_flex().gap_1().child(label("비밀번호")).child(Input::new(&self.password).mask_toggle()))
            .child(div().text_xs().text_color(muted).child("비밀번호는 저장하지 않습니다."))
            .children(self.error.map(|e| div().text_sm().text_color(cx.theme().danger).child(e)))
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(Button::new("cancel").ghost().label("취소").on_click(|_, window, cx| window.close_dialog(cx)))
                    .child(Button::new("connect").primary().label("연결").on_click(
                        cx.listener(|this, _, window, cx| this.connect(window, cx)),
                    )),
            )
    }
}

// ── 삭제 ────────────────────────────────────────────────────────────────

pub fn delete_profile(id: u64, window: &mut Window, cx: &mut App) {
    let Some(name) = store(cx).profiles.get(id).map(|p| p.name.clone()) else { return };
    window.open_alert_dialog(cx, move |alert, _, _| {
        alert
            .confirm()
            .title(format!("'{name}' 세션을 삭제하겠습니까?"))
            .description("저장한 주소와 설정이 지워집니다. 열린 연결은 그대로 둡니다.")
            .ok_text("삭제")
            .cancel_text("취소")
            .on_ok(move |_, window, cx| {
                let result = cx.global_mut::<Store>().profiles.remove(id);
                report(result, window, cx);
                true
            })
    });
}

// ── MobaXterm 가져오기 ──────────────────────────────────────────────────

pub fn import_sessions(window: &mut Window, cx: &mut App) {
    let chosen = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some("MobaXterm 세션 파일(.mxtsessions, .ini) 선택".into()),
    });
    window
        .spawn(cx, async move |cx| {
            let Ok(Ok(Some(paths))) = chosen.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let read = std::fs::read(&path).map_err(|e| e.to_string());
            let result = read.and_then(|bytes| moba_import::parse(&moba_import::decode(&bytes)));
            let _ = cx.update(|window, cx| match result {
                Ok(import) => confirm_import(import, window, cx),
                Err(e) => window.push_notification(Notification::error(e).title("파일을 읽지 못했습니다"), cx),
            });
        })
        .detach();
}

pub fn confirm_import(import: Import, window: &mut Window, cx: &mut App) {
    let Import { profiles, skipped, notes } = import;
    let count = profiles.len();
    window.open_dialog(cx, move |dialog, _, cx| {
        let muted = cx.theme().muted_foreground;
        let list = |id: &'static str, title: String, lines: Vec<String>, cx: &App| {
            v_flex().gap_1().child(div().text_sm().child(title)).child(
                v_flex()
                    .id(id)
                    .max_h(px(160.))
                    .overflow_y_scroll()
                    .p_2()
                    .rounded(cx.theme().radius)
                    .bg(cx.theme().muted)
                    .text_xs()
                    .children(lines),
            )
        };
        let names = profiles.iter().map(|p| {
            let folder = if p.folder.is_empty() { String::new() } else { format!("{}/", p.folder) };
            format!("{} · {folder}{} · {}", p.target.protocol().label(), p.name, p.target.address())
        });
        let profiles = profiles.clone();
        dialog.w(px(560.)).title("MobaXterm 세션 가져오기").child(
            v_flex()
                .gap_3()
                .child(list("found", format!("가져올 세션 {count}개"), names.collect(), cx))
                .when(!notes.is_empty(), |d| {
                    d.child(list("notes", format!("설정 일부를 가져오지 않는 세션 {}개", notes.len()), notes.clone(), cx))
                })
                .when(!skipped.is_empty(), |d| {
                    d.child(list("skipped", format!("가져오지 못하는 세션 {}개", skipped.len()), skipped.clone(), cx))
                })
                .child(div().text_xs().text_color(muted).child(
                    "비밀번호는 읽지 않습니다. 이미 있는 같은 세션은 건너뜁니다.",
                ))
                .child(
                    h_flex()
                        .justify_end()
                        .gap_2()
                        .child(Button::new("cancel").ghost().label("취소").on_click(|_, window, cx| window.close_dialog(cx)))
                        .when(count > 0, |row| {
                            row.child(Button::new("import").primary().label("가져오기").on_click(move |_, window, cx| {
                                window.close_dialog(cx);
                                match cx.global_mut::<Store>().profiles.import(profiles.clone()) {
                                    Ok(added) => window.push_notification(
                                        Notification::success(format!("세션 {added}개를 추가했습니다.")),
                                        cx,
                                    ),
                                    Err(e) => report(Err(e), window, cx),
                                }
                            }))
                        }),
                ),
        )
    });
}
