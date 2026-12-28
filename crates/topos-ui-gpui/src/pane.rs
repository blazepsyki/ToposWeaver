// SPDX-License-Identifier: MIT OR Apache-2.0

//! 폴더 하나의 내용을 보여 주는 목록입니다. 이 컴퓨터와 서버의 파일을 같은 방법으로 다룹니다.

use std::collections::BTreeSet;
use std::path::PathBuf;

use futures::FutureExt as _;
use futures::future::BoxFuture;
use gpui::{prelude::*, *};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_component::notification::Notification;
use gpui_component::spinner::Spinner;
use gpui_component::{ActiveTheme as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName;
use topos_protocols::sftp::{self, Entry, RemotePath, Sftp};

use crate::store::store;
use crate::{dialogs, local_files};

actions!(files, [SwitchPane]);

/// 비동기 작업을 tokio에서 실행하고, 결과를 화면 쪽에서 기다릴 수 있게 합니다.
pub fn spawn<T: Send + 'static>(
    cx: &App,
    work: impl Future<Output = Result<T, String>> + Send + 'static,
) -> BoxFuture<'static, Result<T, String>> {
    let handle = store(cx).rt.spawn(work);
    async move { handle.await.unwrap_or_else(|e| Err(e.to_string())) }.boxed()
}

#[derive(Clone)]
pub enum Fs {
    Local,
    Remote(Sftp),
}

#[derive(Clone, Debug, PartialEq)]
pub enum At {
    /// 빈 경로는 드라이브 목록입니다.
    Local(PathBuf),
    Remote(RemotePath),
}

impl At {
    pub fn text(&self) -> String {
        match self {
            Self::Local(path) => path.display().to_string(),
            Self::Remote(path) => path.to_string_lossy().into_owned(),
        }
    }

    fn parent(&self) -> Option<Self> {
        match self {
            Self::Local(path) if path.as_os_str().is_empty() => None,
            Self::Local(path) => Some(Self::Local(path.parent().map(Into::into).unwrap_or_default())),
            Self::Remote(path) => sftp::parent(path).map(Self::Remote),
        }
    }

