// SPDX-License-Identifier: MIT OR Apache-2.0

//! 앱의 명령 목록입니다. 메뉴와 빠른 실행이 함께 씁니다. 열 때마다 지금 상태로 만들며, 지금 쓸 수 없는 명령은
//! 메뉴에서 흐리게 보이고 빠른 실행에는 나오지 않습니다.

use std::rc::Rc;

use gpui::{prelude::*, *};
use gpui_component::{ActiveTheme as _, Icon, Placement};
use gpui_kit_assets::IconName;
use topos_core::files::data_dir;
use topos_core::local_shell::detect_local_shells;
use topos_core::profile::{Protocol, Target};
use topos_core::record;

use crate::live::{self, Live, Place};
use crate::session_panel::{Copy, FindText, Paste};
use crate::store::{LeftPanel, RightPanel, store};
use crate::workspace::{
    self, Arrange, CloseTab, Near, NewSession, NextTab, PreviousTab, QuickOpen, SplitDown, SplitRight, ToggleBroadcast,
    ToggleOverview, Workspace,
};
use crate::{dialogs, editor, files_tab, layouts, quick_open, theme, web_login};

pub type Run = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Clone)]
pub struct Command {
    pub label: SharedString,
    pub icon: Option<Icon>,
    /// 단축키를 보여 줄 때만 씁니다.
    pub keys: Option<Rc<dyn Action>>,
    pub run: Run,
    pub enabled: bool,
    pub checked: bool,
}

// 메뉴를 여는 동안만 쓰는 짧은 목록입니다.
#[allow(clippy::large_enum_variant)]
pub enum Entry {
    Command(Command),
    Separator,
    Submenu(&'static str, Vec<Command>),
}

pub struct Menu {
    pub name: &'static str,
    pub key: &'static str,
    pub entries: fn(&App) -> Vec<Entry>,
}

pub const MENUS: [Menu; 6] = [
    Menu { name: "파일", key: "alt-f", entries: file },
    Menu { name: "편집", key: "alt-e", entries: edit },
    Menu { name: "세션", key: "alt-s", entries: session },
    Menu { name: "보기", key: "alt-v", entries: view },
    Menu { name: "배치", key: "alt-l", entries: layout },
    Menu { name: "도움말", key: "alt-h", entries: help },
];

/// 빠른 실행에서는 세션으로 따로 보여 주므로 명령으로 넣지 않습니다.
pub const RECENT: &str = "최근 세션";
const RECENT_COUNT: usize = 10;

impl Command {
    fn new(label: impl Into<SharedString>, run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self { label: label.into(), icon: None, keys: None, run: Rc::new(run), enabled: true, checked: false }
    }

    /// 작업 공간에서 실행합니다.
    fn on_workspace(
        label: impl Into<SharedString>,
        run: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) + Clone + 'static,
    ) -> Self {
        Self::new(label, move |_, cx| {
            let run = run.clone();
            cx.defer(move |cx| workspace::with_workspace(cx, run));
        })
    }

    /// 작업 공간의 단축키와 같은 동작입니다.
    fn action(label: &'static str, action: impl Action) -> Self {
        let keys: Rc<dyn Action> = Rc::new(action);
        let run = keys.clone();
        let this = Self::new(label, move |_, cx| {
            let run = run.clone();
            cx.defer(move |cx| workspace::dispatch(&*run, |w, _| Some(w.focus.clone()), cx));
        });
        Self { keys: Some(keys), ..this }
    }

    /// 마지막으로 쓴 터미널에서 실행합니다. 다른 곳을 누른 뒤에도 쓸 수 있습니다.
    fn on_terminal(label: &'static str, action: impl Action, cx: &App) -> Self {
        let keys: Rc<dyn Action> = Rc::new(action);
        let run = keys.clone();
        let this = Self::new(label, move |_, cx| {
            let run = run.clone();
            cx.defer(move |cx| {
                workspace::with_workspace(cx, |w, window, cx| {
                    if let Some(panel) = w.active(cx) {
                        window.focus(&panel.focus_handle(cx), cx);
                    }
                });
                workspace::dispatch(&*run, |w, cx| Some(w.active(cx)?.focus_handle(cx)), cx);
            });
        });
        let terminal = active(cx).is_some_and(|live| live.read(cx).is_terminal());
        Self { keys: Some(keys), enabled: terminal, ..this }
    }

