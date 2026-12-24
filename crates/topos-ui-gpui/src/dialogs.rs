// SPDX-License-Identifier: MIT OR Apache-2.0

//! 로그인, 가져오기, 삭제 확인처럼 짧게 묻는 창입니다.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::{prelude::*, *};
use gpui_component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::notification::Notification;
use gpui_component::{ActiveTheme as _, WindowExt as _, h_flex, v_flex};
use topos_core::moba_import::{self, Import};
use topos_core::profile::Target;
use topos_protocols::ssh_auth::{Field, Prompt};
use topos_protocols::trust::{Kind, Question};

use crate::store::{Store, store};

/// 저장에 실패했으면 이유를 알립니다.
pub fn report(result: Result<(), String>, window: &mut Window, cx: &mut App) {
    if let Err(e) = result {
        window.push_notification(Notification::error(e).title("저장하지 못했습니다"), cx);
    }
}

/// 되돌리기 어려운 일을 하기 전에 묻습니다. `danger`면 확인 단추를 붉게 표시합니다.
pub fn confirm(
    title: String,
    detail: &'static str,
    ok: &'static str,
    danger: bool,
    window: &mut Window,
    cx: &mut App,
    then: impl Fn(&mut Window, &mut App) + 'static,
) {
    let then = Rc::new(then);
    window.open_alert_dialog(cx, move |alert, _, _| {
        let then = then.clone();
        let look = if danger { ButtonVariant::Danger } else { ButtonVariant::Primary };
        alert.confirm().ok_variant(look).title(title.clone()).description(detail).ok_text(ok).cancel_text("취소").on_ok(
            move |_, window, cx| {
                // 이 창이 닫힌 뒤에 실행해야 다른 창을 이어서 열 수 있습니다.
                let then = then.clone();
                window.defer(cx, move |window, cx| then(window, cx));
                true
            },
        )
    });
}

/// 이름 하나를 받습니다. `then`이 오류를 반환하면 창을 닫지 않고 보여 줍니다.
pub fn ask_name(
    title: &'static str,
    initial: &str,
    ok: &'static str,
    window: &mut Window,
    cx: &mut App,
    then: impl Fn(String, &mut Window, &mut App) -> Result<(), &'static str> + 'static,
) {
    let input = cx.new(|cx| InputState::new(window, cx).default_value(initial.to_owned()));
    let error = Rc::new(Cell::new(None));
    let accept: Rc<dyn Fn(&mut Window, &mut App)> = Rc::new({
        let (input, error) = (input.clone(), error.clone());
        move |window, cx| {
            let name = input.read(cx).value().trim().to_owned();
            match then(name, window, cx) {
                Ok(()) => window.close_dialog(cx),
                Err(e) => {
                    error.set(Some(e));
                    window.refresh();
                }
            }
        }
    });
    let enter = accept.clone();
    let sub = Rc::new(window.subscribe(&input, cx, move |_, event: &InputEvent, window, cx| {
        if let InputEvent::PressEnter { .. } = event {
            enter(window, cx);
        }
    }));
    let focus = Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        let _keep = &sub;
        if focus.replace(false) {
            input.focus_handle(cx).focus(window, cx);
            // 바로 고쳐 쓸 수 있게 확장자 앞까지 골라 둡니다.
            input.update(cx, |input, cx| {
                let name = input.value();
                let stem = name.rfind('.').filter(|i| *i > 0).unwrap_or(name.len());
                input.set_selected_range(0..stem, cx);
            });
        }
        let accept = accept.clone();
        dialog.w(px(420.)).title(title).child(
            v_flex()
                .gap_3()
                .child(Input::new(&input))
                .children(error.get().map(|e| div().text_sm().text_color(cx.theme().danger).child(e)))
                .child(
                    h_flex()
                        .justify_end()
                        .gap_2()
                        .child(Button::new("cancel").ghost().label("취소").on_click(|_, window, cx| window.close_dialog(cx)))
                        .child(Button::new("ok").primary().label(ok).on_click(move |_, window, cx| accept(window, cx))),
                ),
        )
    });
}

// ── 서버 확인 ───────────────────────────────────────────────────────────

