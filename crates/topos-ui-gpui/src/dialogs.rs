// SPDX-License-Identifier: MIT OR Apache-2.0

//! 로그인, 가져오기, 삭제 확인처럼 짧게 묻는 창입니다.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::{prelude::*, *};
use gpui_component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_component::checkbox::Checkbox;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::notification::Notification;
use gpui_component::{ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use topos_core::moba_import::{self, Import};
use topos_core::profile::{ProfileStore, Target, Via};
use topos_protocols::ssh_auth::{Answer, Field, Prompt};
use topos_protocols::trust::{Kind, Question};

use crate::commands::Run;
use crate::live;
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
    detail: impl Into<SharedString>,
    ok: &'static str,
    danger: bool,
    window: &mut Window,
    cx: &mut App,
    then: impl Fn(&mut Window, &mut App) + 'static,
) {
    let (then, detail) = (Rc::new(then), detail.into());
    window.open_alert_dialog(cx, move |alert, _, _| {
        let then = then.clone();
        let look = if danger { ButtonVariant::Danger } else { ButtonVariant::Primary };
        alert.confirm().ok_variant(look).title(title.clone()).description(detail.clone()).ok_text(ok).cancel_text("취소").on_ok(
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
    let accept: Run = Rc::new({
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

/// 서버 파일의 권한을 받습니다. `then`에는 새 권한과 폴더 안까지 적용할지를 넘깁니다.
pub fn ask_mode(
    title: String,
    mode: u32,
    folder: bool,
    window: &mut Window,
    cx: &mut App,
    then: impl Fn(u32, bool, &mut Window, &mut App) + 'static,
) {
    let input = cx.new(|cx| InputState::new(window, cx).default_value(format!("{mode:03o}")));
    let inside = Rc::new(Cell::new(false));
    let read = |input: &Entity<InputState>, cx: &App| {
        let text = input.read(cx).value();
        (text.len() == 3).then(|| u32::from_str_radix(&text, 8).ok()).flatten()
    };
    let accept: Run = Rc::new({
        let (input, inside) = (input.clone(), inside.clone());
        move |window, cx| {
            if let Some(mode) = read(&input, cx) {
                window.close_dialog(cx);
                then(mode, inside.get(), window, cx);
            }
        }
    });
    let enter = accept.clone();
    let sub = Rc::new(window.subscribe(&input, cx, move |_, event: &InputEvent, window, cx| match event {
        InputEvent::PressEnter { .. } => enter(window, cx),
        InputEvent::Change => window.refresh(),
        _ => {}
    }));
    window.open_dialog(cx, move |dialog, _, cx| {
        let _keep = &sub;
        let mode = read(&input, cx);
        let muted = cx.theme().muted_foreground;
        let cell = || div().w(px(84.)).flex_none();
        let line = |who: usize, name: &'static str| {
            let boxes = ["읽기", "쓰기", "실행"].into_iter().enumerate().map(|(what, label)| {
                let (bit, input) = (0o400u32 >> (who * 3 + what), input.clone());
                let check = Checkbox::new(("mode", who * 3 + what)).label(label).accessibility_label(format!("{name} {label}"));
                cell().child(check.checked(mode.is_some_and(|m| m & bit != 0)).disabled(mode.is_none()).on_click(
                    move |on, window, cx| {
                        let mode = mode.unwrap_or(0);
                        let mode = if *on { mode | bit } else { mode & !bit };
                        input.update(cx, |input, cx| input.set_value(format!("{mode:03o}"), window, cx));
                        window.refresh();
                    },
                ))
            });
            h_flex().child(cell().text_sm().child(name)).children(boxes)
        };
        let (accept, inside) = (accept.clone(), inside.clone());
        dialog.w(px(420.)).title(title.clone()).child(
            v_flex()
                .gap_3()
                .child(
                    v_flex()
                        .gap_2()
                        .child(line(0, "소유자"))
                        .child(line(1, "그룹"))
                        .child(line(2, "다른 사용자")),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .text_sm()
                        .child(cell().child("숫자로"))
                        .child(div().w(px(84.)).child(Input::new(&input).small()))
                        .when(mode.is_none(), |row| {
                            row.child(div().text_color(cx.theme().danger).child("0~7 숫자 세 자리로 적으십시오."))
                        }),
                )
                .when(folder, |v| {
                    let state = inside.clone();
                    v.child(
                        Checkbox::new("inside").label("폴더 안까지 모두 바꾸기").checked(inside.get()).on_click(move |on, window, _| {
                            state.set(*on);
                            window.refresh();
                        }),
                    )
                    .when(inside.get(), |v| {
                        v.child(div().text_xs().text_color(muted).child(
                            "지금 실행할 수 없는 파일에는 실행 권한을 주지 않고, 링크는 건너뜁니다.",
                        ))
                    })
                })
                .child(
                    h_flex()
                        .justify_end()
                        .gap_2()
                        .child(Button::new("cancel").ghost().label("취소").on_click(|_, window, cx| window.close_dialog(cx)))
                        .child(
                            Button::new("ok")
                                .primary()
                                .label("바꾸기")
                                .disabled(mode.is_none())
                                .on_click(move |_, window, cx| accept(window, cx)),
                        ),
                ),
        )
    });
}

// ── 서버 확인 ───────────────────────────────────────────────────────────

/// 처음 보는 서버이거나 지문이 바뀐 서버이면 계속할지 묻습니다. 창을 그냥 닫으면 연결하지 않습니다.
pub fn trust(question: Question, window: &mut Window, cx: &mut App) {
    let Question { kind, host, port, via, fingerprint, previous, answer } = question;
    if answer.is_closed() {
        return;
    }
    let what = match kind {
        Kind::Ssh => "SSH 서버 키",
        Kind::Rdp => "RDP 서버 인증서",
        Kind::Gateway => "RD Gateway 인증서",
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
        } else if kind == Kind::Gateway {
            "Windows가 이 인증서를 확인하지 못했습니다. 공인 인증서를 쓰는 게이트웨이면 이 창이 나오지 않아야 합니다. \
             관리자가 알려 준 지문과 같은지 확인하십시오. 로그인 정보는 아직 보내지 않았습니다."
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
                    .when(!via.is_empty(), |d| d.child(value("거쳐 온 서버", &via)))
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

const KEEP: &str = "이 컴퓨터에 저장 (Windows 자격 증명 관리자)";

/// 로그인 창에 입력한 값입니다.
pub struct Entered {
    pub target: Target,
    pub password: String,
    /// 연결에 성공하면 비밀번호를 보관할지입니다. 비밀번호를 묻지 않았으면 없습니다.
    pub keep: Option<bool>,
}

type Then = Box<dyn FnOnce(Entered, &mut App)>;

struct Login {
    then: Option<(Target, Then)>,
    user: Option<Entity<InputState>>,
    password: Option<Entity<InputState>>,
    keep: bool,
    error: Option<&'static str>,
    _subs: Vec<Subscription>,
}

/// 사용자 이름과 비밀번호를 묻고, 입력한 값을 `then`에 넘깁니다. SSH는 사용자 이름만 묻습니다. `via`는 거치는
/// 서버들입니다.
pub fn login(
    target: Target,
    via: &str,
    window: &mut Window,
    cx: &mut App,
    then: impl FnOnce(Entered, &mut App) + 'static,
) {
    // 전에 보관한 비밀번호가 있으면 새로 입력한 값으로 바꿔 보관합니다.
    let keep = target.password_entry().map(|entry| entry.via(&target.path(via)));
    let keep = keep.is_some_and(|entry| store(cx).vault.get(&entry).is_some());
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
        Login { then: Some((target, Box::new(then))), user, password, keep, error: None, _subs: subs }
    });
    let focus = Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if focus.replace(false) {
            let form = form.read(cx);
            let empty_user = form.user.as_ref().filter(|u| no_user(&u.read(cx).value()));
            if let Some(first) = empty_user.or(form.password.as_ref()) {
                first.focus_handle(cx).focus(window, cx);
            }
        }
        dialog.w(px(420.)).overlay_closable(false).title(title.clone()).child(form.clone())
    });
}

/// 도메인만 저장한 세션은 `도메인\\`으로 시작합니다.
fn no_user(text: &str) -> bool {
    text.is_empty() || text.ends_with('\\')
}

impl Login {
    fn connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let user = self.user.as_ref().map(|u| u.read(cx).value().trim().to_owned());
        if user.as_deref().is_some_and(no_user) {
            self.error = Some("사용자 이름을 입력하십시오.");
            return cx.notify();
        }
        let Some((mut target, then)) = self.then.take() else { return };
        if let Some(user) = user {
            target.set_user(user);
        }
        let password = self.password.as_ref().map(|p| p.read(cx).value().to_string()).unwrap_or_default();
        let keep = self.password.is_some().then_some(self.keep);
        window.close_dialog(cx);
        cx.defer(move |cx| then(Entered { target, password, keep }, cx));
    }
}

impl Render for Login {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let label = |text: &'static str| div().text_xs().text_color(muted).child(text);
        let rdp = self.then.as_ref().is_some_and(|(target, _)| matches!(target, Target::Rdp { .. }));
        let user = if rdp { "사용자 이름 (도메인이 있으면 도메인\\사용자)" } else { "사용자 이름" };
        v_flex()
            .gap_3()
            .children(self.user.as_ref().map(|input| v_flex().gap_1().child(label(user)).child(Input::new(input))))
            .children(self.password.as_ref().map(|password| {
                v_flex()
                    .gap_3()
                    .child(v_flex().gap_1().child(label("비밀번호")).child(Input::new(password).mask_toggle()))
                    .child(Checkbox::new("keep").label(KEEP).checked(self.keep).on_click(cx.listener(
                        |this, on: &bool, _, cx| {
                            this.keep = *on;
                            cx.notify();
                        },
                    )))
            }))
            .when(self.password.is_none(), |form| {
                form.child(label("비밀번호나 개인키 암호는 서버에 연결한 뒤 필요하면 묻습니다."))
            })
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

// ── 로그인하는 중의 질문 ─────────────────────────────────────────────────────

struct Answers {
    prompt: Option<Prompt>,
    text: String,
    error: Option<String>,
    fields: Vec<(Field, Entity<InputState>)>,
    /// 보관할 수 없는 값이면 없습니다.
    keep: Option<bool>,
    _subs: Vec<Subscription>,
}

/// SSH나 게이트웨이에 로그인하는 중에 필요한 값을 묻습니다. 물을 값이 없으면 안내문에 동의하는지만 묻습니다. 창을
/// 그냥 닫으면 로그인을 취소합니다.
pub fn prompt(mut prompt: Prompt, window: &mut Window, cx: &mut App) {
    if prompt.answer.is_closed() {
        return;
    }
    let title = format!("{} {}", prompt.account, if prompt.fields.is_empty() { "안내문" } else { "로그인" });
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
        Answers { keep: prompt.keep, prompt: Some(prompt), text, error, fields, _subs: subs }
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
            let values = self.fields.iter().map(|(_, input)| input.read(cx).value().to_string()).collect();
            let _ = prompt.answer.send(Answer { values, keep: self.keep.unwrap_or(false) });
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
            .child(match self.keep {
                Some(keep) => Checkbox::new("keep")
                    .label(KEEP)
                    .checked(keep)
                    .on_click(cx.listener(|this, on: &bool, _, cx| {
                        this.keep = Some(*on);
                        cx.notify();
                    }))
                    .into_any_element(),
                None if self.fields.is_empty() => {
                    div().text_xs().text_color(muted).child("동의해야 접속할 수 있습니다.").into_any_element()
                }
                None => div().text_xs().text_color(muted).child("입력한 값은 저장하지 않습니다.").into_any_element(),
            })
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(Button::new("cancel").ghost().label("취소").on_click(|_, window, cx| window.close_dialog(cx)))
                    .child(Button::new("send").primary().label(if self.fields.is_empty() { "동의" } else { "확인" }).on_click(
                        cx.listener(|this, _, window, cx| this.send(window, cx)),
                    )),
            )
    }
}

// ── 삭제 ────────────────────────────────────────────────────────────────

pub fn delete_profile(id: u64, window: &mut Window, cx: &mut App) {
    let Some(profile) = store(cx).profiles.get(id) else { return };
    let (name, entries) = (profile.name.clone(), live::profile_entries(profile, cx));
    let title = format!("'{name}' 세션을 삭제하겠습니까?");
    let through = store(cx).profiles.list().iter().filter(|p| p.via == Via::Session { id }).count();
    let mut detail = "저장한 주소와 설정, 비밀번호가 지워집니다. 열린 연결은 그대로 둡니다.".to_owned();
    if through > 0 {
        detail += &format!(" 이 세션을 거치는 세션 {through}개는 연결 경로를 다시 정해야 접속할 수 있습니다.");
    }
    confirm(title, detail, "삭제", true, window, cx, move |window, cx| {
        let mut result = cx.global_mut::<Store>().profiles.remove(id);
        // 같은 계정을 쓰는 다른 세션이 있으면 비밀번호를 남깁니다.
        let used: Vec<_> = store(cx).profiles.list().iter().flat_map(|p| live::profile_entries(p, cx)).collect();
        for entry in entries.iter().filter(|entry| !used.contains(entry)) {
            result = result.and_then(|()| store(cx).vault.remove(entry));
        }
        report(result, window, cx);
    });
}

/// 저장한 세션의 비밀번호를 지웁니다. 다음에 접속할 때 다시 묻습니다.
pub fn forget_password(id: u64, window: &mut Window, cx: &mut App) {
    let Some(entries) = store(cx).profiles.get(id).map(|p| live::profile_entries(p, cx)) else { return };
    match entries.iter().try_for_each(|entry| store(cx).vault.remove(entry)) {
        Ok(()) => window.push_notification(Notification::success("저장한 비밀번호를 지웠습니다."), cx),
        Err(e) => window.push_notification(Notification::error(e).title("비밀번호를 지우지 못했습니다"), cx),
    }
}

// ── 세션 내보내기와 가져오기 ────────────────────────────────────────────

/// 모든 세션을 고른 파일에 씁니다. 비밀번호는 넣지 않습니다.
pub fn export_sessions(window: &mut Window, cx: &mut App) {
    let folder = std::env::var_os("USERPROFILE").map(std::path::PathBuf::from).unwrap_or_default();
    let chosen = cx.prompt_for_new_path(&folder.join("Documents"), Some("ToposWeaver 세션.json"));
    window
        .spawn(cx, async move |cx| {
            let Ok(Ok(Some(mut path))) = chosen.await else { return };
            // 파일 창은 적은 이름 그대로만 겹치는지 확인하므로, 확장자를 붙인 이름은 여기서 묻습니다.
            let added = path.extension().is_none();
            if added {
                path.set_extension("json");
            }
            let _ = cx.update(|window, cx| {
                if !(added && path.exists()) {
                    return write_export(&path, window, cx);
                }
                let title = "파일을 바꾸시겠습니까?".to_owned();
                let detail = format!("{}\n이미 있는 파일입니다.", path.display());
                confirm(title, detail, "바꾸기", true, window, cx, move |window, cx| write_export(&path, window, cx));
            });
        })
        .detach();
}

fn write_export(path: &std::path::Path, window: &mut Window, cx: &mut App) {
    let count = store(cx).profiles.list().len();
    match store(cx).profiles.export(path) {
        Ok(()) => {
            let text = format!("{}\n비밀번호와 개인키 파일은 들어 있지 않습니다.", path.display());
            let title = format!("세션 {count}개를 내보냈습니다");
            window.push_notification(Notification::success(text).title(title), cx);
        }
        Err(e) => window.push_notification(Notification::error(e).title("내보내지 못했습니다"), cx),
    }
}

/// 이 앱에서 내보낸 파일과 MobaXterm 파일을 구분해 읽습니다.
fn read_sessions(path: &std::path::Path) -> Result<Import, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let text = moba_import::decode(&bytes);
    if text.trim_start().starts_with('{') {
        let profiles = ProfileStore::read_exported(path)?;
        return Ok(Import { profiles, ..Default::default() });
    }
    moba_import::parse(&text)
}


pub fn import_sessions(window: &mut Window, cx: &mut App) {
    let chosen = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        // 이 글은 파일 창의 확인 단추 이름이 됩니다.
        prompt: Some("가져올 파일 선택".into()),
    });
    window
        .spawn(cx, async move |cx| {
            let Ok(Ok(Some(paths))) = chosen.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let result = read_sessions(&path);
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
        dialog.w(px(560.)).title("세션 가져오기").child(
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
                    "비밀번호는 가져오지 않습니다. 이미 있는 같은 세션은 건너뜁니다.",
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