    fn icon(self, icon: Icon) -> Self {
        Self { icon: Some(icon), ..self }
    }

    fn enabled(self, enabled: bool) -> Self {
        Self { enabled, ..self }
    }

    fn checked(self, checked: bool) -> Self {
        Self { checked, ..self }
    }
}

impl From<Command> for Entry {
    fn from(command: Command) -> Self {
        Self::Command(command)
    }
}

/// 마지막으로 쓴 세션입니다.
fn active(cx: &App) -> Option<Entity<Live>> {
    store(cx).live(store(cx).active?).cloned()
}

fn file(cx: &App) -> Vec<Entry> {
    let shells = detect_local_shells().into_iter().map(|shell| {
        Command::new(shell.name.clone(), move |window, cx| {
            let target = Target::Local { program: shell.program.clone(), args: shell.args.clone() };
            workspace::open_named(shell.name.clone(), target, window, cx);
        })
        .icon(Icon::new(IconName::SquareTerminal))
    });
    let mut entries = vec![Command::action("새 세션...", NewSession).into(), Entry::Submenu("새 로컬 셸", shells.collect())];
    let mut recent: Vec<_> = store(cx).profiles.list().iter().filter(|p| p.last_used.is_some()).collect();
    recent.sort_by_key(|p| std::cmp::Reverse(p.last_used));
    if !recent.is_empty() {
        let recent = recent.iter().take(RECENT_COUNT).map(|p| {
            let (id, protocol) = (p.id, p.target.protocol());
            Command::new(p.name.clone(), move |window, cx| workspace::open_profile(id, window, cx))
                .icon(Icon::new(theme::protocol_icon(protocol)).text_color(theme::protocol_color(protocol, cx)))
        });
        entries.push(Entry::Submenu(RECENT, recent.collect()));
    }
    entries.push(Command::new("원격 데스크톱 파일(.rdp) 열기...", web_login::choose_file).into());
    let saved = !store(cx).profiles.list().is_empty();
    entries.extend([
        Entry::Separator,
        Command::new("세션 가져오기 (MobaXterm, 내보낸 파일)...", dialogs::import_sessions).into(),
        Command::new("세션 내보내기...", dialogs::export_sessions).enabled(saved).into(),
        Entry::Separator,
        Command::on_workspace("설정", |w, window, cx| w.open_settings(window, cx)).into(),
        Entry::Separator,
        Command::action("세션 닫기", CloseTab).enabled(active(cx).is_some()).into(),
        Command::new("종료", |window, cx| {
            workspace::confirm_quit(window, cx);
        })
        .into(),
    ]);
    entries
}

fn edit(cx: &App) -> Vec<Entry> {
    vec![
        Command::on_terminal("복사", Copy, cx).into(),
        Command::on_terminal("붙여넣기", Paste, cx).into(),
        Entry::Separator,
        Command::on_terminal("찾기", FindText, cx).into(),
    ]
}

