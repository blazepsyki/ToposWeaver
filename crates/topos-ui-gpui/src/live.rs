// SPDX-License-Identifier: MIT OR Apache-2.0

//! 열린 세션 하나입니다. 연결을 소유하므로 탭을 옮기거나 창을 나눠도 연결이 유지됩니다.

use std::time::{Duration, Instant};

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use futures::{FutureExt as _, StreamExt as _};
use gpui::{App, AppContext as _, BorrowAppContext as _, Context, Entity, Task, Window};
use tokio::runtime::Handle;
use tokio::sync::mpsc;
use tokio::task::AbortHandle;
use topos_core::connection::{ConnectionEvent, RemoteInput, RemoteMouseButton, Secrets};
use topos_core::profile::{Protocol, Target};
use topos_core::session::{Screen, Session};
use topos_core::settings::SettingsData;
use topos_protocols::ssh::{Client, Login};
use topos_protocols::{Hooks, clipboard};

use crate::keyhook::HookKey;
use crate::remote::Tiles;
use crate::store::{Store, store};
use crate::{dialogs, theme};

/// 한 번에 이 시간까지만 받은 데이터를 처리하고 화면과 입력에 차례를 넘깁니다.
const BATCH: Duration = Duration::from_millis(6);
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
    pub tiles: Tiles,
    pub keys: UnboundedSender<HookKey>,
    /// SSH에 연결돼 있으면 파일 패널과 상태 패널이 함께 쓰는 연결입니다.
    pub ssh: Option<Client>,
    shared: Option<mpsc::UnboundedReceiver<Client>>,
    options: SettingsData,
    /// 다시 연결하거나 같은 서버에 또 연결할 때 씁니다.
    secrets: Secrets,
    /// 연결에 성공하면 비밀번호를 보관하거나(참) 지웁니다(거짓).
    keep: Option<bool>,
    /// 이 값으로 연결된 적이 있습니다.
    verified: bool,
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
    pub secrets: Secrets,
    pub keep: Option<bool>,
}

