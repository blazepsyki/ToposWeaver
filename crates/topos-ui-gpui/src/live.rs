// SPDX-License-Identifier: MIT OR Apache-2.0

//! 열린 세션 하나입니다. 연결을 소유하므로 탭을 옮기거나 창을 나눠도 연결이 유지됩니다.

use std::time::{Duration, Instant};

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use futures::{FutureExt as _, StreamExt as _};
use gpui::{
    AnyWindowHandle, App, AppContext as _, BorrowAppContext as _, Bounds, ClipboardItem, Context, Entity, Pixels, Task, Window,
};
use gpui_component::WindowExt as _;
use gpui_component::notification::Notification;
use tokio::runtime::Handle;
use tokio::sync::mpsc;
use tokio::task::AbortHandle;
use topos_core::connection::{
    ConnectionEvent, Known, RemoteInput, RemoteMouseButton, Secrets, SerialSignals, Turn,
};
use topos_core::profile::{Profile, Protocol, Step, Target, Via};
use topos_core::session::{Screen, Session};
use topos_core::record;
use topos_core::settings::SettingsData;
use topos_core::vault::Entry;
use topos_protocols::route::{Account, Hop, Proxy, Route};
use topos_protocols::ssh::{Client, Login};
use topos_protocols::{Hooks, clipboard};
use topos_terminal::Notice;

use crate::keyhook::HookKey;
use crate::remote::{Fit, Tiles};
use crate::store::{Store, store};
use crate::{dialogs, theme, web_login, workspace};

/// 한 번에 이 시간까지만 받은 데이터를 처리하고 화면과 입력에 차례를 넘깁니다.
const BATCH: Duration = Duration::from_millis(6);
/// 원격 화면이 보이지 않는 동안의 갱신 간격입니다. 다시 보이면 바로 최신 화면을 받습니다.
const HIDDEN: Duration = Duration::from_secs(1);
/// 연결을 정상 종료할 시간입니다. 지나면 작업을 중단합니다.
const SHUTDOWN: Duration = Duration::from_secs(2);

#[derive(Clone, PartialEq)]
pub enum Link {
    Connecting,
    /// 끊긴 뒤 스스로 다시 연결하는 중이며 안내할 글이 있습니다.
    Reconnecting(String),
    Connected,
    /// 오류로 끝났으면 이유가 있습니다.
    Ended(Option<String>),
}

pub struct Live {
    pub id: u64,
    pub name: String,
    pub target: Target,
    pub profile: Option<u64>,
    pub session: Session,
    pub link: Link,
    /// 연결을 시작했거나 연결에 성공한 시각입니다.
    pub since: Instant,
    tiles: Tiles,
    /// 받았지만 아직 그리지 않은 갱신의 자리와, 그리지 않아도 자리를 돌려줄 작업입니다.
    turns: Vec<Turn>,
    _hidden: Task<()>,
    pub keys: UnboundedSender<HookKey>,
    /// SSH에 연결돼 있으면 파일 패널과 상태 패널이 함께 쓰는 연결입니다.
    pub ssh: Option<Client>,
    shared: Option<mpsc::UnboundedReceiver<Client>>,
    /// Serial에 연결돼 있으면 신호의 상태입니다.
    pub signals: Option<SerialSignals>,
    options: SettingsData,
    /// 저장한 경로와, 그것을 푼 값입니다.
    pub via: Via,
    pub route: Route,
    /// 다시 연결하거나 같은 서버에 또 연결할 때 씁니다.
    secrets: Known,
    /// RD Gateway에 로그인할 비밀번호나, 웹 로그인으로 받은 토큰입니다.
    gate: Known,
    /// 연결에 성공하면 비밀번호를 보관하거나(참) 지웁니다(거짓).
    keep: Option<bool>,
    /// 로그인 정보가 없어 아직 연결하지 않았습니다.
    pub needs_login: bool,
    /// 연결할 때마다 출력을 기록할지입니다.
    recording: bool,
    /// 사용자가 이 세션을 보고 있는지와, 보지 않는 동안 벨이 울렸는지입니다.
    watched: bool,
    pub bell: bool,
    /// 클립보드에 넣으려는 것을 막았다고 이미 알렸는지입니다.
    copy_refused: bool,
    /// 서버와 마지막으로 맞춘 이 PC 클립보드의 번호입니다. VNC에서만 씁니다.
    clipboard: u32,
    viewport: (u16, u16),
    pressed: Vec<(u8, bool)>,
    rt: Handle,
    worker: Option<AbortHandle>,
    _events: Task<()>,
    _keys: Task<()>,
}

