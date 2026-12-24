// SPDX-License-Identifier: MIT OR Apache-2.0

//! 세션 편집 창입니다. 위에서 프로토콜을 고르고, 기본 설정과 고급 설정을 나눠 입력합니다.

use gpui::{prelude::*, *};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{ActiveTheme as _, Icon, Selectable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use topos_core::local_shell::{LocalShellOption, detect_local_shells};
use topos_core::profile::{Profile, Protocol, Target, valid_host};
use topos_core::settings::SettingsData;

use crate::options::{FIELDS, KEY_FILE, OptionsForm, setting_row};
use crate::store::{Store, store};
use crate::{theme, workspace};

/// 0×0은 연결할 때의 탭 크기에 맞춥니다.
const RDP_SIZES: [(u16, u16); 8] =
    [(0, 0), (1024, 768), (1280, 720), (1280, 1024), (1366, 768), (1600, 900), (1920, 1080), (2560, 1440)];

struct Editor {
    /// 새 세션이면 0입니다.
    id: u64,
    protocol: Protocol,
    advanced: bool,
    favorite: bool,
    last_used: Option<i64>,
    name: Entity<InputState>,
    folder: Entity<InputState>,
    tags: Entity<InputState>,
    host: Entity<InputState>,
    port: Entity<InputState>,
    user: Entity<InputState>,
    device: Entity<InputState>,
    baud: Entity<InputState>,
    program: Entity<InputState>,
    args: Entity<InputState>,
    size: (u16, u16),
    options: Entity<OptionsForm>,
    shells: Vec<LocalShellOption>,
    ports: Vec<String>,
    error: Option<String>,
    _subs: Vec<Subscription>,
}

pub fn open(id: Option<u64>, window: &mut Window, cx: &mut App) {
    let profile = id.and_then(|id| store(cx).profiles.get(id).cloned());
    show(profile, window, cx);
}

/// 주소로 연 세션을 저장할 때 씁니다.
pub fn save_as(target: Target, window: &mut Window, cx: &mut App) {
    let options = store(cx).settings.clone();
    let name = target.address();
    let profile =
        Profile { id: 0, name, folder: String::new(), tags: vec![], favorite: false, last_used: None, target, options };
    show(Some(profile), window, cx);
}

fn show(profile: Option<Profile>, window: &mut Window, cx: &mut App) {
    let new = profile.as_ref().is_none_or(|p| p.id == 0);
    let editor = cx.new(|cx| Editor::new(profile, window, cx));
    let focus = std::cell::Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if focus.replace(false) {
            let first = editor.read(cx).first_field();
            first.focus_handle(cx).focus(window, cx);
        }
        dialog
            .w(px(680.))
            .overlay_closable(false)
            .title(if new { "새 세션" } else { "세션 편집" })
            .child(editor.clone())
    });
}

/// 인자는 띄어쓰기로 나누고, 공백이 든 인자는 큰따옴표로 묶습니다.
fn split_args(text: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let (mut quoted, mut started) = (false, false);
    for c in text.chars() {
        match c {
            '"' => (quoted, started) = (!quoted, true),
            c if c.is_whitespace() && !quoted => {
                if std::mem::take(&mut started) {
                    args.push(std::mem::take(&mut current));
                }
            }
            c => {
                current.push(c);
                started = true;
            }
        }
    }
    if started {
        args.push(current);
    }
    args
}

fn join_args(args: &[String]) -> String {
    let quote = |a: &String| if a.is_empty() || a.contains(char::is_whitespace) { format!("\"{a}\"") } else { a.clone() };
    args.iter().map(quote).collect::<Vec<_>>().join(" ")
}