/// 연결을 시작하고 열린 세션 목록에 넣습니다. RDP 클립보드 때문에 화면 스레드에서 불러야 합니다.
pub fn open(mut open: Open, viewport: (u16, u16), cx: &mut App) -> Entity<Live> {
    if open.target.protocol() == Protocol::Ssh {
        open.secrets = known_secrets(&open.target, &open.options.ssh_key_file, cx);
    }
    let rt = store(cx).rt.handle().clone();
    let id = cx.update_global::<Store, _>(|store, _| {
        store.next_id += 1;
        store.next_id - 1
    });
    let live = cx.new(|cx: &mut Context<Live>| {
        let (keys, received) = unbounded();
        let request = open.target.request(Secrets::default(), viewport);
        let mut live = Live {
            id,
            name: open.name,
            target: open.target,
            profile: open.profile,
            session: Session::new(id, &request, viewport),
            link: Link::Connecting,
            since: Instant::now(),
            tiles: Tiles::default(),
            keys,
            ssh: None,
            shared: None,
            options: open.options,
            secrets: open.secrets,
            keep: open.keep,
            verified: false,
            viewport,
            pressed: Vec::new(),
            rt,
            worker: None,
            _events: Task::ready(()),
            _keys: Live::forward_keys(received, cx),
        };
        live.connect(cx);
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

/// 이미 연결한 세션과 터널이 쓴 로그인 값입니다. 비밀번호는 주소와 사용자가 같을 때, 개인키 암호는 키 파일이 같을
/// 때 다시 씁니다. 메모리에만 있으며 세션을 닫으면 사라집니다. 보관한 값은 로그인할 때 따로 찾습니다.
fn known_secrets(target: &Target, key_file: &str, cx: &App) -> Secrets {
    let store = store(cx);
    let lives = store.lives.iter().map(|(_, live)| live.read(cx)).filter(|l| l.verified && l.protocol() == Protocol::Ssh);
    let lives = lives.map(|l| (&l.target, l.options.ssh_key_file.as_str(), &l.secrets));
    let used: Vec<_> = lives.chain(store.tunnels.read(cx).logins()).collect();
    let password = used.iter().find(|(t, _, s)| *t == target && !s.password.is_empty());
    let passphrase = used.iter().find(|(_, k, s)| !key_file.is_empty() && *k == key_file && !s.passphrase.is_empty());
    Secrets {
        password: password.map(|(_, _, s)| s.password.clone()).unwrap_or_default(),
        passphrase: passphrase.map(|(_, _, s)| s.passphrase.clone()).unwrap_or_default(),
    }
}

/// 터미널 없이 SSH에 로그인할 정보를 준비합니다. 사용자 이름이 없으면 먼저 묻고, 다른 값은 연결하면서 필요할 때
/// 묻습니다. `then`은 서버의 이름과 로그인 정보를 받습니다.
pub fn with_ssh_login(
    target: Target,
    window: &mut Window,
    cx: &mut App,
    then: impl FnOnce(String, Login, &mut App) + 'static,
) {
    // 열린 세션의 설정을 먼저 씁니다. 저장한 세션에는 사용자 이름이 비어 있을 수 있습니다.
    let open = store(cx).lives.iter().map(|(_, live)| live.read(cx)).find(|l| l.target == target);
    let saved = store(cx).profiles.list().iter().find(|p| p.target == target);
    let (name, options) = match (open, saved) {
        (Some(live), _) => (Some(live.name.clone()), live.options.clone()),
        (None, Some(profile)) => (Some(profile.name.clone()), profile.options.clone()),
        (None, None) => (None, store(cx).settings.clone()),
    };
    let finish = move |target: Target, cx: &mut App| {
        let secrets = known_secrets(&target, &options.ssh_key_file, cx);
        let name = name.unwrap_or_else(|| target.address());
        let Target::Ssh { host, port, user } = target else { return };
        then(name, Login::new(host, port, user, secrets, &options), cx);
    };
    if target.needs_login() {
        dialogs::login(target, window, cx, move |entered, cx| finish(entered.target, cx));
    } else {
        cx.defer(move |cx| finish(target, cx));
    }
}

impl Live {
    pub fn protocol(&self) -> Protocol {
        self.target.protocol()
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
    pub fn connect(&mut self, cx: &mut Context<Self>) {
        self.stop();
        let request = self.target.request(self.secrets.clone(), self.viewport);
        self.session = Session::new(self.id, &request, self.viewport);
        self.set_palette(cx);
        self.link = Link::Connecting;
        self.since = Instant::now();

        let (tx, mut rx) = tokio::sync::mpsc::channel(64);
        let (share, shared) = mpsc::unbounded_channel();
        self.shared = Some(shared);
        let hooks = Hooks { trust: store(cx).trust.clone(), prompts: store(cx).prompts.clone(), ssh: Some(share) };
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
        matches!(self.link, Link::Ended(Some(_))) && matches!(self.target, Target::Rdp { .. } | Target::Vnc { .. })
    }

    /// 새로 입력한 로그인 정보로 다시 연결합니다.
    pub fn log_in_again(&mut self, entered: dialogs::Entered, cx: &mut Context<Self>) {
        self.target = entered.target;
        self.secrets = Secrets::password(entered.password);
        self.keep = entered.keep;
        self.connect(cx);
    }

    fn receive(&mut self, event: ConnectionEvent, cx: &App) {
        match &event {
            ConnectionEvent::Connected(_) => {
                self.link = Link::Connected;
                self.since = Instant::now();
                self.verified = true;
                self.ssh = self.shared.as_mut().and_then(|s| s.try_recv().ok());
                if let Some(ssh) = &self.ssh {
                    self.secrets = ssh.secrets().clone();
                }
                if let (Some(keep), Some(entry)) = (self.keep.take(), self.target.password_entry()) {
                    store(cx).vault.keep(&entry, &self.secrets.password, keep);
                }
            }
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
        let frames = matches!(event, ConnectionEvent::Frames(_));
        self.session.handle_event(event);
        if frames && let Screen::Remote { display, .. } = self.session.screen() {
            self.tiles.mark(display);
        }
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
        self.pressed.clear();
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

    // ── 원격 화면 입력 ──────────────────────────────────────────────────

    fn forward_keys(mut keys: UnboundedReceiver<HookKey>, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            while let Some(key) = keys.next().await {
                if this.update(cx, |live, _| live.hook_key(key)).is_err() {
                    break;
                }
            }
        })
    }

    fn hook_key(&mut self, key: HookKey) {
        const VK_CAPITAL: u16 = 0x14;
        const VK_HANGUL: u16 = 0x15;
        const VK_HANJA: u16 = 0x19;
        const VK_END: u16 = 0x23;
        const VK_NUMLOCK: u16 = 0x90;
        const VK_SCROLL: u16 = 0x91;
        let HookKey::Key { code, extended, vk, down } = key else {
            return self.release_keys();
        };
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

    pub fn pointer(&mut self, x: u16, y: u16, button: Option<(RemoteMouseButton, bool)>) {
        self.session.remote_input(RemoteInput::MouseMove { x, y });
        if let Some((button, down)) = button {
            self.session.remote_input(RemoteInput::MouseButton { button, down });
        }
    }
}