pub struct Open {
    pub name: String,
    pub target: Target,
    pub profile: Option<u64>,
    pub options: SettingsData,
    pub via: Via,
    pub route: Route,
    pub secrets: Secrets,
    /// RD Gateway의 웹 로그인으로 받은 토큰입니다. 없으면 비어 있습니다.
    pub gate: String,
    pub keep: Option<bool>,
    /// 사용자에게 묻지 않습니다. 물어야 하면 연결하지 않고 탭에 이유를 보여 줍니다.
    pub quiet: bool,
}

/// 이 PC의 클립보드가 바뀔 때마다 달라지는 번호입니다.
fn clipboard_number() -> u32 {
    unsafe { windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber() }
}

/// 연결을 시작하고 열린 세션 목록에 넣습니다. RDP 클립보드 때문에 화면 스레드에서 불러야 합니다.
pub fn open(mut open: Open, viewport: (u16, u16), cx: &mut App) -> Entity<Live> {
    if open.target.protocol() == Protocol::Ssh {
        open.secrets = remembered(entry(&open.target, &open.route).as_ref(), &open.options.ssh_key_file, cx);
    }
    let gate = match gateway_entry(&open.target, &open.route) {
        Some(entry) => remembered(Some(&entry), "", cx),
        None => Secrets::password(open.gate),
    };
    let rt = store(cx).rt.handle().clone();
    let id = cx.update_global::<Store, _>(|store, _| {
        store.next_id += 1;
        store.next_id - 1
    });
    let live = cx.new(|cx: &mut Context<Live>| {
        let (keys, received) = unbounded();
        let request = open.target.request(Known::default(), Known::default(), viewport);
        // 비밀번호 없이 RDP 로그인을 시도하면 서버에 실패로 남습니다. VNC는 비밀번호가 없는 서버가 있습니다.
        let unknown = match &open.target {
            Target::Rdp { .. } => {
                let web = open.target.needs_web_login() && !web_login::usable(&gate.password);
                open.secrets.password.is_empty() || web
            }
            target => target.protocol() != Protocol::Vnc && target.needs_login(),
        };
        let needs_login = open.quiet && unknown;
        let mut live = Live {
            id,
            name: open.name,
            target: open.target,
            profile: open.profile,
            session: Session::new(id, &request),
            link: Link::Connecting,
            since: Instant::now(),
            tiles: Tiles::default(),
            turns: Vec::new(),
            _hidden: Task::ready(()),
            keys,
            ssh: None,
            shared: None,
            signals: None,
            needs_login,
            recording: open.options.terminal_record,
            watched: false,
            bell: false,
            copy_refused: false,
            clipboard: 0,
            options: open.options,
            via: open.via,
            route: open.route,
            secrets: open.secrets.into(),
            gate: gate.into(),
            keep: open.keep,
            viewport,
            pressed: Vec::new(),
            rt,
            worker: None,
            _events: Task::ready(()),
            _keys: Live::forward_keys(received, cx),
        };
        if live.needs_login {
            live.set_palette(cx);
            live.link = Link::Ended(Some("저장한 로그인 정보가 없습니다.".into()));
        } else {
            live.start(open.quiet, cx);
        }
        live
    });
    cx.update_global::<Store, _>(|store, _| {
        store.lives.push((id, live.clone()));
        store.active = Some(id);
    });
    live
}