impl Editor {
    fn new(profile: Option<Profile>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let settings = store(cx).settings.clone();
        let p = profile.unwrap_or_else(|| Profile {
            id: 0,
            name: String::new(),
            folder: String::new(),
            tags: vec![],
            favorite: false,
            last_used: None,
            target: Target::Ssh { host: String::new(), port: 22, user: String::new() },
            options: SettingsData::clone(&settings),
        });
        let protocol = p.target.protocol();
        let (mut host, mut port, mut size) = (String::new(), protocol.default_port().unwrap_or(22), (0, 0));
        let (mut device, mut baud, mut program, mut args) = (String::new(), 115_200, String::new(), String::new());
        let user = p.target.user().unwrap_or_default().to_owned();
        match &p.target {
            Target::Rdp { host: h, port: n, width, height, .. } => (host, port, size) = (h.clone(), *n, (*width, *height)),
            Target::Ssh { host: h, port: n, .. } | Target::Vnc { host: h, port: n } | Target::Telnet { host: h, port: n } => {
                (host, port) = (h.clone(), *n);
            }
            Target::Serial { port_name, baud: b } => (device, baud) = (port_name.clone(), *b),
            Target::Local { program: p, args: a } => (program, args) = (p.clone(), join_args(a)),
        }
        let mut input = |value: String, hint: &'static str| {
            cx.new(|cx| InputState::new(window, cx).default_value(value).placeholder(hint))
        };
        let mut this = Self {
            id: p.id,
            protocol,
            advanced: false,
            favorite: p.favorite,
            last_used: p.last_used,
            name: input(p.name, "비우면 주소를 이름으로 씁니다"),
            folder: input(p.folder, "예: 운영/웹"),
            tags: input(p.tags.join(", "), "쉼표로 구분"),
            host: input(host, "예: 192.168.0.10"),
            port: input(port.to_string(), ""),
            user: input(user, "비우면 연결할 때 묻습니다"),
            device: input(device, "예: COM3"),
            baud: input(baud.to_string(), ""),
            program: input(program, "실행 파일"),
            args: input(args, "실행 인자"),
            size,
            options: cx.new(|cx| OptionsForm::new(p.options, window, cx)),
            shells: detect_local_shells(),
            ports: topos_protocols::serial::available_ports(),
            error: None,
            _subs: vec![],
        };
        for field in [&this.name, &this.host, &this.port, &this.user, &this.device, &this.baud, &this.program] {
            this._subs.push(cx.subscribe_in(field, window, |this: &mut Self, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => this.save(true, window, cx),
                InputEvent::Change if this.error.take().is_some() => cx.notify(),
                _ => {}
            }));
        }
        this
    }

    fn first_field(&self) -> Entity<InputState> {
        match self.protocol {
            Protocol::Serial => self.device.clone(),
            Protocol::Local => self.program.clone(),
            _ => self.host.clone(),
        }
    }

    fn choose(&mut self, protocol: Protocol, window: &mut Window, cx: &mut Context<Self>) {
        // 기본 포트를 그대로 두었을 때만 새 프로토콜의 기본 포트로 바꿉니다.
        let port = self.port.read(cx).value();
        if self.protocol.default_port().is_none_or(|p| p.to_string() == port.as_ref())
            && let Some(port) = protocol.default_port()
        {
            self.port.update(cx, |input, cx| input.set_value(port.to_string(), window, cx));
        }
        self.protocol = protocol;
        self.error = None;
        cx.notify();
    }

    fn target(&self, cx: &App) -> Result<Target, String> {
        let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_owned();
        match self.protocol {
            Protocol::Serial => {
                let port_name = text(&self.device);
                if port_name.is_empty() {
                    return Err("포트 이름을 입력하십시오.".into());
                }
                let baud = text(&self.baud).parse().ok().filter(|b| *b > 0).ok_or("통신 속도를 확인하십시오.")?;
                Ok(Target::Serial { port_name, baud })
            }
            Protocol::Local => {
                let program = text(&self.program);
                if program.is_empty() {
                    return Err("실행할 셸을 고르거나 입력하십시오.".into());
                }
                Ok(Target::Local { program, args: split_args(&text(&self.args)) })
            }
            protocol => {
                let host = text(&self.host);
                if !valid_host(&host) {
                    return Err("주소를 확인하십시오.".into());
                }
                let port = text(&self.port).parse().ok().filter(|p| *p != 0).ok_or("포트 번호를 확인하십시오.")?;
                let user = text(&self.user);
                Ok(match protocol {
                    Protocol::Ssh => Target::Ssh { host, port, user },
                    Protocol::Rdp => Target::Rdp { host, port, user, width: self.size.0, height: self.size.1 },
                    Protocol::Vnc => Target::Vnc { host, port },
                    _ => Target::Telnet { host, port },
                })
            }
        }
    }

    fn save(&mut self, connect: bool, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        let target = match self.target(cx) {
            Ok(target) => target,
            Err(e) => {
                self.advanced = false;
                return self.error = Some(e);
            }
        };
        if let Some(label) = self.options.read(cx).invalid(self.protocol, cx) {
            self.advanced = true;
            return self.error = Some(format!("'{label}' 값을 확인하십시오."));
        }
        let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_owned();
        let name = Some(text(&self.name)).filter(|n| !n.is_empty()).unwrap_or_else(|| target.address());
        let tags = text(&self.tags).split(',').map(|t| t.trim().to_owned()).filter(|t| !t.is_empty()).collect();
        let profile = Profile {
            id: self.id,
            name,
            folder: text(&self.folder).trim_matches('/').to_owned(),
            tags,
            favorite: self.favorite,
            last_used: self.last_used,
            target,
            options: self.options.read(cx).data.clone(),
        };
        match cx.global_mut::<Store>().profiles.save(profile) {
            Ok(id) => {
                window.close_dialog(cx);
                if connect {
                    window.defer(cx, move |window, cx| workspace::open_profile(id, window, cx));
                }
            }
            Err(e) => self.error = Some(format!("저장하지 못했습니다. {e}")),
        }
    }

    fn basic(&self, cx: &mut Context<Self>) -> Div {
        let line = |label: &'static str, input: &Entity<InputState>, cx: &App| {
            v_flex()
                .flex_1()
                .gap_1()
                .child(div().text_xs().text_color(cx.theme().muted_foreground).child(label))
                .child(Input::new(input))
        };
        let form = v_flex().gap_3();
        let form = match self.protocol {
            Protocol::Serial => form
                .child(
                    h_flex()
                        .gap_3()
                        .items_start()
                        .child(line("포트", &self.device, cx))
                        .child(line("통신 속도(bps)", &self.baud, cx)),
                )
                .when(!self.ports.is_empty(), |form| {
                    form.child(h_flex().flex_wrap().gap_1().children(self.ports.iter().enumerate().map(|(i, port)| {
                        let name = port.clone();
                        Button::new(("port", i)).small().label(port.clone()).on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.device.update(cx, |input, cx| input.set_value(name.clone(), window, cx));
                            },
                        ))
                    })))
                }),
            Protocol::Local => form
                .child(h_flex().flex_wrap().gap_1().children(self.shells.iter().enumerate().map(|(i, shell)| {
                    let shell = shell.clone();
                    Button::new(("shell", i)).small().label(shell.name.clone()).on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.program.update(cx, |i, cx| i.set_value(shell.program.clone(), window, cx));
                            this.args.update(cx, |i, cx| i.set_value(join_args(&shell.args), window, cx));
                        },
                    ))
                })))
                .child(line("셸", &self.program, cx))
                .child(line("인자", &self.args, cx)),
            protocol => form
                .child(
                    h_flex()
                        .gap_3()
                        .items_start()
                        .child(line("주소", &self.host, cx))
                        .child(div().w_24().child(line("포트", &self.port, cx))),
                )
                .when(matches!(protocol, Protocol::Ssh | Protocol::Rdp), |form| {
                    form.child(line("사용자 이름", &self.user, cx))
                })
                .when(protocol == Protocol::Ssh, |form| {
                    let control = self.options.update(cx, |options, cx| options.file(KEY_FILE, false, cx));
                    let muted = cx.theme().muted_foreground;
                    form.child(
                        v_flex()
                            .gap_1()
                            .child(div().text_xs().text_color(muted).child("개인키 파일"))
                            .child(control)
                            .child(div().text_xs().text_color(muted).child(
                                "비우면 SSH agent의 키를 쓰고, 없으면 비밀번호를 묻습니다.",
                            )),
                    )
                })
                .when(protocol == Protocol::Rdp, |form| {
                    form.child(
                        v_flex()
                            .gap_1()
                            .child(div().text_xs().text_color(cx.theme().muted_foreground).child("화면 크기"))
                            .child(h_flex().flex_wrap().gap_1().children(RDP_SIZES.iter().enumerate().map(|(i, size)| {
                                let label = if *size == (0, 0) { "탭 크기에 맞춤".into() } else { format!("{}×{}", size.0, size.1) };
                                Button::new(("size", i)).small().label(label).selected(self.size == *size).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.size = *size;
                                        cx.notify();
                                    }),
                                )
                            }))),
                    )
                }),
        };
        form.child(div().h_px().my_1().bg(cx.theme().border)).child(line("세션 이름", &self.name, cx)).child(
            h_flex().gap_3().items_start().child(line("폴더", &self.folder, cx)).child(line("태그", &self.tags, cx)),
        )
    }

    fn advanced(&self, cx: &mut Context<Self>) -> Div {
        let rows: Vec<_> = FIELDS
            .iter()
            .enumerate()
            .filter(|(i, f)| f.protocol == self.protocol && !f.tuning && *i != KEY_FILE)
            .map(|(i, f)| {
                let control = self.options.update(cx, |form, cx| form.control(i, cx));
                setting_row(f.label, f.help, control, cx)
            })
            .collect();
        v_flex().children(rows)
    }

    fn has_advanced(&self) -> bool {
        FIELDS.iter().any(|f| f.protocol == self.protocol && !f.tuning)
    }
}