/// 세션 하나에 쓰는 명령입니다. 메뉴의 "세션"과 탭의 메뉴가 함께 씁니다.
fn one(entity: &Entity<Live>, cx: &App) -> Vec<Entry> {
    let (store, live) = (store(cx), entity.read(cx));
    let (id, protocol) = (live.id, live.protocol());
    let saved = live.profile.filter(|id| store.profiles.get(*id).is_some());
    let (target, via) = (live.target.clone(), live.via.clone());
    let one = entity.clone();
    let mut entries: Vec<Entry> = vec![if live.is_open() {
        Command::new("연결 끊기", move |_, cx| one.update(cx, |live, cx| live.disconnect(cx))).into()
    } else {
        Command::new("다시 연결", move |window, cx| live::reconnect(&one, window, cx)).into()
    }];
    // 시리얼 포트는 한 번에 하나만 열 수 있습니다.
    if protocol != Protocol::Serial {
        entries.push(Command::new("탭 복제", move |window, cx| workspace::duplicate(id, window, cx)).into());
    }
    if protocol == Protocol::Ssh {
        let files = move |window: &mut Window, cx: &mut App| files_tab::open(Place::Live(id), window, cx);
        entries.push(Command::new("파일 전송 탭 열기", files).into());
    }
    entries.push(match saved {
        Some(profile) => Command::new("세션 편집...", move |window, cx| editor::open(Some(profile), window, cx)).into(),
        None => Command::new("세션으로 저장...", move |window, cx| {
            editor::save_as(target.clone(), via.clone(), window, cx);
        })
        .into(),
    });
    entries.push(Entry::Separator);
    let detached = store.detached.contains_key(&id);
    let detach = Command::new("별도 창으로 분리", move |_, cx| cx.defer(move |cx| workspace::detach(id, cx)));
    entries.push(detach.enabled(!detached).into());
    let full = move |_: &mut Window, cx: &mut App| cx.defer(move |cx| workspace::toggle_full(id, cx));
    entries.push(Command::new("전체 화면 (Ctrl+Alt+Break)", full).into());
    if live.is_terminal() {
        let one = entity.clone();
        let record = move |_: &mut Window, cx: &mut App| one.update(cx, |live, cx| live.toggle_recording(cx));
        entries.push(Entry::Separator);
        entries.push(Command::new("출력을 파일로 기록", record).checked(live.session.recorder().is_some()).into());
    }
    if live.can_break() {
        let one = entity.clone();
        entries.push(Command::new("Break 보내기", move |_, cx| one.read(cx).session.send_break()).into());
    }
    entries
}

/// 탭을 오른쪽 단추로 눌렀을 때의 메뉴입니다. 마지막으로 쓴 세션이 아니라 누른 탭에 적용합니다.
pub fn tab(id: u64, cx: &App) -> Vec<Entry> {
    let store = store(cx);
    let Some(live) = store.live(id) else { return Vec::new() };
    let workspace = store.workspace.as_ref().and_then(|(w, _)| w.upgrade());
    let any = |near| workspace.as_ref().is_some_and(|w| !w.read(cx).near(id, near, cx).is_empty());
    let split = |label: &'static str, to: Placement| {
        let split = Command::on_workspace(label, move |w, window, cx| w.split_tab(id, to, window, cx));
        split.enabled(any(Near::Others)).into()
    };
    let close = |label: &'static str, near: Near| {
        Command::new(label, move |window, cx| workspace::close_near(id, near, window, cx)).enabled(any(near)).into()
    };
    let mut entries = one(live, cx);
    entries.extend([
        Entry::Separator,
        split("오른쪽에 나란히", Placement::Right),
        split("아래에 나란히", Placement::Bottom),
        Entry::Separator,
        Command::new("닫기", move |window, cx| workspace::request_close(id, window, cx)).into(),
        close("다른 탭 닫기", Near::Others),
        close("오른쪽 탭 닫기", Near::Right),
        close("모든 탭 닫기", Near::All),
    ]);
    entries
}

fn session(cx: &App) -> Vec<Entry> {
    let store = store(cx);
    let mut entries = match active(cx) {
        None => vec![Command::new("다시 연결", |_, _| ()).enabled(false).into()],
        Some(live) => one(&live, cx),
    };
    if record::folder().is_dir() {
        entries.push(Command::new("기록 폴더 열기", |_, cx| cx.open_with_system(&record::folder())).into());
    }
    let terminals = store.lives.iter().any(|(_, live)| live.read(cx).is_terminal());
    let several = store.lives.len() > 1;
    entries.extend([
        Entry::Separator,
        Command::action("여러 터미널에 동시 입력", ToggleBroadcast)
            .checked(store.broadcast.is_some())
            .enabled(terminals)
            .into(),
        Entry::Separator,
        Command::action("다음 세션", NextTab).enabled(several).into(),
        Command::action("이전 세션", PreviousTab).enabled(several).into(),
    ]);
    entries
}