/// 연결을 끝내고 목록에서 뺍니다. 탭은 호출한 쪽에서 먼저 없앱니다.
pub fn close(id: u64, cx: &mut App) {
    let Some(live) = store(cx).live(id).cloned() else { return };
    live.update(cx, |live, cx| {
        live.stop();
        live.tiles.clear(cx);
    });
    cx.update_global::<Store, _>(|store, _| {
        store.lives.retain(|(live, _)| *live != id);
        if store.active == Some(id) {
            store.active = store.lives.last().map(|(id, _)| *id);
        }
        if let Some(excluded) = &mut store.broadcast {
            excluded.remove(&id);
        }
    });
}

/// 비밀번호를 보관하는 이름입니다. 다른 서버를 거치면 주소가 같아도 다른 이름을 씁니다.
pub fn entry(target: &Target, route: &Route) -> Option<Entry> {
    target.password_entry().map(|entry| entry.via(&target.path(&route.label())))
}

/// RD Gateway에만 쓰는 비밀번호를 보관하는 이름입니다.
fn gateway_entry(target: &Target, route: &Route) -> Option<Entry> {
    target.gateway()?.entry(&route.label())
}

/// 저장한 세션의 비밀번호들을 보관하는 이름입니다.
pub fn profile_entries(profile: &Profile, cx: &App) -> Vec<Entry> {
    let Ok(route) = route(&profile.via, cx) else { return Vec::new() };
    entry(&profile.target, &route).into_iter().chain(gateway_entry(&profile.target, &route)).collect()
}

/// 저장한 경로를 연결할 때 쓸 값으로 바꿉니다. 거치는 세션이 없거나 잘못됐으면 이유를 반환합니다.
pub fn route(via: &Via, cx: &App) -> Result<Route, String> {
    let steps = store(cx).profiles.steps(via)?.into_iter();
    let hops = steps.filter_map(|step| match step {
        Step::Session(profile) => {
            let Target::Ssh { host, port, user } = profile.target else { return None };
            let mut login = Login::new(host, port, user, Known::default(), &profile.options);
            login.forward_agent = false;
            Some(Hop::Ssh(Box::new(login)))
        }
        Step::Proxy { proxy, host, port, user } => {
            Some(Hop::Proxy(Proxy { kind: proxy, host, port, user, secrets: Known::default() }))
        }
    });
    let route = Route(hops.collect());
    for account in route.accounts() {
        account.secrets.set(remembered(Some(&account.entry), &account.key_file, cx));
    }
    Ok(route)
}

/// 열린 세션과 터널이 로그인에 쓴 값입니다. 비밀번호는 계정이 같을 때, 개인키 암호는 키 파일이 같을 때 다시
/// 씁니다. 메모리에만 있으며 세션을 닫으면 사라집니다. 보관한 값은 로그인할 때 따로 찾습니다.
fn remembered(entry: Option<&Entry>, key_file: &str, cx: &App) -> Secrets {
    let store = store(cx);
    let mut used: Vec<_> = store.lives.iter().flat_map(|(_, live)| live.read(cx).accounts()).collect();
    used.extend(store.tunnels.read(cx).accounts());
    let used: Vec<_> = used.into_iter().map(|a| (a.entry, a.key_file, a.secrets.get())).collect();
    let password = used.iter().find(|(e, _, s)| Some(e) == entry && !s.password.is_empty());
    let passphrase = used.iter().find(|(_, k, s)| !key_file.is_empty() && k == key_file && !s.passphrase.is_empty());
    Secrets {
        password: password.map(|(_, _, s)| s.password.clone()).unwrap_or_default(),
        passphrase: passphrase.map(|(_, _, s)| s.passphrase.clone()).unwrap_or_default(),
    }
}

/// 터미널 없이 접속할 SSH 서버를 고르는 방법입니다.
pub enum Place {
    /// 열린 세션과 같은 서버입니다.
    Live(u64),
    /// 저장한 세션입니다.
    Profile(u64),
    New(Target, Route),
}

/// 터미널 없이 SSH에 접속할 때 쓰는 값입니다.
#[derive(Clone)]
pub struct Server {
    pub name: String,
    pub login: Login,
    pub route: Route,
}

