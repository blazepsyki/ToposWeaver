// SPDX-License-Identifier: MIT OR Apache-2.0

//! 세션 편집 창입니다. 위에서 프로토콜을 고르고, 기본 설정과 고급 설정을 나눠 입력합니다.

use gpui::{prelude::*, *};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::checkbox::Checkbox;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{ActiveTheme as _, Icon, Selectable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use topos_core::connection::split_domain;
use topos_core::local_shell::{LocalShellOption, detect_local_shells};
use topos_core::profile::{Gateway, GatewayLogin, Profile, Protocol, ProxyKind, Step, Target, Via, valid_host};
use topos_core::settings::SettingsData;

use crate::options::{FIELDS, KEY_FILE, OptionsForm, setting_row};
use crate::store::{Store, store};
use crate::tunnels::{pick_session, ssh_sessions};
use crate::{theme, workspace};

/// 0×0은 연결할 때의 탭 크기에 맞춥니다.
const RDP_SIZES: [(u16, u16); 8] =
    [(0, 0), (1024, 768), (1280, 720), (1280, 1024), (1366, 768), (1600, 900), (1920, 1080), (2560, 1440)];

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Basic,
    Route,
    Advanced,
}

/// 연결 경로에서 고른 방법입니다. 다른 방법을 골라도 입력한 값은 남깁니다.
#[derive(Clone, Copy, PartialEq)]
enum Way {
    Direct,
    Session,
    Proxy,
}

/// RD Gateway에 로그인하는 방법입니다.
#[derive(Clone, Copy, PartialEq)]
enum GateLogin {
    Same,
    Account,
    Web,
}

fn proxy_port(kind: ProxyKind) -> u16 {
    match kind {
        ProxyKind::Socks5 => 1080,
        ProxyKind::Http => 8080,
    }
}

struct Editor {
    /// 새 세션이면 0입니다.
    id: u64,
    protocol: Protocol,
    page: Page,
    way: Way,
    gateway: u64,
    gateways: ScrollHandle,
    proxy: ProxyKind,
    proxy_host: Entity<InputState>,
    proxy_port: Entity<InputState>,
    proxy_user: Entity<InputState>,
    /// RD Gateway를 거칠지입니다. RDP에서만 씁니다.
    rdgw: bool,
    rdgw_login: GateLogin,
    rdgw_host: Entity<InputState>,
    rdgw_port: Entity<InputState>,
    rdgw_user: Entity<InputState>,
    favorite: bool,
    last_used: Option<i64>,
    name: Entity<InputState>,
    folder: Entity<InputState>,
    tags: Entity<InputState>,
    host: Entity<InputState>,
    port: Entity<InputState>,
    user: Entity<InputState>,
    /// RDP에서만 씁니다. 저장할 때 사용자 이름 앞에 붙입니다.
    domain: Entity<InputState>,
    device: Entity<InputState>,
    baud: Entity<InputState>,
    program: Entity<InputState>,
    args: Entity<InputState>,
    size: (u16, u16),
    options: Entity<OptionsForm>,
    shells: Vec<LocalShellOption>,
    /// Serial 포트의 이름과 설명입니다.
    ports: Vec<(String, String)>,
    error: Option<String>,
    _subs: Vec<Subscription>,
}

pub fn open(id: Option<u64>, window: &mut Window, cx: &mut App) {
    let profile = id.and_then(|id| store(cx).profiles.get(id).cloned());
    show(profile, window, cx);
}