impl Render for Editor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let advanced = self.advanced && self.has_advanced();
        let page = |name: &'static str, label: &'static str, on: bool| {
            Button::new(name).small().ghost().selected(advanced == on).label(label).on_click(cx.listener(
                move |this: &mut Self, _, _, cx| {
                    this.advanced = on;
                    cx.notify();
                },
            ))
        };
        let pages = h_flex()
            .gap_1()
            .child(page("basic", "기본 설정", false))
            .when(self.has_advanced(), |tabs| tabs.child(page("advanced", "고급 설정", true)));
        v_flex()
            .gap_4()
            .child(h_flex().gap_1().children(Protocol::ALL.map(|p| {
                let on = self.protocol == p;
                let tint = theme::protocol_color(p, cx);
                let hover = cx.theme().list_hover;
                v_flex()
                    .id(p.label())
                    .flex_1()
                    .py_2()
                    .gap_1()
                    .items_center()
                    .rounded(cx.theme().radius)
                    .border_1()
                    .border_color(if on { cx.theme().ring } else { transparent_black() })
                    .when(on, |d| d.bg(cx.theme().list_active))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .child(Icon::new(theme::protocol_icon(p)).text_color(tint))
                    .child(div().text_xs().child(p.label()))
                    .on_click(cx.listener(move |this, _, window, cx| this.choose(p, window, cx)))
            })))
            .child(pages)
            .child(
                div()
                    .id("form")
                    .min_h(px(290.))
                    .max_h(px(420.))
                    .overflow_y_scroll()
                    .child(if advanced { self.advanced(cx) } else { self.basic(cx) }),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .text_color(cx.theme().danger)
                            .children(self.error.clone()),
                    )
                    .child(Button::new("cancel").ghost().label("취소").on_click(|_, window, cx| window.close_dialog(cx)))
                    .child(Button::new("save").label("저장").on_click(
                        cx.listener(|this, _, window, cx| this.save(false, window, cx)),
                    ))
                    .child(Button::new("save-connect").primary().label("저장 후 접속").on_click(
                        cx.listener(|this, _, window, cx| this.save(true, window, cx)),
                    )),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{join_args, split_args};

    #[test]
    fn arguments_round_trip() {
        for text in ["", "--login -i", r#"-d "내 배포판" """#] {
            assert_eq!(join_args(&split_args(text)), text);
        }
        assert_eq!(split_args(r#"  a  "b c"d "#), ["a", "b cd"]);
    }
}