/// 접속할 서버의 이름, 주소, 설정, 경로입니다.
type Found = (String, Target, SettingsData, Route);

fn find(place: Place, cx: &App) -> Result<Found, String> {
    let lives = || store(cx).lives.iter().map(|(_, live)| live.read(cx));
    // 저장한 세션에는 사용자 이름이 비어 있을 수 있으므로 열린 세션의 값을 먼저 씁니다.
    let live = match place {
        Place::Live(id) => lives().find(|l| l.id == id),
        Place::Profile(id) => lives().find(|l| l.profile == Some(id) && l.is_connected()),
        Place::New(..) => None,
    };
    match (live, place) {
        (Some(l), _) => Ok((l.name.clone(), l.target.clone(), l.options.clone(), l.route.clone())),
        (None, Place::Profile(id)) => {
            let p = store(cx).profiles.get(id).ok_or("저장한 세션이 없습니다.")?;
            Ok((p.name.clone(), p.target.clone(), p.options.clone(), route(&p.via, cx)?))
        }
        (None, Place::New(target, route)) => Ok((target.address(), target, store(cx).settings.clone(), route)),
        (None, Place::Live(_)) => Err("열린 세션이 없습니다.".into()),
    }
}

fn server((name, target, options, route): Found, cx: &App) -> Option<Server> {
    let secrets = remembered(entry(&target, &route).as_ref(), &options.ssh_key_file, cx);
    let Target::Ssh { host, port, user } = target else { return None };
    Some(Server { name, login: Login::new(host, port, user, secrets.into(), &options), route })
}

/// 터미널 없이 SSH에 로그인할 정보를 준비합니다. 사용자 이름이 없으면 먼저 묻고, 다른 값은 연결하면서 필요할 때
/// 묻습니다.
pub fn with_ssh_login(place: Place, window: &mut Window, cx: &mut App, then: impl FnOnce(Server, &mut App) + 'static) {
    let (name, target, options, route) = match find(place, cx) {
        Ok(found) => found,
        Err(e) => return no_route(e, window, cx),
    };
    let label = route.label();
    let finish = move |target: Target, cx: &mut App| {
        if let Some(server) = server((name, target, options, route), cx) {
            then(server, cx);
        }
    };
    if target.needs_login() {
        dialogs::login(target, &label, window, cx, move |entered, cx| finish(entered.target, cx));
    } else {
        cx.defer(move |cx| finish(target, cx));
    }
}

/// 열린 세션과 같은 서버에 따로 접속할 정보입니다.
pub fn live_server(id: u64, cx: &App) -> Option<Server> {
    server(find(Place::Live(id), cx).ok()?, cx)
}

/// 묻지 않고 저장한 세션의 로그인 정보를 준비합니다.
pub fn known_ssh_login(profile: u64, cx: &App) -> Result<Server, String> {
    let found = find(Place::Profile(profile), cx)?;
    if found.1.needs_login() {
        return Err(format!("세션 '{}'에 사용자 이름이 없습니다.", found.0));
    }
    server(found, cx).ok_or_else(|| "SSH 세션이 아닙니다.".into())
}

/// 거칠 곳을 정하지 못해 접속하지 않은 이유를 알립니다.
pub fn no_route(reason: String, window: &mut Window, cx: &mut App) {
    window.push_notification(Notification::error(reason).title("접속하지 않았습니다"), cx);
}

/// 로그인 정보를 새로 받아 연결합니다.
pub fn ask_login(live: &Entity<Live>, window: &mut Window, cx: &mut App) {
    let (target, via) = (live.read(cx).target.clone(), live.read(cx).route.label());
    let (live, handle) = (live.clone(), window.window_handle());
    dialogs::login(target, &via, window, cx, move |entered, cx| {
        live.update(cx, |live, _| {
            live.target = entered.target;
            live.secrets = Secrets::password(entered.password).into();
            live.keep = entered.keep;
        });
        connect(live, handle, cx);
    });
}

