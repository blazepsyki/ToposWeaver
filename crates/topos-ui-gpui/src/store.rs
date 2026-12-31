// SPDX-License-Identifier: MIT OR Apache-2.0

//! 앱 전체가 함께 쓰는 상태입니다. 연결은 여기서 갖고, 화면은 세션 ID나 `Entity<Live>`로 참조합니다.

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;

use gpui::{AnyWindowHandle, App, AppContext as _, BorrowAppContext as _, Entity, Global, WeakEntity};
use serde::{Deserialize, Serialize};
use topos_core::files;
use topos_core::layout::{Layout, LayoutStore};
use topos_core::profile::ProfileStore;
use topos_core::settings::{self, SettingsData};
use topos_core::vault::Vault;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use topos_protocols::ssh_auth::{Prompt, Prompts};
use topos_protocols::trust::{Question, Trust};

use crate::edits::Edits;
use crate::live::Live;
use crate::theme;
use crate::transfer::Transfers;
use crate::tunnels::Tunnels;
use crate::web_login::WebLogin;
use crate::workspace::Workspace;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LeftPanel {
    Sessions,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RightPanel {
    Info,
    Files,
    Tunnels,
    Status,
}

/// 화면 설정입니다. 연결 설정([`SettingsData`])과 따로 저장합니다.
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub theme: String,
    /// 없으면 앱에 들어 있는 글꼴을 씁니다.
    pub terminal_font: Option<String>,
    pub terminal_font_size: f32,
    pub background_image: Option<PathBuf>,
    /// 배경 이미지의 진하기(%)입니다.
    pub background_strength: u8,
    pub confirm_close: bool,
    /// 앱을 시작할 때 지난번 배치를 엽니다.
    pub restore_layout: bool,
    pub confirm_paste: bool,
    /// 서버의 파일을 편집할 프로그램입니다. 없으면 메모장을 씁니다.
    pub editor: Option<PathBuf>,
    pub left_panel: Option<LeftPanel>,
    pub right_side: Option<RightPanel>,
    pub left_width: f32,
    pub right_width: f32,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            theme: theme::DARK.into(),
            terminal_font: None,
            terminal_font_size: 14.,
            background_image: None,
            background_strength: 20,
            confirm_close: true,
            restore_layout: false,
            confirm_paste: true,
            editor: None,
            left_panel: Some(LeftPanel::Sessions),
            right_side: None,
            left_width: 260.,
            right_width: 300.,
        }
    }
}

impl Prefs {
    fn path() -> PathBuf {
        files::data_dir().join("topos_weaver_ui.json")
    }
}

pub struct Store {
    pub rt: tokio::runtime::Runtime,
    pub settings: SettingsData,
    pub prefs: Prefs,
    pub profiles: ProfileStore,
    pub layouts: LayoutStore,
    /// 앱을 끝낼 때의 배치입니다. 다시 열면 없앱니다.
    pub previous: Option<Layout>,
    pub tunnels: Entity<Tunnels>,
    pub transfers: Entity<Transfers>,
    pub edits: Entity<Edits>,
    pub trust: Trust,
    /// 서버를 믿을지 묻는 요청입니다. 주 창이 가져가 처리합니다.
    pub questions: Option<UnboundedReceiver<Question>>,
    /// 비밀번호를 보관하는 곳입니다.
    pub vault: Vault,
    /// 비밀번호를 보관하지 못한 이유입니다. 주 창이 가져가 보여 줍니다.
    pub vault_failures: Option<UnboundedReceiver<String>>,
    pub prompts: Prompts,
    /// SSH와 게이트웨이의 로그인 값을 묻는 요청입니다. 주 창이 가져가 처리합니다.
    pub asked: Option<UnboundedReceiver<Prompt>>,
    /// 브라우저에서 받은 파일을 기다리는 창입니다.
    pub web_login: Option<(WeakEntity<WebLogin>, AnyWindowHandle)>,
    /// 열린 세션을 연 순서대로 둡니다.
    pub lives: Vec<(u64, Entity<Live>)>,
    pub next_id: u64,
    /// 마지막으로 쓴 세션입니다. 정보 패널과 빠른 실행이 사용합니다.
    pub active: Option<u64>,
    /// 동시 입력 중이면 값이 있고, 그 안에는 제외한 세션이 들어 있습니다.
    pub broadcast: Option<HashSet<u64>>,
    pub workspace: Option<(WeakEntity<Workspace>, AnyWindowHandle)>,
    pub detached: BTreeMap<u64, AnyWindowHandle>,
    /// 탭에서 바로 전체 화면으로 연 세션입니다. 전체 화면을 끝내면 탭으로 돌아갑니다.
    pub full_from_tab: HashSet<u64>,
    /// 새 창이 다른 프로그램의 포커스를 가져오지 않게 합니다. 자동 시험에서 씁니다.
    pub background: bool,
    /// 시작할 때 설정 파일과 자료 폴더에서 생긴 문제입니다. 주 창이 가져가 보여 줍니다.
    pub notices: Vec<String>,
}

impl Global for Store {}

impl Store {
    pub fn load(
        rt: tokio::runtime::Runtime,
        background: bool,
        writable: Result<(), String>,
        cx: &mut App,
    ) -> Self {
        let mut notices = Vec::new();
        if let Err(e) = writable {
            notices.push(format!(
                "자료 폴더에 쓸 수 없어 설정과 세션을 저장하지 못합니다. 쓸 수 있는 폴더로 앱을 옮기십시오. {e}"
            ));
        }
        let (settings, unread) = settings::load_settings();
        notices.extend(unread);
        let (prefs, unread) = files::load_config(&Prefs::path());
        notices.extend(unread);
        let (layouts, unread) = LayoutStore::load(LayoutStore::default_path());
        notices.extend(unread);
        let (ask, questions) = unbounded_channel();
        let (prompt, asked) = unbounded_channel();
        let (failed, vault_failures) = unbounded_channel();
        let vault = Vault::new("ToposWeaver", Some(failed));
        Self {
            rt,
            settings,
            prefs,
            profiles: ProfileStore::load(ProfileStore::default_path()),
            previous: Some(layouts.data().last.clone()).filter(|last| !last.is_empty()),
            layouts,
            tunnels: cx.new(|_| Tunnels::new()),
            transfers: cx.new(|_| Transfers::default()),
            edits: cx.new(|_| Edits::default()),
            trust: Trust::new(Some(ask)),
            questions: Some(questions),
            prompts: Prompts::new(prompt, Some(vault.clone())),
            vault,
            vault_failures: Some(vault_failures),
            asked: Some(asked),
            web_login: None,
            lives: Vec::new(),
            next_id: 1,
            active: None,
            broadcast: None,
            workspace: None,
            detached: BTreeMap::new(),
            full_from_tab: HashSet::new(),
            background,
            notices,
        }
    }

    pub fn live(&self, id: u64) -> Option<&Entity<Live>> {
        self.lives.iter().find(|(live, _)| *live == id).map(|(_, live)| live)
    }
}

pub fn store(cx: &App) -> &Store {
    cx.global()
}

/// 화면 설정을 바꾸고 저장합니다. 저장하지 못한 이유를 반환합니다.
pub fn change_prefs(cx: &mut App, change: impl FnOnce(&mut Prefs)) -> Result<(), String> {
    cx.update_global::<Store, _>(|store, _| {
        change(&mut store.prefs);
        files::save_config(&Prefs::path(), &store.prefs)
    })
}