fn view(cx: &App) -> Vec<Entry> {
    let (left, right) = (store(cx).prefs.left_panel, store(cx).prefs.right_side);
    let panel = |label: &'static str, panel: RightPanel| {
        Command::new(label, move |window, cx| workspace::toggle_right(panel, window, cx)).checked(right == Some(panel)).into()
    };
    let theme = if cx.theme().is_dark() { "밝은 테마로 바꾸기" } else { "어두운 테마로 바꾸기" };
    vec![
        Command::action("세션 찾기와 빠른 실행...", QuickOpen).into(),
        Command::new("모든 명령...", |window, cx| quick_open::open(">", window, cx)).into(),
        Entry::Separator,
        Command::on_workspace("시작 화면", |w, window, cx| w.open_home(window, cx)).into(),
        Command::action("열린 세션 전체 보기", ToggleOverview).enabled(!store(cx).lives.is_empty()).into(),
        Entry::Separator,
        Command::new("세션 목록", workspace::toggle_left).checked(left == Some(LeftPanel::Sessions)).into(),
        panel("세션 정보", RightPanel::Info),
        panel("원격 파일", RightPanel::Files),
        panel("SSH 터널", RightPanel::Tunnels),
        panel("서버 상태", RightPanel::Status),
        Entry::Separator,
        Command::new(theme, workspace::toggle_theme).into(),
    ]
}

fn layout(cx: &App) -> Vec<Entry> {
    let store = store(cx);
    let split = store.workspace.as_ref().and_then(|(w, _)| w.upgrade()).is_some_and(|w| w.read(cx).can_split(cx));
    let any = !store.lives.is_empty();
    let arrange = |label: &'static str, how: Arrange| {
        Command::on_workspace(label, move |w, window, cx| w.arrange(how, window, cx)).enabled(any).into()
    };
    let previous = store.previous.iter().map(|layout| ("지난번 배치".to_owned(), layout.clone()));
    let saved = previous.chain(store.layouts.data().saved.iter().map(|layout| (layout.name.clone(), layout.clone())));
    let saved: Vec<_> = saved
        .map(|(name, layout)| Command::new(name, move |_: &mut Window, cx: &mut App| layouts::open(layout.clone(), cx)))
        .collect();
    let mut entries = vec![
        Command::action("현재 탭을 오른쪽에 나란히", SplitRight).enabled(split).into(),
        Command::action("현재 탭을 아래에 나란히", SplitDown).enabled(split).into(),
        Entry::Separator,
        arrange("모두 탭으로", Arrange::Tabs),
        arrange("모두 가로로 나란히", Arrange::Columns),
        arrange("모두 세로로 나란히", Arrange::Rows),
        arrange("모두 바둑판으로", Arrange::Grid),
        Entry::Separator,
        Command::new("지금 배치 저장...", layouts::save_current).enabled(any).into(),
    ];
    if !saved.is_empty() {
        entries.push(Entry::Submenu("배치 열기", saved));
    }
    entries
}

fn help(_: &App) -> Vec<Entry> {
    vec![
        Command::new("자료 폴더 열기", |_, cx| cx.open_with_system(&data_dir())).into(),
        Command::new("로그 폴더 열기", |_, cx| cx.open_with_system(&data_dir().join("logs"))).into(),
        Entry::Separator,
        Command::new("릴리즈 페이지 열기", |_, cx| {
            cx.open_url("https://github.com/blazepsyki/ToposWeaver/releases");
        })
        .into(),
        Entry::Separator,
        Command::on_workspace("ToposWeaver 정보", |w, window, cx| w.open_about(window, cx)).into(),
    ]
}