/// 끊긴 세션을 다시 연결합니다. 로그인 정보가 없으면 먼저 받습니다.
pub fn reconnect(live: &Entity<Live>, window: &mut Window, cx: &mut App) {
    let one = live.read(cx);
    if one.needs_login && one.secrets.get().password.is_empty() {
        ask_login(live, window, cx);
    } else {
        connect(live.clone(), window.window_handle(), cx);
    }
}

/// 게이트웨이에 웹 로그인이 필요하면 `window`에서 먼저 받고 연결합니다.
fn connect(live: Entity<Live>, window: AnyWindowHandle, cx: &mut App) {
    let (target, token) = (live.read(cx).target.clone(), live.read(cx).gate.get().password);
    web_login::ensure(&target, token, window, cx, move |token, cx| {
        live.update(cx, |live, cx| {
            if live.target.needs_web_login() {
                live.gate = Secrets::password(token).into();
            }
            live.start(false, cx);
        });
    });
}

impl Live {
    /// 같은 곳에 하나 더 연결할 값입니다.
    pub fn again(&self) -> Open {
        Open {
            name: self.name.clone(),
            target: self.target.clone(),
            profile: self.profile,
            options: self.options.clone(),
            via: self.via.clone(),
            route: self.route.clone(),
            secrets: self.secrets.get(),
            gate: if self.target.needs_web_login() { self.gate.get().password } else { String::new() },
            keep: None,
            quiet: false,
        }
    }

    pub fn protocol(&self) -> Protocol {
        self.target.protocol()
    }

    /// 이 연결이 SSH, 프록시, RD Gateway에 로그인할 때 쓰는 계정입니다.
    fn accounts(&self) -> Vec<Account> {
        let mut accounts = self.route.accounts();
        if let Some(entry) = entry(&self.target, &self.route).filter(|_| self.protocol() == Protocol::Ssh) {
            let key_file = self.options.ssh_key_file.clone();
            accounts.push(Account { entry, key_file, secrets: self.secrets.clone() });
        }
        if let Some(entry) = gateway_entry(&self.target, &self.route) {
            accounts.push(Account { entry, key_file: String::new(), secrets: self.gate.clone() });
        }
        accounts
    }

    pub fn is_terminal(&self) -> bool {
        self.session.terminal().is_some()
    }

    pub fn is_connected(&self) -> bool {
        self.link == Link::Connected
    }

    /// 닫을 때 확인이 필요한지입니다.
    pub fn is_open(&self) -> bool {
        !matches!(self.link, Link::Ended(_))
    }

    /// 새로 연결합니다. 이전 연결이 남아 있으면 먼저 끝냅니다.
    fn start(&mut self, quiet: bool, cx: &mut Context<Self>) {
        self.stop();
        self.needs_login = false;
        let request = self.target.request(self.secrets.clone(), self.gate.clone(), self.viewport);
        self.session = Session::new(self.id, &request);
        self.set_palette(cx);
        if matches!(self.protocol(), Protocol::Ssh | Protocol::Telnet | Protocol::Serial) {
            self.session.set_encoding(&self.options.terminal_encoding);
        }
        if self.recording {
            self.record(cx);
        }
        self.link = Link::Connecting;
        self.since = Instant::now();

        let (tx, mut rx) = tokio::sync::mpsc::channel(64);
        let (share, shared) = mpsc::unbounded_channel();
        self.shared = Some(shared);
        let (trust, prompts) = (&store(cx).trust, &store(cx).prompts);
        let hooks = Hooks {
            route: self.route.clone(),
            trust: if quiet { trust.quiet() } else { trust.clone() },
            prompts: if quiet { prompts.quiet() } else { prompts.clone() },
            ssh: Some(share),
        };
        let mut stream = {
            let _runtime = self.rt.enter();
            topos_protocols::connect(self.id, request, &self.options, hooks)
        };
        let worker = self.rt.spawn(async move {
            while let Some(event) = stream.next().await {
                if tx.send(event).await.is_err() {
                    break;
                }
            }
        });
        self.worker = Some(worker.abort_handle());
        self._events = cx.spawn(async move |this, cx| {
            loop {
                let Ok(deadline) = this.read_with(cx, |live, _| live.session.sync_deadline()) else { return };
                let event = match deadline {
                    None => rx.recv().await,
                    Some(at) => {
                        let timer = cx.background_executor().timer(at.saturating_duration_since(Instant::now()));
                        futures::select_biased! {
                            event = rx.recv().fuse() => event,
                            _ = timer.fuse() => {
                                let flush = |live: &mut Live, cx: &mut Context<Live>| {
                                    live.session.flush_expired_sync();
                                    cx.notify();
                                };
                                if this.update(cx, flush).is_err() {
                                    return;
                                }
                                continue;
                            }
                        }
                    }
                };
                let ended = event.is_none();
                let batch = this.update(cx, |live, cx| {
                    let start = Instant::now();
                    match event {
                        Some(event) => live.receive(event, cx),
                        None if live.is_open() => live.receive(ConnectionEvent::Disconnected, cx),
                        None => {}
                    }
                    let mut more = true;
                    while more && start.elapsed() < BATCH {
                        match rx.try_recv() {
                            Ok(event) => live.receive(event, cx),
                            Err(_) => more = false,
                        }
                    }
                    cx.notify();
                    more
                });
                match batch {
                    Ok(_) if ended => return,
                    Ok(true) => cx.background_executor().timer(Duration::from_millis(1)).await,
                    Ok(false) => {}
                    Err(_) => return,
                }
            }
        });
        cx.notify();
    }