/// 주소로 연 세션을 저장할 때 씁니다.
pub fn save_as(target: Target, via: Via, window: &mut Window, cx: &mut App) {
    let options = store(cx).settings.clone();
    let name = target.address();
    let profile =
        Profile { id: 0, name, folder: String::new(), tags: vec![], favorite: false, last_used: None, target, via, options };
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
            via: Via::Direct,
            options: SettingsData::clone(&settings),
        });
        let protocol = p.target.protocol();
        let (mut host, mut port, mut size) = (String::new(), protocol.default_port().unwrap_or(22), (0, 0));
        let (mut device, mut baud, mut program, mut args) = (String::new(), 115_200, String::new(), String::new());
        let user = p.target.user().unwrap_or_default();
        let (domain, user) = if protocol == Protocol::Rdp { split_domain(user) } else { (None, user) };
        let (domain, user) = (domain.unwrap_or_default().to_owned(), user.to_owned());
        match &p.target {
            Target::Rdp { host: h, port: n, width, height, .. } => (host, port, size) = (h.clone(), *n, (*width, *height)),
            Target::Ssh { host: h, port: n, .. } | Target::Vnc { host: h, port: n } | Target::Telnet { host: h, port: n } => {
                (host, port) = (h.clone(), *n);
            }
            Target::Serial { port_name, baud: b } => (device, baud) = (port_name.clone(), *b),
            Target::Local { program: p, args: a } => (program, args) = (p.clone(), join_args(a)),
        }
        let (mut way, mut gateway, mut proxy) = (Way::Direct, 0, ProxyKind::Socks5);
        let (mut proxy_at, mut proxy_user) = ((String::new(), proxy_port(proxy)), String::new());
        match &p.via {
            Via::Direct => {}
            Via::Session { id } => (way, gateway) = (Way::Session, *id),
            Via::Proxy { proxy: kind, host, port, user } => {
                (way, proxy, proxy_at, proxy_user) = (Way::Proxy, *kind, (host.clone(), *port), user.clone());
            }
        }
        let rdgw = p.target.gateway().cloned();
        let (mut rdgw_login, mut rdgw_user) = (GateLogin::Same, String::new());
        match rdgw.as_ref().map(|g| &g.login) {
            Some(GatewayLogin::Web) => rdgw_login = GateLogin::Web,
            Some(GatewayLogin::Account { user }) => (rdgw_login, rdgw_user) = (GateLogin::Account, user.clone()),
            Some(GatewayLogin::Same) | None => {}
        }
        let rdgw_at = rdgw.as_ref().map_or((String::new(), Gateway::PORT), |g| (g.host.clone(), g.port));
        let gateways = ScrollHandle::new();
        if let Some(ix) = ssh_sessions(cx).iter().filter(|(id, ..)| *id != p.id).position(|(id, ..)| *id == gateway) {
            gateways.scroll_to_item(ix);
        }
        let mut input = |value: String, hint: &'static str| {
            cx.new(|cx| InputState::new(window, cx).default_value(value).placeholder(hint))
        };
        let mut this = Self {
            id: p.id,
            protocol,
            page: Page::Basic,
            way,
            gateway,
            gateways,
            proxy,
            proxy_host: input(proxy_at.0, "예: 192.168.0.1"),
            proxy_port: input(proxy_at.1.to_string(), ""),
            proxy_user: input(proxy_user, "비우면 로그인하지 않습니다"),
            rdgw: rdgw.is_some(),
            rdgw_login,
            rdgw_host: input(rdgw_at.0, "예: gateway.example.com"),
            rdgw_port: input(rdgw_at.1.to_string(), ""),
            rdgw_user: input(rdgw_user, "도메인이 있으면 도메인\\사용자"),
            favorite: p.favorite,
            last_used: p.last_used,
            name: input(p.name, "비우면 주소를 이름으로 씁니다"),
            folder: input(p.folder, "예: 운영/웹"),
            tags: input(p.tags.join(", "), "쉼표로 구분"),
            host: input(host, "예: 192.168.0.10"),
            port: input(port.to_string(), ""),
            user: input(user, "비우면 연결할 때 묻습니다"),
            domain: input(domain, "없으면 비워 두십시오"),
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
        let proxy = [&this.proxy_host, &this.proxy_port, &this.proxy_user];
        let rdgw = [&this.rdgw_host, &this.rdgw_port, &this.rdgw_user];
        let fields = [&this.name, &this.host, &this.port, &this.user, &this.domain, &this.device, &this.baud, &this.program];
        for field in fields.into_iter().chain(proxy).chain(rdgw) {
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
                let mut user = text(&self.user);
                let domain = text(&self.domain);
                if protocol == Protocol::Rdp && !domain.is_empty() {
                    if domain.contains(['\\', '@']) || user.contains(['\\', '@']) {
                        return Err("도메인은 도메인 칸에만 입력하십시오.".into());
                    }
                    user = format!("{domain}\\{user}");
                }
                Ok(match protocol {
                    Protocol::Ssh => Target::Ssh { host, port, user },
                    Protocol::Rdp => Target::Rdp { host, port, user, width: self.size.0, height: self.size.1, gateway: None },
                    Protocol::Vnc => Target::Vnc { host, port },
                    _ => Target::Telnet { host, port },
                })
            }
        }
    }

    fn via(&self, cx: &App) -> Result<Via, String> {
        let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_owned();
        let via = match self.way {
            _ if self.protocol.default_port().is_none() => Via::Direct,
            Way::Direct => Via::Direct,
            Way::Session if self.gateway == 0 => return Err("거칠 SSH 세션을 고르십시오.".into()),
            Way::Session => Via::Session { id: self.gateway },
            Way::Proxy => {
                let host = text(&self.proxy_host);
                if !valid_host(&host) {
                    return Err("프록시의 주소를 확인하십시오.".into());
                }
                let port = text(&self.proxy_port).parse().ok().filter(|p| *p != 0);
                let port = port.ok_or("프록시의 포트 번호를 확인하십시오.")?;
                Via::Proxy { proxy: self.proxy, host, port, user: text(&self.proxy_user) }
            }
        };
        let steps = store(cx).profiles.steps(&via)?;
        if self.id != 0 && steps.iter().any(|s| matches!(s, Step::Session(p) if p.id == self.id)) {
            return Err("고른 세션이 이 세션을 거칩니다. 다른 세션을 고르십시오.".into());
        }
        Ok(via)
    }

    /// 세션이 거칠 RD Gateway입니다.
    fn rdgw(&self, cx: &App) -> Result<Option<Gateway>, String> {
        let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_owned();
        if !self.rdgw {
            return Ok(None);
        }
        let host = text(&self.rdgw_host);
        if !valid_host(&host) {
            return Err("RD Gateway의 주소를 확인하십시오. https://와 포트는 빼고 입력합니다.".into());
        }
        let port = text(&self.rdgw_port).parse().ok().filter(|p| *p != 0);
        let port = port.ok_or("RD Gateway의 포트 번호를 확인하십시오.")?;
        let login = match self.rdgw_login {
            GateLogin::Same => GatewayLogin::Same,
            GateLogin::Web => GatewayLogin::Web,
            GateLogin::Account => {
                let user = text(&self.rdgw_user);
                if user.is_empty() {
                    return Err("RD Gateway의 사용자 이름을 입력하십시오.".into());
                }
                GatewayLogin::Account { user }
            }
        };
        Ok(Some(Gateway { host, port, login }))
    }

    fn save(&mut self, connect: bool, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        let mut target = match self.target(cx) {
            Ok(target) => target,
            Err(e) => {
                self.page = Page::Basic;
                return self.error = Some(e);
            }
        };
        let via = match self.via(cx) {
            Ok(via) => via,
            Err(e) => {
                self.page = Page::Route;
                return self.error = Some(e);
            }
        };
        if let Target::Rdp { gateway, .. } = &mut target {
            match self.rdgw(cx) {
                Ok(rdgw) => *gateway = rdgw,
                Err(e) => {
                    self.page = Page::Route;
                    return self.error = Some(e);
                }
            }
        }
        if let Some(label) = self.options.read(cx).invalid(self.protocol, cx) {
            self.page = Page::Advanced;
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
            via,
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
                    form.child(h_flex().flex_wrap().gap_1().children(self.ports.iter().enumerate().map(|(i, (name, about))| {
                        let label = if about.is_empty() { name.clone() } else { format!("{name} ({about})") };
                        let name = name.clone();
                        Button::new(("port", i)).small().label(label).on_click(cx.listener(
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
                .when(protocol == Protocol::Ssh, |form| form.child(line("사용자 이름", &self.user, cx)))
                .when(protocol == Protocol::Rdp, |form| {
                    form.child(
                        h_flex()
                            .gap_3()
                            .items_start()
                            .child(line("사용자 이름", &self.user, cx))
                            .child(line("도메인", &self.domain, cx)),
                    )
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

    fn route(&self, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let label = |text: &'static str| div().text_xs().text_color(muted).child(text);
        let field = |text, input: &Entity<InputState>| v_flex().flex_1().gap_1().child(label(text)).child(Input::new(input));
        let ways = [(Way::Direct, "바로 접속"), (Way::Session, "SSH 세션 경유"), (Way::Proxy, "프록시 경유")];
        let form = v_flex().gap_3().child(h_flex().gap_1().children(ways.map(|(way, text)| {
            Button::new(text).small().label(text).selected(self.way == way).on_click(cx.listener(move |this, _, _, cx| {
                this.way = way;
                this.error = None;
                cx.notify();
            }))
        })));
        let rdgw = self.rdgw && self.protocol == Protocol::Rdp;
        let form = match self.way {
            Way::Direct if rdgw => form.child(label("이 컴퓨터에서 RD Gateway에 바로 접속합니다.")),
            Way::Direct => form.child(label("이 컴퓨터에서 서버에 바로 접속합니다.")),
            Way::Session => {
                let sessions = ssh_sessions(cx).into_iter().filter(|(id, ..)| *id != self.id).collect();
                let this = cx.entity();
                form.child(label(if rdgw {
                    "고른 세션의 서버에 먼저 로그인한 뒤, 그 서버에서 RD Gateway로 접속합니다."
                } else {
                    "고른 세션의 서버에 먼저 로그인한 뒤, 그 서버에서 이 세션의 주소로 접속합니다. 주소는 그 서버에서 \
                     보이는 주소로 입력하십시오."
                }))
                .child(pick_session(sessions, self.gateway, &self.gateways, cx, move |id, cx| {
                    this.update(cx, |this, cx| {
                        this.gateway = id;
                        this.error = None;
                        cx.notify();
                    })
                }))
            }
            Way::Proxy => form
                .child(h_flex().gap_1().children(ProxyKind::ALL.map(|kind| {
                    Button::new(kind.label()).small().label(kind.label()).selected(self.proxy == kind).on_click(
                        cx.listener(move |this, _, window, cx| {
                            // 기본 포트를 그대로 두었을 때만 새 방식의 기본 포트로 바꿉니다.
                            if this.proxy_port.read(cx).value().as_ref() == proxy_port(this.proxy).to_string() {
                                let port = proxy_port(kind).to_string();
                                this.proxy_port.update(cx, |input, cx| input.set_value(port, window, cx));
                            }
                            this.proxy = kind;
                            cx.notify();
                        }),
                    )
                })))
                .child(
                    h_flex()
                        .gap_3()
                        .items_start()
                        .child(field("프록시 주소", &self.proxy_host))
                        .child(div().w_24().child(field("포트", &self.proxy_port))),
                )
                .child(field("프록시 사용자 이름", &self.proxy_user))
                .child(label("프록시의 비밀번호는 접속할 때 묻습니다. 암호화하지 않은 채로 프록시에 보냅니다.")),
        };
        form.when(self.protocol == Protocol::Rdp, |form| {
            form.child(div().h_px().my_1().bg(cx.theme().border)).child(self.gateway_fields(cx))
        })
    }

    fn gateway_fields(&self, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let label = |text: &'static str| div().text_xs().text_color(muted).child(text);
        let field = |text, input: &Entity<InputState>| v_flex().flex_1().gap_1().child(label(text)).child(Input::new(input));
        let use_it = Checkbox::new("rdgw").label("RD Gateway 사용").checked(self.rdgw).on_click(cx.listener(
            |this, on: &bool, _, cx| {
                this.rdgw = *on;
                this.error = None;
                cx.notify();
            },
        ));
        let form = v_flex().gap_3().child(use_it);
        if !self.rdgw {
            return form.child(label("회사의 원격 데스크톱 게이트웨이를 거쳐야 접속할 수 있는 서버에 씁니다."));
        }
        let logins = [
            (GateLogin::Same, "RDP 서버와 같은 계정"),
            (GateLogin::Account, "다른 계정"),
            (GateLogin::Web, "웹 브라우저에서 로그인"),
        ];
        let logins = logins.map(|(login, text)| {
            Button::new(text).small().label(text).selected(self.rdgw_login == login).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.rdgw_login = login;
                    this.error = None;
                    cx.notify();
                },
            ))
        });
        form.child(
            h_flex()
                .gap_3()
                .items_start()
                .child(field("RD Gateway 주소", &self.rdgw_host))
                .child(div().w_24().child(field("포트", &self.rdgw_port))),
        )
        .child(v_flex().gap_1().child(label("로그인")).child(h_flex().gap_1().children(logins)))
        .when(self.rdgw_login == GateLogin::Account, |form| {
            form.child(field("RD Gateway 사용자 이름", &self.rdgw_user))
        })
        .child(label(match self.rdgw_login {
            GateLogin::Same => "RDP 서버의 사용자 이름과 비밀번호로 게이트웨이에도 로그인합니다.",
            GateLogin::Account => "게이트웨이의 비밀번호는 접속할 때 따로 묻습니다.",
            GateLogin::Web => {
                "OIDC처럼 웹에서 로그인하는 게이트웨이(rdpgw)에 씁니다. 접속할 때 브라우저를 열며, 로그인하고 받은 연결 \
                 파일(.rdp)을 앱에 끌어다 놓으면 접속합니다."
            }
        }))
        .when(self.rdgw_login == GateLogin::Web && self.way != Way::Direct, |form| {
            form.child(label("로그인한 브라우저와 앱이 다른 IP 주소로 접속하면 게이트웨이가 거절할 수 있습니다."))
        })
        .child(label("서버의 주소는 게이트웨이가 찾습니다. 게이트웨이에서 쓰는 이름을 기본 설정에 입력하십시오."))
    }

    fn advanced(&self, cx: &mut Context<Self>) -> Div {
        let rows: Vec<_> = FIELDS
            .iter()
            .enumerate()
            .filter(|(i, f)| f.protocols.contains(&self.protocol) && !f.tuning && *i != KEY_FILE)
            .map(|(i, f)| {
                let control = self.options.update(cx, |form, cx| form.control(i, cx));
                setting_row(f.label, f.help, control, cx)
            })
            .collect();
        v_flex().children(rows)
    }

    fn has_advanced(&self) -> bool {
        FIELDS.iter().any(|f| f.protocols.contains(&self.protocol) && !f.tuning)
    }
}

impl Render for Editor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let network = self.protocol.default_port().is_some();
        let page = match self.page {
            Page::Advanced if !self.has_advanced() => Page::Basic,
            Page::Route if !network => Page::Basic,
            page => page,
        };
        let tab = |name: &'static str, label: &'static str, to: Page| {
            Button::new(name).small().ghost().selected(page == to).label(label).on_click(cx.listener(
                move |this: &mut Self, _, _, cx| {
                    this.page = to;
                    cx.notify();
                },
            ))
        };
        let pages = h_flex()
            .gap_1()
            .child(tab("basic", "기본 설정", Page::Basic))
            .when(network, |tabs| tabs.child(tab("route", "연결 경로", Page::Route)))
            .when(self.has_advanced(), |tabs| tabs.child(tab("advanced", "고급 설정", Page::Advanced)));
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
                    .child(match page {
                        Page::Basic => self.basic(cx),
                        Page::Route => self.route(cx),
                        Page::Advanced => self.advanced(cx),
                    }),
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