    fn join(&self, name: &str) -> Self {
        match self {
            Self::Local(path) => Self::Local(path.join(name)),
            Self::Remote(path) => Self::Remote(sftp::join(path, name)),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Row {
    pub name: String,
    pub dir: bool,
    pub link: bool,
    pub size: u64,
    pub modified: Option<u64>,
    pub mode: Option<u32>,
    pub at: At,
}

impl From<Entry> for Row {
    fn from(e: Entry) -> Self {
        let Entry { name, path, dir, link, size, modified, mode } = e;
        Self { name, dir, link, size, modified, mode, at: At::Remote(path) }
    }
}

impl Row {
    pub fn entry(&self) -> Option<Entry> {
        let At::Remote(path) = &self.at else { return None };
        Some(Entry {
            name: self.name.clone(),
            path: path.clone(),
            dir: self.dir,
            link: self.link,
            size: self.size,
            modified: self.modified,
            mode: self.mode,
        })
    }
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tokio::task::spawn_blocking(work).await.unwrap_or_else(|e| Err(e.to_string()))
}

impl Fs {
    /// 정리한 경로와 그 안의 목록을 반환합니다.
    async fn list(self, dir: At) -> Result<(At, Vec<Row>), String> {
        match (self, dir) {
            (Self::Local, At::Local(dir)) => blocking(move || {
                let rows = local_files::list(&dir)?;
                Ok((At::Local(dir), rows))
            })
            .await,
            (Self::Remote(sftp), At::Remote(dir)) => {
                let dir = sftp.canonicalize(dir).await?;
                let rows = sftp.list(&dir).await?.into_iter().map(Row::from).collect();
                Ok((At::Remote(dir), rows))
            }
            _ => Err("다른 쪽의 경로입니다.".into()),
        }
    }

    async fn create_dir(self, at: At) -> Result<(), String> {
        match (self, at) {
            (Self::Local, At::Local(path)) => blocking(move || std::fs::create_dir(path).map_err(|e| e.to_string())).await,
            (Self::Remote(sftp), At::Remote(path)) => sftp.create_dir(&path).await,
            _ => Err("다른 쪽의 경로입니다.".into()),
        }
    }

    async fn rename(self, from: At, to: At) -> Result<(), String> {
        match (self, from, to) {
            (Self::Local, At::Local(from), At::Local(to)) => blocking(move || local_files::rename(&from, &to)).await,
            (Self::Remote(sftp), At::Remote(from), At::Remote(to)) => sftp.rename(&from, &to).await,
            _ => Err("다른 쪽의 경로입니다.".into()),
        }
    }

    async fn set_mode(self, rows: Vec<Row>, mode: u32, inside: bool) -> Result<(), String> {
        let Self::Remote(sftp) = self else { return Err("서버의 파일만 권한을 바꿀 수 있습니다.".into()) };
        for entry in rows.iter().filter_map(Row::entry) {
            sftp.set_mode(&entry, mode, inside).await?;
        }
        Ok(())
    }

    pub async fn remove(self, rows: Vec<Row>) -> Result<(), String> {
        match self {
            Self::Local => {
                let paths = rows.into_iter().filter_map(|r| if let At::Local(path) = r.at { Some(path) } else { None });
                let paths = paths.collect();
                blocking(move || local_files::recycle(paths)).await
            }
            Self::Remote(sftp) => {
                for entry in rows.iter().filter_map(Row::entry) {
                    sftp.remove(&entry).await?;
                }
                Ok(())
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Column {
    Name,
    Size,
    Modified,
}

pub enum PaneEvent {
    /// 고른 항목을 다른 쪽으로 보냅니다.
    Copy,
    Move,
    /// 서버의 파일을 편집기로 엽니다.
    Edit(Entry),
    /// 다른 쪽 목록으로 옮겨 갑니다.
    Switch,
    /// 탐색기에서 끌어다 놓은 파일입니다.
    DropFiles(Vec<PathBuf>),
    /// 다른 목록에서 끌어다 놓았습니다.
    DropRows(EntityId),
}

/// 목록에서 끌고 있는 항목입니다. 실제 항목은 원래 목록의 선택을 따릅니다.
struct Dragged {
    from: EntityId,
    label: SharedString,
}

struct DragLabel(SharedString);

impl Render for DragLabel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div().px_2().py_1().rounded(theme.radius).bg(theme.popover).text_color(theme.popover_foreground).text_sm().child(self.0.clone())
    }
}

pub struct Pane {
    fs: Option<Fs>,
    dir: Option<At>,
    rows: Vec<Row>,
    selected: BTreeSet<usize>,
    /// 키보드가 가리키는 항목과, Shift로 범위를 고를 때의 시작입니다.
    cursor: usize,
    anchor: usize,
    sort: (Column, bool),
    path: Entity<InputState>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    /// 진행 중인 작업의 이름입니다.
    busy: Option<&'static str>,
    error: Option<String>,
    /// 좁은 자리에서는 바꾼 시각을 보여 주지 않습니다.
    compact: bool,
    work: Task<()>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<PaneEvent> for Pane {}

impl Focusable for Pane {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Pane {
    pub fn new(compact: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let path = cx.new(|cx| InputState::new(window, cx).placeholder("경로"));
        let subs = vec![cx.subscribe_in(&path, window, |this, path, event: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                let text = path.read(cx).value().trim().to_owned();
                this.go_to_text(&text, window, cx);
            }
        })];
        Self {
            fs: None,
            dir: None,
            rows: Vec::new(),
            selected: BTreeSet::new(),
            cursor: 0,
            anchor: 0,
            sort: (Column::Name, true),
            path,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            busy: None,
            error: None,
            compact,
            work: Task::ready(()),
            _subs: subs,
        }
    }

    /// 파일을 볼 곳을 정합니다. 보던 폴더가 있으면 그 폴더를 다시 엽니다.
    pub fn attach(&mut self, fs: Fs, window: &mut Window, cx: &mut Context<Self>) {
        let start = match &fs {
            Fs::Local => At::Local(std::env::home_dir().unwrap_or_default()),
            Fs::Remote(_) => At::Remote(".".to_owned().into()),
        };
        self.fs = Some(fs);
        self.go(self.dir.clone().unwrap_or(start), None, window, cx);
    }

    pub fn detach(&mut self, cx: &mut Context<Self>) {
        self.fs = None;
        self.busy = None;
        self.error = None;
        self.work = Task::ready(());
        cx.notify();
    }

    pub fn fs(&self) -> Option<&Fs> {
        self.fs.as_ref()
    }

    pub fn dir(&self) -> Option<&At> {
        self.dir.as_ref()
    }

    pub fn selection(&self) -> Vec<Row> {
        self.selected.iter().filter_map(|i| self.rows.get(*i)).cloned().collect()
    }

    // ── 폴더 이동 ───────────────────────────────────────────────────────

    fn go_to_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let at = match self.fs {
            None => return,
            Some(Fs::Local) => At::Local(text.into()),
            // SFTP 서버는 `~`를 모르므로 로그인한 폴더 기준의 경로로 바꿉니다.
            Some(Fs::Remote(_)) => At::Remote(match text.strip_prefix('~') {
                Some(rest) if rest.is_empty() || rest.starts_with('/') => format!(".{rest}").into(),
                _ if text.is_empty() => ".".to_owned().into(),
                _ => text.to_owned().into(),
            }),
        };
        self.go(at, None, window, cx);
        window.focus(&self.focus, cx);
    }

    /// `select`는 연 뒤에 고를 이름입니다.
    fn go(&mut self, at: At, select: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(fs) = self.fs.clone() else { return };
        self.busy = Some("여는 중");
        self.error = None;
        let listed = spawn(cx, fs.list(at));
        self.work = cx.spawn_in(window, async move |this, cx| {
            let result = listed.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = None;
                match result {
                    Ok((dir, rows)) => this.show(dir, rows, select, window, cx),
                    Err(e) => this.error = Some(e),
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    fn show(&mut self, dir: At, rows: Vec<Row>, select: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let same = self.dir.as_ref() == Some(&dir);
        let names: BTreeSet<String> = match select {
            Some(name) => [name].into(),
            None if same => self.selection().into_iter().map(|r| r.name).collect(),
            None => BTreeSet::new(),
        };
        let cursor = names.first().cloned().or_else(|| same.then(|| self.rows.get(self.cursor).map(|r| r.name.clone())).flatten());
        self.path.update(cx, |input, cx| input.set_value(dir.text(), window, cx));
        self.dir = Some(dir);
        self.rows = rows;
        self.sort_rows();
        self.selected = (0..self.rows.len()).filter(|i| names.contains(&self.rows[*i].name)).collect();
        self.cursor = cursor.and_then(|name| self.rows.iter().position(|r| r.name == name)).unwrap_or(0);
        self.anchor = self.cursor;
        if !same || !names.is_empty() {
            self.scroll.scroll_to_item(self.cursor, ScrollStrategy::Nearest);
        }
    }

    fn sort_rows(&mut self) {
        let (column, up) = self.sort;
        self.rows.sort_by_cached_key(|r| r.name.to_lowercase());
        match column {
            Column::Name => {}
            Column::Size => self.rows.sort_by_key(|r| r.size),
            Column::Modified => self.rows.sort_by_key(|r| r.modified),
        }
        if !up {
            self.rows.reverse();
        }
        self.rows.sort_by_key(|r| !r.dir);
    }

    pub fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(dir) = self.dir.clone() {
            self.go(dir, None, window, cx);
        }
    }

    fn up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dir) = &self.dir else { return };
        let Some(parent) = dir.parent() else { return };
        let from = dir.text().trim_end_matches(['/', '\\']).to_owned();
        // 드라이브 목록에서는 이름에 역슬래시가 붙어 있습니다.
        let name = match &parent {
            At::Local(path) if path.as_os_str().is_empty() => format!("{from}\\"),
            _ => from.rsplit(['/', '\\']).next().unwrap_or_default().to_owned(),
        };
        self.go(parent, Some(name), window, cx);
    }

    fn enter(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        match self.rows.get(ix) {
            Some(row) if row.dir => self.go(row.at.clone(), None, window, cx),
            Some(row) => {
                if let Some(entry) = row.entry() {
                    cx.emit(PaneEvent::Edit(entry));
                }
            }
            None => {}
        }
    }

    /// 고른 파일 하나를 편집합니다.
    pub fn edit(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(row) = self.editable() {
            cx.emit(PaneEvent::Edit(row));
        }
    }

    /// 편집할 수 있는 항목 하나만 골랐으면 반환합니다. 이 컴퓨터의 파일은 다루지 않습니다.
    fn editable(&self) -> Option<Entry> {
        let one = self.selected.first().filter(|_| self.selected.len() == 1);
        self.rows.get(*one?).filter(|r| !r.dir)?.entry()
    }

    // ── 바꾸기 ──────────────────────────────────────────────────────────

    /// 작업을 마치면 목록을 다시 읽고, 실패하면 이유를 알립니다.
    fn change(
        &mut self,
        label: &'static str,
        select: Option<String>,
        work: impl Future<Output = Result<(), String>> + Send + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy = Some(label);
        let done = spawn(cx, work);
        self.work = cx.spawn_in(window, async move |this, cx| {
            let result = done.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = None;
                if let Err(e) = result {
                    window.push_notification(Notification::error(e).title("작업을 마치지 못했습니다"), cx);
                }
                if let Some(dir) = this.dir.clone() {
                    this.go(dir, select, window, cx);
                }
            });
        });
        cx.notify();
    }

    fn valid_name(&self, name: &str) -> Result<(), &'static str> {
        let bad = match self.fs {
            Some(Fs::Local) => name.contains(|c: char| r#"<>:"/\|?*"#.contains(c)) || name.ends_with(['.', ' ']),
            _ => name.contains('/'),
        };
        if name.is_empty() || name == "." || name == ".." || bad { Err("쓸 수 없는 이름입니다.") } else { Ok(()) }
    }

    pub fn create_dir(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.fs.is_none() || self.dir.is_none() {
            return;
        }
        let this = cx.weak_entity();
        dialogs::ask_name("새 폴더", "", "만들기", window, cx, move |name, window, cx| {
            this.update(cx, |this, cx| {
                this.valid_name(&name)?;
                if let (Some(fs), Some(dir)) = (this.fs.clone(), &this.dir) {
                    let work = fs.create_dir(dir.join(&name));
                    this.change("만드는 중", Some(name), work, window, cx);
                }
                Ok(())
            })
            .unwrap_or(Ok(()))
        });
    }

    pub fn rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.selection().into_iter().next().filter(|_| self.selected.len() == 1) else { return };
        let this = cx.weak_entity();
        let old = row.name.clone();
        dialogs::ask_name("이름 바꾸기", &old, "바꾸기", window, cx, move |name, window, cx| {
            this.update(cx, |this, cx| {
                this.valid_name(&name)?;
                if name != row.name
                    && let (Some(fs), Some(dir)) = (this.fs.clone(), &this.dir)
                {
                    let work = fs.rename(row.at.clone(), dir.join(&name));
                    this.change("바꾸는 중", Some(name), work, window, cx);
                }
                Ok(())
            })
            .unwrap_or(Ok(()))
        });
    }

    pub fn remove(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.selection();
        let Some(fs) = self.fs.clone().filter(|_| !rows.is_empty()) else { return };
        let what = if rows.len() == 1 { format!("'{}'", rows[0].name) } else { format!("{}개 항목", rows.len()) };
        let (title, detail, label, danger) = match fs {
            Fs::Local => (format!("{what}을(를) 휴지통으로 보내겠습니까?"), "휴지통에서 되돌릴 수 있습니다.", "휴지통으로 보내기", false),
            Fs::Remote(_) => (
                format!("서버에서 {what}을(를) 지우겠습니까?"),
                "폴더는 안에 든 것까지 지웁니다. 서버에서 지운 파일은 되돌릴 수 없습니다.",
                "지우기",
                true,
            ),
        };
        let this = cx.weak_entity();
        dialogs::confirm(title, detail, label, danger, window, cx, move |window, cx| {
            let (fs, rows) = (fs.clone(), rows.clone());
            let _ = this.update(cx, |this, cx| this.change("지우는 중", None, fs.remove(rows), window, cx));
        });
    }

    /// 서버에 있는 항목의 권한을 바꿉니다.
    fn change_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.selection();
        let (Some(fs @ Fs::Remote(_)), Some(first)) = (self.fs.clone(), rows.first()) else { return };
        let title = if rows.len() == 1 { format!("'{}'의 권한", first.name) } else { format!("{}개 항목의 권한", rows.len()) };
        let (mode, folder) = (first.mode.unwrap_or(0o644) & 0o777, rows.iter().any(|r| r.dir));
        let this = cx.weak_entity();
        dialogs::ask_mode(title, mode, folder, window, cx, move |mode, inside, window, cx| {
            let work = fs.clone().set_mode(rows.clone(), mode, inside);
            let _ = this.update(cx, |this, cx| this.change("권한을 바꾸는 중", None, work, window, cx));
        });
    }

    // ── 고르기 ──────────────────────────────────────────────────────────

    fn select_to(&mut self, ix: usize, extend: bool, cx: &mut Context<Self>) {
        if self.rows.is_empty() {
            return;
        }
        self.cursor = ix.min(self.rows.len() - 1);
        if !extend {
            self.anchor = self.cursor;
        }
        self.selected = (self.anchor.min(self.cursor)..=self.anchor.max(self.cursor)).collect();
        self.scroll.scroll_to_item(self.cursor, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn toggle(&mut self, ix: usize, cx: &mut Context<Self>) {
        if !self.selected.remove(&ix) {
            self.selected.insert(ix);
        }
        (self.cursor, self.anchor) = (ix, ix);
        cx.notify();
    }

    fn press(&mut self, ix: usize, modifiers: Modifiers, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        // 이미 고른 항목은 끌 수 있도록 누를 때는 그대로 두고, 뗄 때 하나만 고릅니다.
        if !modifiers.modified() && !self.selected.contains(&ix) {
            self.select_to(ix, false, cx);
        }
    }

    fn click(&mut self, ix: usize, event: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        let modifiers = event.modifiers();
        if modifiers.control {
            self.toggle(ix, cx);
        } else if event.click_count() == 2 {
            self.enter(ix, window, cx);
        } else {
            self.select_to(ix, modifiers.shift, cx);
        }
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        const PAGE: usize = 15;
        let mods = event.keystroke.modifiers;
        let last = self.rows.len().saturating_sub(1);
        match event.keystroke.key.as_str() {
            "up" => self.select_to(self.cursor.saturating_sub(1), mods.shift, cx),
            "down" => {
                let next = if self.selected.is_empty() { self.cursor } else { self.cursor + 1 };
                self.select_to(next, mods.shift, cx);
            }
            "pageup" => self.select_to(self.cursor.saturating_sub(PAGE), mods.shift, cx),
            "pagedown" => self.select_to(self.cursor + PAGE, mods.shift, cx),
            "home" => self.select_to(0, mods.shift, cx),
            "end" => self.select_to(last, mods.shift, cx),
            "a" if mods.control => {
                self.selected = (0..self.rows.len()).collect();
                cx.notify();
            }
            "r" if mods.control => self.refresh(window, cx),
            "space" | "insert" if !self.rows.is_empty() => {
                let next = (self.cursor + 1).min(last);
                self.toggle(self.cursor, cx);
                (self.cursor, self.anchor) = (next, next);
                self.scroll.scroll_to_item(next, ScrollStrategy::Nearest);
            }
            "enter" => self.enter(self.cursor, window, cx),
            "backspace" => self.up(window, cx),
            "f2" => self.rename(window, cx),
            "f4" => self.edit(window, cx),
            "f5" => cx.emit(PaneEvent::Copy),
            "f6" => cx.emit(PaneEvent::Move),
            "f7" => self.create_dir(window, cx),
            "f8" | "delete" => self.remove(window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    // ── 그리기 ──────────────────────────────────────────────────────────

    fn row(&self, ix: usize, focused: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let row = &self.rows[ix];
        let theme = cx.theme();
        let (muted, hover) = (theme.muted_foreground, theme.list_hover);
        let selected = self.selected.contains(&ix);
        let label: SharedString = match self.selected.len() {
            n if selected && n > 1 => format!("{n}개 항목").into(),
            _ => row.name.clone().into(),
        };
        let dragged = Dragged { from: cx.entity_id(), label };
        let icon = match (row.dir, row.link) {
            (true, false) => Icon::new(IconName::Folder).text_color(theme.ring),
            (true, true) => Icon::new(IconName::FolderSymlink).text_color(theme.ring),
            (false, false) => Icon::new(IconName::File).text_color(muted),
            (false, true) => Icon::new(IconName::FileSymlink).text_color(muted),
        };
        h_flex()
            .id(ix)
            .h(px(26.))
            .w_full()
            .px_2()
            .gap_2()
            .text_sm()
            .border_1()
            .border_color(if focused && ix == self.cursor { theme.ring.opacity(0.6) } else { transparent_black() })
            .when(selected, |r| r.bg(theme.list_active))
            .when(!selected, |r| r.hover(move |s| s.bg(hover)))
            .child(icon.small().flex_none())
            .child(name_column().truncate().child(row.name.clone()))
            .child(div().w_16().flex_none().text_right().text_xs().text_color(muted).child(if row.dir {
                String::new()
            } else {
                size_text(row.size)
            }))
            .when(!self.compact, |r| {
                r.child(time_column(div()).text_xs().text_color(muted).child(row.modified.map(time_text).unwrap_or_default()))
            })
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                this.press(ix, e.modifiers, window, cx);
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, _, window, cx| {
                window.focus(&this.focus, cx);
                if !this.selected.contains(&ix) {
                    this.select_to(ix, false, cx);
                }
            }))
            .on_click(cx.listener(move |this, e, window, cx| this.click(ix, e, window, cx)))
            .on_drag(dragged, |d, _, _, cx| cx.new(|_| DragLabel(d.label.clone())))
    }

    /// 목록을 오른쪽 단추로 눌렀을 때의 메뉴입니다.
    fn menu(this: &Entity<Self>, menu: PopupMenu, cx: &App) -> PopupMenu {
        let pane = this.read(cx);
        let (remote, count) = (matches!(pane.fs, Some(Fs::Remote(_))), pane.selected.len());
        let item = |label: &'static str, icon: IconName, run: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            let this = this.clone();
            PopupMenuItem::new(label).icon(icon).on_click(move |_, window, cx| this.update(cx, |pane, cx| run(pane, window, cx)))
        };
        let (copy, icon) = if remote { ("받기 (F5)", IconName::Download) } else { ("서버로 보내기 (F5)", IconName::Upload) };
        menu.when(count > 0, |menu| {
            menu.when(pane.editable().is_some(), |menu| menu.item(item("편집 (F4)", IconName::SquarePen, Self::edit)))
                .item(item(copy, icon, |_, _, cx| cx.emit(PaneEvent::Copy)))
                .when(!pane.compact, |menu| {
                    menu.item(item("이동 (F6)", IconName::ArrowLeftRight, |_, _, cx| cx.emit(PaneEvent::Move)))
                })
                .separator()
                .when(count == 1, |menu| menu.item(item("이름 바꾸기 (F2)", IconName::Pencil, Self::rename)))
                .when(remote, |menu| menu.item(item("권한 변경", IconName::KeyRound, Self::change_mode)))
                .item(item("지우기 (F8)", IconName::Trash, Self::remove).danger())
                .separator()
        })
        .item(item("새 폴더 (F7)", IconName::FolderPlus, Self::create_dir))
        .item(item("새로 고침 (Ctrl+R)", IconName::RefreshCw, Self::refresh))
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let title = |name: &'static str, column: Column, cx: &mut Context<Self>| {
            let mark = match self.sort {
                (c, true) if c == column => " ↑",
                (c, false) if c == column => " ↓",
                _ => "",
            };
            div().id(name).cursor_pointer().child(format!("{name}{mark}")).on_click(cx.listener(move |this, _, _, cx| {
                this.sort = (column, if this.sort.0 == column { !this.sort.1 } else { true });
                let names: BTreeSet<_> = this.selection().into_iter().map(|r| r.name).collect();
                this.sort_rows();
                this.selected = (0..this.rows.len()).filter(|i| names.contains(&this.rows[*i].name)).collect();
                cx.notify();
            }))
        };
        h_flex()
            .flex_none()
            .px_2()
            .py_1()
            .gap_2()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .border_b_1()
            .border_color(cx.theme().border)
            .child(name_column().child(title("이름", Column::Name, cx)))
            .child(title("크기", Column::Size, cx).w_16().flex_none().text_right())
            .when(!self.compact, |h| h.child(time_column(title("바꾼 시각", Column::Modified, cx))))
    }
}

/// 너비가 모자라면 이름은 남기고 시각 칸부터 줄입니다.
fn name_column() -> Div {
    div().flex_1().flex_shrink_0().flex_basis(px(110.)).min_w(px(110.))
}

fn time_column<E: Styled>(column: E) -> E {
    column.w_32().flex_shrink(1.).min_w_0().overflow_hidden().whitespace_nowrap()
}

pub fn size_text(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000. && unit < UNITS.len() - 1 {
        value /= 1024.;
        unit += 1;
    }
    if unit == 0 { format!("{bytes} B") } else { format!("{value:.*} {}", if value < 10. { 1 } else { 0 }, UNITS[unit]) }
}

fn time_text(unix: u64) -> String {
    let time = i64::try_from(unix).ok().and_then(|s| jiff::Timestamp::from_second(s).ok());
    time.map(|t| t.to_zoned_datetime(jiff::tz::TimeZone::system()).strftime("%Y-%m-%d %H:%M").to_string()).unwrap_or_default()
}

impl Render for Pane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus.is_focused(window);
        let theme = cx.theme();
        let (muted, danger, ring) = (theme.muted_foreground, theme.danger, theme.ring);
        let on = self.fs.is_some();
        let tool = |name: &'static str, icon: IconName, tip: &'static str| Button::new(name).xsmall().ghost().icon(icon).tooltip(tip);
        let this = cx.entity();
        let count = self.rows.len();
        let me = cx.entity_id();
        let status = match (&self.busy, self.selected.len()) {
            (Some(busy), _) => format!("{busy}…"),
            (None, 0) => format!("{count}개"),
            (None, n) => {
                let size: u64 = self.selection().iter().filter(|r| !r.dir).map(|r| r.size).sum();
                let mode = self.selection().first().filter(|_| n == 1).and_then(|r| r.mode).map(|m| format!(" · {}", sftp::mode_text(m)));
                format!("{count}개 중 {n}개 선택 ({}){}", size_text(size), mode.unwrap_or_default())
            }
        };
        // SCP에서는 멈춘 파일을 이어서 전송할 수 없습니다.
        let scp = matches!(&self.fs, Some(Fs::Remote(sftp)) if sftp.is_scp());
        v_flex()
            .size_full()
            .min_w_0()
            .child(
                h_flex()
                    .flex_none()
                    .p_1()
                    .gap_0p5()
                    .child(tool("up", IconName::ArrowUp, "위 폴더 (Backspace)").on_click(cx.listener(|this, _, window, cx| this.up(window, cx))))
                    .child(tool("home", IconName::House, "사용자 폴더").on_click(cx.listener(|this, _, window, cx| {
                        this.dir = None;
                        if let Some(fs) = this.fs.clone() {
                            this.attach(fs, window, cx);
                        }
                    })))
                    .child(tool("refresh", IconName::RefreshCw, "새로 고침 (Ctrl+R)").on_click(cx.listener(|this, _, window, cx| this.refresh(window, cx))))
                    .child(tool("mkdir", IconName::FolderPlus, "새 폴더 (F7)").on_click(cx.listener(|this, _, window, cx| this.create_dir(window, cx))))
                    .child(div().flex_1().min_w_0().child(Input::new(&self.path).xsmall().disabled(!on))),
            )
            .child(self.header(cx))
            .children(self.error.clone().map(|e| div().flex_none().p_2().text_xs().text_color(danger).child(e)))
            .child(
                div()
                    .id("list")
                    .flex_1()
                    .min_h_0()
                    .track_focus(&self.focus)
                    .key_context("Files")
                    .on_action(cx.listener(|_, _: &SwitchPane, _, cx| cx.emit(PaneEvent::Switch)))
                    .on_key_down(cx.listener(Self::key))
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| window.focus(&this.focus, cx)))
                    .drag_over::<ExternalPaths>(move |s, _, _, _| s.bg(ring.opacity(0.12)))
                    .drag_over::<Dragged>(move |s, d, _, _| if d.from == me { s } else { s.bg(ring.opacity(0.12)) })
                    .on_drop(cx.listener(|_, paths: &ExternalPaths, _, cx| cx.emit(PaneEvent::DropFiles(paths.paths().to_vec()))))
                    .on_drop(cx.listener(|_, dragged: &Dragged, _, cx| {
                        if dragged.from != cx.entity_id() {
                            cx.emit(PaneEvent::DropRows(dragged.from));
                        }
                    }))
                    .child(
                        uniform_list("rows", count, move |range, _, cx| {
                            this.update(cx, |this, cx| range.map(|ix| this.row(ix, focused, cx)).collect::<Vec<_>>())
                        })
                        .track_scroll(&self.scroll)
                        .size_full(),
                    )
                    .context_menu({
                        let this = cx.entity();
                        move |menu, _, cx| Self::menu(&this, menu, cx)
                    }),
            )
            .child(
                h_flex()
                    .flex_none()
                    .px_2()
                    .py_1()
                    .gap_2()
                    .text_xs()
                    .text_color(muted)
                    .when(self.busy.is_some(), |s| s.child(Spinner::new().xsmall()))
                    .child(div().flex_1().min_w_0().truncate().child(status))
                    .when(scp, |s| s.child(div().flex_none().child("SCP로 연결"))),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{At, size_text};

    #[test]
    fn sizes() {
        let got = [0, 999, 1000, 1536, 20 << 20, 3 << 40].map(size_text);
        assert_eq!(got, ["0 B", "999 B", "1.0 KB", "1.5 KB", "20 MB", "3.0 TB"]);
    }

    #[cfg(windows)]
    #[test]
    fn local_parents_end_at_the_drive_list() {
        let at = |s: &str| At::Local(s.into());
        assert_eq!(at("C:\\Users").parent(), Some(at("C:\\")));
        assert_eq!(at("C:\\").parent(), Some(at("")));
        assert_eq!(at("").parent(), None);
    }
}