    /// 비밀번호를 연결 전에 받는 세션이 연결하지 못했으면 로그인 정보를 다시 받을 수 있습니다.
    pub fn can_log_in_again(&self) -> bool {
        matches!(self.link, Link::Ended(Some(_)))
            && (self.needs_login || matches!(self.target, Target::Rdp { .. } | Target::Vnc { .. }))
    }

    // ── 터미널 ──────────────────────────────────────────────────────────

    /// 출력 기록을 시작하거나 끝냅니다. 다시 연결해도 유지합니다.
    pub fn toggle_recording(&mut self, cx: &mut Context<Self>) {
        self.recording = self.session.recorder().is_none();
        if self.recording {
            self.record(cx);
        } else {
            self.session.stop_recording();
        }
        cx.notify();
    }

    fn record(&mut self, cx: &mut Context<Self>) {
        if self.is_terminal() && let Err(e) = self.session.record(&record::folder(), &self.name) {
            self.recording = false;
            workspace::tell(Notification::error(e).title("출력을 기록하지 못합니다"), cx);
        }
    }

    /// 지금 Break를 보낼 수 있는지입니다.
    pub fn can_break(&self) -> bool {
        self.is_connected() && matches!(self.protocol(), Protocol::Telnet | Protocol::Serial)
    }

    /// 사용자가 이 세션을 보기 시작하거나 그만 봅니다.
    pub fn watch(&mut self, watched: bool, cx: &mut Context<Self>) {
        self.watched = watched;
        if watched && std::mem::take(&mut self.bell) {
            cx.notify();
        }
    }