/// 처음 보는 서버이거나 지문이 바뀐 서버이면 계속할지 묻습니다. 창을 그냥 닫으면 연결하지 않습니다.
pub fn trust(question: Question, window: &mut Window, cx: &mut App) {
    let Question { kind, host, port, fingerprint, previous, answer } = question;
    if answer.is_closed() {
        return;
    }
    let what = match kind {
        Kind::Ssh => "SSH 서버 키",
        Kind::Rdp => "RDP 서버 인증서",
    };
    let answer = Rc::new(RefCell::new(Some(answer)));
    window.open_dialog(cx, move |dialog, _, cx| {
        let theme = cx.theme();
        let changed = previous.is_some();
        let value = |label: &'static str, text: &str| {
            v_flex()
                .gap_1()
                .child(div().text_xs().text_color(theme.muted_foreground).child(label))
                .child(div().p_2().rounded(theme.radius).bg(theme.muted).text_xs().child(text.to_owned()))
        };
        let reply = |yes: bool| {
            let answer = answer.clone();
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                if let Some(answer) = answer.borrow_mut().take() {
                    let _ = answer.send(yes);
                }
                window.close_dialog(cx);
            }
        };
        let explain = if changed {
            "전에 저장한 지문과 다릅니다. 서버를 다시 설치했거나 인증서를 새로 만들었을 수 있지만, 다른 컴퓨터가 \
             중간에서 비밀번호를 가로채려는 것일 수도 있습니다. 서버 관리자에게 확인하기 전에는 접속하지 마십시오."
        } else {
            "이 서버에 처음 접속합니다. 서버 관리자가 알려 준 지문과 같은지 확인하십시오. 비밀번호는 아직 보내지 \
             않았습니다."
        };
        dialog
            .w(px(560.))
            .overlay_closable(false)
            .title(if changed { format!("{what}가 바뀌었습니다") } else { format!("처음 보는 {what}입니다") })
            .child(
                v_flex()
                    .gap_3()
                    .child(div().text_sm().when(changed, |d| d.text_color(theme.danger)).child(explain))
                    .child(value("주소", &format!("{host}:{port}")))
                    .children(previous.as_ref().map(|p| value("전에 저장한 지문", p)))
                    .child(value("지금 받은 지문", &fingerprint))
                    .child(
                        h_flex()
                            .justify_end()
                            .gap_2()
                            .child(Button::new("refuse").label("접속 안 함").on_click(reply(false)))
                            .child(
                                Button::new("accept")
                                    .map(|b| if changed { b.danger() } else { b.primary() })
                                    .label(if changed { "새 지문을 저장하고 접속" } else { "지문을 저장하고 접속" })
                                    .on_click(reply(true)),
                            ),
                    ),
            )
    });
}

// ── 로그인 ──────────────────────────────────────────────────────────────

type Then = Box<dyn FnOnce(Target, String, &mut App)>;

struct Login {
    then: Option<(Target, Then)>,
    user: Option<Entity<InputState>>,
    password: Option<Entity<InputState>>,
    error: Option<&'static str>,
    _subs: Vec<Subscription>,
}