    fn after_output(&mut self, cx: &mut Context<Self>) {
        let failure = self.session.recorder().and_then(|r| Some((r.path().display().to_string(), r.failure()?)));
        if let Some((path, reason)) = failure {
            self.recording = false;
            self.session.stop_recording();
            workspace::tell(Notification::error(format!("{reason}\n{path}")).title("출력 기록을 멈췄습니다"), cx);
        }
        for notice in self.session.terminal_mut().map(|t| t.take_notices()).unwrap_or_default() {
            match notice {
                Notice::Bell => self.bell |= !self.watched,
                Notice::Copy(text) if self.options.terminal_copy => {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
                Notice::Copy(_) if self.copy_refused => {}
                Notice::Copy(_) => {
                    self.copy_refused = true;
                    let text = "서버의 프로그램이 이 PC의 클립보드에 글을 넣으려 했습니다. 필요하면 세션 편집의 고급 설정에서 허용하십시오.";
                    workspace::tell(Notification::warning(text).title(format!("{}: 클립보드 복사를 막았습니다", self.name)), cx);
                }
            }
        }
    }

    fn receive(&mut self, event: ConnectionEvent, cx: &mut Context<Self>) {
        match &event {
            ConnectionEvent::Connected(_) => {
                self.link = Link::Connected;
                self.clipboard = 0;
                self.since = Instant::now();
                self.ssh = self.shared.as_mut().and_then(|s| s.try_recv().ok());
                if let (Some(keep), Some(entry)) = (self.keep.take(), entry(&self.target, &self.route)) {
                    store(cx).vault.keep(&entry, &self.secrets.get().password, keep);
                }
            }
            // 쓰지 않는 세션의 서버가 이 PC의 클립보드를 바꾸지 못하게 합니다.
            ConnectionEvent::Clipboard(text) if self.watched => {
                let text = text.replace("\r\n", "\n").replace('\n', "\r\n");
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                self.clipboard = clipboard_number();
            }
            ConnectionEvent::Signals(signals) => self.signals = Some(*signals),
            ConnectionEvent::Reconnecting(text) => {
                self.link = Link::Reconnecting(text.clone());
                self.pressed.clear();
            }
            ConnectionEvent::Disconnected if self.is_open() => self.link = Link::Ended(None),
            ConnectionEvent::Error(e) => self.link = Link::Ended(Some(e.clone())),
            _ => {}
        }
        if !self.is_open() {
            self.ssh = None;
        }
        if !self.is_connected() {
            self.signals = None;
        }
        let turn = if let ConnectionEvent::Frames(_, turn) = &event { Some(turn.clone()) } else { None };
        self.session.handle_event(event);
        self.after_output(cx);
        if let Some(turn) = turn && let Screen::Remote { display, .. } = self.session.screen() {
            self.tiles.mark(display);
            if self.turns.is_empty() {
                self._hidden = cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(HIDDEN).await;
                    let _ = this.update(cx, |live, _| live.turns.clear());
                });
            }
            self.turns.push(turn);
        }
    }

    /// 원격 화면을 그리고 다음 갱신을 받습니다.
    pub fn paint_remote(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let Screen::Remote { display, .. } = self.session.screen() else { return };
        let fit = Fit::new(bounds, display.width as usize, display.height as usize);
        self.tiles.paint(display, fit, window, cx);
        self.turns.clear();
    }

    /// 연결만 끊고 마지막 화면은 남깁니다.
    pub fn disconnect(&mut self, cx: &mut Context<Self>) {
        self.stop();
        self.session.handle_event(ConnectionEvent::Disconnected);
        cx.notify();
    }

    fn stop(&mut self) {
        let connected = self.is_connected();
        self.link = Link::Ended(None);
        self.ssh = None;
        self.signals = None;
        self.pressed.clear();
        self.turns.clear();
        self._events = Task::ready(());
        self.session.shutdown();
        if self.protocol() == Protocol::Rdp {
            clipboard::remove_clipboard_for_session(self.id);
        }
        if let Some(worker) = self.worker.take() {
            if connected {
                self.rt.spawn(async move {
                    tokio::time::sleep(SHUTDOWN).await;
                    worker.abort();
                });
            } else {
                worker.abort();
            }
        }
    }

    pub fn set_palette(&mut self, cx: &App) {
        if let Some(terminal) = self.session.terminal_mut() {
            terminal.set_palette(theme::terminal_palette(cx));
        }
    }

    /// 원격 화면을 보여 줄 자리의 픽셀 크기입니다. 탭 크기에 맞추는 세션이면 서버에 알립니다.
    pub fn fit(&mut self, width: u16, height: u16) {
        self.viewport = (width, height);
        if self.is_connected() && self.target.follows_size(&self.options) {
            self.session.resize_viewport(width, height);
        }
    }

    // ── 원격 화면 입력 ──────────────────────────────────────────────────

    fn forward_keys(mut keys: UnboundedReceiver<HookKey>, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            while let Some(key) = keys.next().await {
                if this.update(cx, |live, cx| live.hook_key(key, cx)).is_err() {
                    break;
                }
            }
        })
    }

    /// 이 PC에서 새로 복사한 글이 있으면 서버에 알립니다. 서버에서 붙여넣기 전에 부릅니다.
    fn share_clipboard(&mut self, cx: &mut Context<Self>) {
        let vnc = self.protocol() == Protocol::Vnc && self.is_connected();
        if !vnc || !self.options.vnc_clipboard || self.options.vnc_view_only {
            return;
        }
        let number = clipboard_number();
        if std::mem::replace(&mut self.clipboard, number) != number
            && let Some(text) = cx.read_from_clipboard().and_then(|item| item.text())
        {
            self.session.send_clipboard(text);
        }
    }

    /// Windows가 먼저 가져가는 키 조합도 원격에 보낼지입니다. 전체 화면에서는 설정과 관계없이 보냅니다.
    pub fn wants_system_keys(&self, full_screen: bool) -> bool {
        let sends = self.protocol() == Protocol::Rdp || !self.options.vnc_view_only;
        (full_screen || self.options.remote_system_keys) && sends && self.is_connected()
    }

    fn hook_key(&mut self, key: HookKey, cx: &mut Context<Self>) {
        const VK_CAPITAL: u16 = 0x14;
        const VK_HANGUL: u16 = 0x15;
        const VK_HANJA: u16 = 0x19;
        const VK_END: u16 = 0x23;
        const VK_NUMLOCK: u16 = 0x90;
        const VK_SCROLL: u16 = 0x91;
        let HookKey::Key { code, extended, vk, down } = key else {
            return self.release_keys();
        };
        if down {
            self.share_clipboard(cx);
        }
        match vk {
            // 잠금 키는 누른 사실이 아니라 바뀐 상태를 서버에 맞춥니다.
            VK_CAPITAL | VK_NUMLOCK | VK_SCROLL => {
                if !down {
                    self.session.sync_keyboard_indicators();
                }
            }
            // VNC에는 scancode가 없으므로 한/영과 한자의 X11 keysym을 보냅니다.
            VK_HANGUL | VK_HANJA if self.protocol() == Protocol::Vnc => {
                let codepoint = if vk == VK_HANGUL { 0xff31 } else { 0xff34 };
                self.session.remote_input(RemoteInput::KeyboardUnicode { codepoint, down });
            }
            // Ctrl+Alt+Del은 Windows가 가져가므로 Ctrl+Alt+End를 대신 씁니다.
            VK_END if self.holds_ctrl_alt() => self.key(0x53, true, down),
            _ => self.key(code, extended, down),
        }
    }

    fn holds_ctrl_alt(&self) -> bool {
        let held = |code| self.pressed.iter().any(|(c, _)| *c == code);
        held(0x1d) && held(0x38)
    }

    fn key(&mut self, code: u8, extended: bool, down: bool) {
        self.pressed.retain(|key| *key != (code, extended));
        if down {
            self.pressed.push((code, extended));
        }
        self.session.remote_input(RemoteInput::KeyboardScancode { code, extended, down });
    }

    pub fn release_keys(&mut self) {
        for (code, extended) in std::mem::take(&mut self.pressed) {
            self.session.remote_input(RemoteInput::KeyboardScancode { code, extended, down: false });
        }
    }

    pub fn ctrl_alt_del(&mut self) {
        const KEYS: [(u8, bool); 3] = [(0x1d, false), (0x38, false), (0x53, true)];
        for (code, extended) in KEYS {
            self.key(code, extended, true);
        }
        for (code, extended) in KEYS.into_iter().rev() {
            self.key(code, extended, false);
        }
    }

    pub fn pointer(&mut self, x: u16, y: u16, button: Option<(RemoteMouseButton, bool)>, cx: &mut Context<Self>) {
        if matches!(button, Some((_, true))) {
            self.share_clipboard(cx);
        }
        self.session.remote_input(RemoteInput::MouseMove { x, y });
        if let Some((button, down)) = button {
            self.session.remote_input(RemoteInput::MouseButton { button, down });
        }
    }
}