/// 사용자 이름과 비밀번호를 묻고, 입력한 값을 `then`에 넘깁니다. SSH는 사용자 이름만 묻습니다.
pub fn login(
    target: Target,
    window: &mut Window,
    cx: &mut App,
    then: impl FnOnce(Target, String, &mut App) + 'static,
) {
    let title = format!("{} 로그인", target.address());
    let form = cx.new(|cx: &mut Context<Login>| {
        let user = target.user().map(str::to_owned);
        let user = user.map(|user| cx.new(|cx| InputState::new(window, cx).default_value(user)));
        let ssh = matches!(target, Target::Ssh { .. });
        let password = (!ssh).then(|| cx.new(|cx| InputState::new(window, cx).masked(true)));
        let enter = |this: &mut Login, _: &Entity<InputState>, event: &InputEvent, window: &mut Window, cx: &mut Context<Login>| {
            if let InputEvent::PressEnter { .. } = event {
                this.connect(window, cx);
            }
        };
        let subs = user.iter().chain(&password).map(|input| cx.subscribe_in(input, window, enter)).collect();
        Login { then: Some((target, Box::new(then))), user, password, error: None, _subs: subs }
    });
    let focus = Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if focus.replace(false) {
            let form = form.read(cx);
            let empty_user = form.user.as_ref().filter(|u| u.read(cx).value().is_empty());
            if let Some(first) = empty_user.or(form.password.as_ref()) {
                first.focus_handle(cx).focus(window, cx);
            }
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
        let Some((mut target, then)) = self.then.take() else { return };
        if let Some(user) = user {
            target.set_user(user);
        }
        let password = self.password.as_ref().map(|p| p.read(cx).value().to_string()).unwrap_or_default();
        window.close_dialog(cx);
        cx.defer(move |cx| then(target, password, cx));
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
            .children(self.password.as_ref().map(|password| {
                v_flex().gap_1().child(label("비밀번호")).child(Input::new(password).mask_toggle())
            }))
            .child(div().text_xs().text_color(muted).child(match self.password {
                Some(_) => "비밀번호는 저장하지 않습니다.",
                None => "비밀번호나 개인키 암호는 서버에 연결한 뒤 필요하면 묻습니다.",
            }))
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

// ── SSH 로그인 질문 ─────────────────────────────────────────────────────

struct Answers {
    prompt: Option<Prompt>,
    text: String,
    error: Option<String>,
    fields: Vec<(Field, Entity<InputState>)>,
    _subs: Vec<Subscription>,
}

/// SSH로 로그인하는 중에 필요한 값을 묻습니다. 창을 그냥 닫으면 로그인을 취소합니다.
pub fn prompt(mut prompt: Prompt, window: &mut Window, cx: &mut App) {
    if prompt.answer.is_closed() {
        return;
    }
    let title = format!("{} 로그인", prompt.account);
    let form = cx.new(|cx: &mut Context<Answers>| {
        let fields: Vec<_> = std::mem::take(&mut prompt.fields)
            .into_iter()
            .map(|field| {
                let input = cx.new(|cx| InputState::new(window, cx).masked(field.secret));
                (field, input)
            })
            .collect();
        let subs = fields.iter().enumerate().map(|(i, (_, input))| {
            cx.subscribe_in(input, window, move |this: &mut Answers, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    // 마지막 칸이 아니면 다음 칸으로 갑니다.
                    match this.fields.get(i + 1) {
                        Some((_, next)) => next.focus_handle(cx).focus(window, cx),
                        None => this.send(window, cx),
                    }
                }
            })
        });
        let subs = subs.collect();
        let (text, error) = (std::mem::take(&mut prompt.text), prompt.error.take());
        Answers { prompt: Some(prompt), text, error, fields, _subs: subs }
    });
    let waiting = form.downgrade();
    let focus = Cell::new(true);
    let dialog = window.open_dialog(cx, move |dialog, window, cx| {
        if focus.replace(false) && let Some((_, first)) = form.read(cx).fields.first() {
            first.focus_handle(cx).focus(window, cx);
        }
        dialog.w(px(460.)).overlay_closable(false).title(title.clone()).child(form.clone())
    });
    // 탭을 닫거나 서버가 끊으면 답이 필요 없으므로 창도 닫습니다.
    window
        .spawn(cx, async move |cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(300)).await;
                let gone = waiting.read_with(cx, |form, _| form.prompt.as_ref().map(|p| p.answer.is_closed()));
                match gone {
                    Ok(Some(false)) => {}
                    Ok(Some(true)) => {
                        let _ = cx.update(|window, cx| window.close_dialog_by_id(dialog, cx));
                        return;
                    }
                    Ok(None) | Err(_) => return,
                }
            }
        })
        .detach();
}

impl Answers {
    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(prompt) = self.prompt.take() {
            let answers = self.fields.iter().map(|(_, input)| input.read(cx).value().to_string()).collect();
            let _ = prompt.answer.send(answers);
            window.close_dialog(cx);
        }
    }
}

impl Render for Answers {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        v_flex()
            .gap_3()
            .when(!self.text.is_empty(), |form| {
                form.child(
                    v_flex()
                        .id("about")
                        .max_h(px(200.))
                        .overflow_y_scroll()
                        .text_sm()
                        .children(self.text.lines().map(|line| div().child(line.to_owned()))),
                )
            })
            .children(self.error.clone().map(|e| div().text_sm().text_color(cx.theme().danger).child(e)))
            .children(self.fields.iter().map(|(field, input)| {
                let input = Input::new(input);
                v_flex()
                    .gap_1()
                    .child(div().text_xs().text_color(muted).child(field.label.clone()))
                    .child(if field.secret { input.mask_toggle() } else { input })
            }))
            .child(div().text_xs().text_color(muted).child("입력한 값은 저장하지 않습니다."))
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(Button::new("cancel").ghost().label("취소").on_click(|_, window, cx| window.close_dialog(cx)))
                    .child(Button::new("send").primary().label("확인").on_click(
                        cx.listener(|this, _, window, cx| this.send(window, cx)),
                    )),
            )
    }
}

// ── 삭제 ────────────────────────────────────────────────────────────────

pub fn delete_profile(id: u64, window: &mut Window, cx: &mut App) {
    let Some(name) = store(cx).profiles.get(id).map(|p| p.name.clone()) else { return };
    let title = format!("'{name}' 세션을 삭제하겠습니까?");
    confirm(title, "저장한 주소와 설정이 지워집니다. 열린 연결은 그대로 둡니다.", "삭제", true, window, cx, move |window, cx| {
        let result = cx.global_mut::<Store>().profiles.remove(id);
        report(result, window, cx);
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
