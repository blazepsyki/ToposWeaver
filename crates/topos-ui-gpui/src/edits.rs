// SPDX-License-Identifier: MIT OR Apache-2.0

//! 서버의 파일을 이 컴퓨터의 편집기로 고칩니다. 받은 파일을 지켜보다가 편집기가 저장하면 서버에 올립니다.
//!
//! 받은 파일은 자료 폴더의 `edit\실행마다 다른 이름\번호`에 둡니다. `base`는 서버에 있는 내용이고 `file` 폴더에
//! 편집할 파일이 있습니다. 둘이 다르면 아직 올리지 못한 내용이 있는 것입니다.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime};

use gpui::{prelude::*, *};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::notification::Notification;
use gpui_component::{ActiveTheme as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName;
use topos_core::files::data_dir;
use topos_protocols::edit::{LIMIT, Saved};
use topos_protocols::sftp::{Entry, RemotePath, Sftp, local_name};
use topos_protocols::ssh::Client;

use crate::live::Server;
use crate::pane::{Fs, spawn};
use crate::store::{Store, store};
use crate::transfer::{Finished, renew};
use crate::{dialogs, workspace};

/// 편집기가 저장했는지 보는 간격입니다.
const TICK: Duration = Duration::from_secs(1);
const LOCK: &str = "lock";

type Stamp = (SystemTime, u64);

enum State {
    Opening,
    /// 저장한 적이 있으면 그 시각입니다.
    Open(Option<String>),
    Saving,
    /// 서버의 파일이 바뀌었거나(`Changed`) 없어져(`Missing`) 저장하지 않았습니다.
    Conflict(Saved),
    Failed(String),
}

struct Edit {
    id: u64,
    name: String,
    server: Server,
    sftp: Sftp,
    /// 새로 연결했으면 편집을 끝낼 때까지 갖고 있어야 합니다.
    client: Option<Client>,
    path: RemotePath,
    folder: PathBuf,
    file: PathBuf,
    /// 서버에 있는 내용입니다.
    base: Arc<Vec<u8>>,
    /// 마지막으로 처리한 파일과, 바로 전에 본 파일입니다.
    handled: Option<Stamp>,
    seen: Option<Stamp>,
    state: State,
}

impl Edit {
    /// 서버에 없는 내용이 있는지 봅니다. 파일이 없으면 올릴 것도 없습니다.
    fn unsent(&self) -> bool {
        !matches!(self.state, State::Opening) && unsent(&self.file, &self.base)
    }

    fn same(&self, server: &Server, path: &RemotePath) -> bool {
        let place = |s: &Server| (s.login.user.clone(), s.login.host.clone(), s.login.port, s.route.label());
        self.path == *path && place(&self.server) == place(server)
    }
}

fn unsent(file: &Path, base: &[u8]) -> bool {
    std::fs::read(file).is_ok_and(|now| now != base)
}

fn stamp(file: &Path) -> Option<Stamp> {
    let meta = std::fs::metadata(file).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

#[derive(Default)]
pub struct Edits {
    edits: Vec<Edit>,
    next: u64,
    tick: Option<Task<()>>,
}

fn root() -> PathBuf {
    data_dir().join("edit")
}

/// 이번 실행이 쓰는 폴더입니다. 잠가 두어 함께 켠 다른 앱이 지우지 않게 합니다.
fn home() -> Result<&'static Path, String> {
    static HOME: OnceLock<(PathBuf, std::fs::File)> = OnceLock::new();
    if let Some((home, _)) = HOME.get() {
        return Ok(home);
    }
    let name = format!("{}-{}", jiff::ZonedDateTime::now().strftime("%Y%m%d_%H%M%S"), std::process::id());
    let home = root().join(name);
    let create = || -> std::io::Result<std::fs::File> {
        std::fs::create_dir_all(&home)?;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(windows)]
        std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 0);
        options.open(home.join(LOCK))
    };
    let lock = create().map_err(|e| format!("{}: {e}", home.display()))?;
    Ok(&HOME.get_or_init(|| (home, lock)).0)
}

/// 지난 실행에서 남은 폴더를 정리합니다. 서버에 올리지 못한 파일이 있으면 남기고 알립니다.
pub fn clean() -> Option<Notification> {
    let kept = clean_in(&root());
    let text = format!("필요한 내용을 옮긴 뒤 아래 폴더를 지우십시오.\n{}", root().display());
    let title = format!("지난번에 서버에 올리지 못한 편집 파일이 {kept}개 있습니다");
    (kept > 0).then(|| Notification::warning(text).title(title).autohide(false))
}

fn clean_in(root: &Path) -> usize {
    let folders = |dir: &Path| {
        let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
        entries.map(|e| e.path()).filter(|path| path.is_dir()).collect::<Vec<_>>()
    };
    let mut kept = 0;
    for home in folders(root) {
        // 다른 앱이 쓰는 중이면 지워지지 않습니다.
        let lock = home.join(LOCK);
        if lock.exists() && std::fs::remove_file(&lock).is_err() {
            continue;
        }
        for folder in folders(&home) {
            // 다 받지 못한 파일은 `base`가 없습니다.
            let base = std::fs::read(folder.join("base")).ok();
            let files = std::fs::read_dir(folder.join("file")).into_iter().flatten().flatten();
            if base.is_some_and(|base| files.map(|e| e.path()).any(|file| unsent(&file, &base))) {
                kept += 1;
            } else {
                let _ = std::fs::remove_dir_all(&folder);
            }
        }
        // 비어 있을 때만 지워집니다.
        let _ = std::fs::remove_dir(&home);
    }
    let _ = std::fs::remove_dir(root);
    kept
}

/// 편집기로 `file`을 엽니다. 서버에서 받은 파일이 실행되지 않도록 연결된 프로그램으로 열지 않습니다.
fn launch(file: &Path, cx: &App) -> Result<(), String> {
    let notepad = || {
        let windows = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
        windows.join("System32").join("notepad.exe")
    };
    let editor = store(cx).prefs.editor.clone().unwrap_or_else(notepad);
    let mut command = std::process::Command::new(&editor);
    #[cfg(windows)]
    if editor.extension().is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat")) {
        // `code.cmd` 같은 실행용 파일이 콘솔 창을 띄우지 않게 합니다.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::os::windows::process::CommandExt::creation_flags(&mut command, CREATE_NO_WINDOW);
    }
    command.arg(file).spawn().map(drop).map_err(|e| format!("{}: {e}", editor.display()))
}

fn tell(title: String, detail: impl Into<SharedString>, cx: &mut App) {
    workspace::tell(Notification::error(detail).title(title), cx);
}

impl Edits {
    fn find(&mut self, id: u64) -> Option<&mut Edit> {
        self.edits.iter_mut().find(|e| e.id == id)
    }

    pub fn unsent(&self) -> usize {
        self.edits.iter().filter(|e| e.unsent()).count()
    }

    fn start(&mut self, server: Server, sftp: Sftp, entry: Entry, cx: &mut Context<Self>) -> Result<(), String> {
        if let Some(edit) = self.edits.iter().find(|e| e.same(&server, &entry.path)) {
            return if matches!(edit.state, State::Opening) { Ok(()) } else { launch(&edit.file, cx) };
        }
        let id = self.next;
        self.next += 1;
        let folder = home()?.join(id.to_string());
        let file = folder.join("file").join(local_name(&entry.name));
        let opened = spawn(cx, {
            let (sftp, path, folder, file) = (sftp.clone(), entry.path.clone(), folder.clone(), file.clone());
            async move {
                let base = sftp.read(&path).await?;
                let local = |e: std::io::Error| format!("{}: {e}", file.display());
                tokio::fs::create_dir_all(folder.join("file")).await.map_err(local)?;
                tokio::fs::write(&file, &base).await.map_err(local)?;
                tokio::fs::write(folder.join("base"), &base).await.map_err(local)?;
                Ok((base, stamp(&file)))
            }
        });
        self.edits.push(Edit {
            id,
            name: entry.name,
            server,
            sftp,
            client: None,
            path: entry.path,
            folder,
            file,
            base: Arc::default(),
            handled: None,
            seen: None,
            state: State::Opening,
        });
        cx.spawn(async move |this, cx| {
            let opened = opened.await;
            let _ = this.update(cx, |this, cx| {
                // 여는 동안 편집을 끝냈으면 남은 파일만 지웁니다.
                let Some(edit) = this.find(id) else { return };
                let result = opened.and_then(|(base, stamp)| {
                    (edit.base, edit.handled, edit.state) = (Arc::new(base), stamp, State::Open(None));
                    launch(&edit.file, cx)
                });
                if let Err(e) = result {
                    let name = edit.name.clone();
                    // 받지 못한 것은 목록에 남길 것이 없습니다. 편집기만 열지 못했으면 다시 열 수 있게 둡니다.
                    if matches!(edit.state, State::Opening) {
                        this.remove(id);
                    }
                    tell(format!("'{name}'을(를) 열지 못했습니다"), e, cx);
                }
                this.watch(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
        Ok(())
    }

    fn remove(&mut self, id: u64) {
        self.edits.retain(|edit| {
            if edit.id == id {
                // 편집기가 열어 둔 파일은 지워지지 않을 수 있습니다. 다음에 시작할 때 다시 지웁니다.
                let _ = std::fs::remove_dir_all(&edit.folder);
            }
            edit.id != id
        });
    }

    /// 앱을 끝낼 때 부릅니다. 서버에 올리지 못한 파일은 남깁니다.
    pub fn close(&mut self) {
        let sent: Vec<u64> = self.edits.iter().filter(|e| !e.unsent()).map(|e| e.id).collect();
        for id in sent {
            self.remove(id);
        }
    }

    /// 편집하는 파일이 있는 동안 편집기가 저장했는지 봅니다.
    fn watch(&mut self, cx: &mut Context<Self>) {
        self.tick.get_or_insert_with(|| {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(TICK).await;
                    let more = this.update(cx, |this, cx| {
                        for id in this.saved_by_editor() {
                            this.save(id, false, cx);
                        }
                        if this.edits.is_empty() {
                            this.tick = None;
                        }
                        !this.edits.is_empty()
                    });
                    if !more.unwrap_or(false) {
                        break;
                    }
                }
            })
        });
    }

    /// 편집기가 저장한 뒤 올리지 않은 것입니다. 쓰는 도중에 올리지 않도록 두 번 이어서 같은 때만 고릅니다.
    fn saved_by_editor(&mut self) -> Vec<u64> {
        let mut saved = Vec::new();
        for edit in &mut self.edits {
            if matches!(edit.state, State::Opening | State::Saving) {
                continue;
            }
            // 이름을 바꿔 가며 저장하는 편집기는 파일이 잠깐 없어집니다.
            let now = stamp(&edit.file);
            if now.is_some() && now != edit.handled && now == edit.seen {
                saved.push(edit.id);
            }
            edit.seen = now;
        }
        saved
    }

    /// 편집한 내용을 서버에 올립니다. `force`이면 서버의 내용과 비교하지 않습니다.
    fn save(&mut self, id: u64, force: bool, cx: &mut Context<Self>) {
        let keys = (store(cx).trust.clone(), store(cx).prompts.clone());
        let Some(edit) = self.find(id) else { return };
        if matches!(edit.state, State::Opening | State::Saving) {
            return;
        }
        let before = match &edit.state {
            State::Open(time) => time.clone(),
            _ => None,
        };
        edit.handled = stamp(&edit.file);
        edit.state = State::Saving;
        let (server, sftp, path, base) = (edit.server.clone(), edit.sftp.clone(), edit.path.clone(), edit.base.clone());
        let (file, kept) = (edit.file.clone(), edit.folder.join("base"));
        let done = spawn(cx, async move {
            let data = tokio::fs::read(&file).await.map_err(|e| format!("{}: {e}", file.display()))?;
            if data == *base && !force {
                return Ok((None, data, None));
            }
            if data.len() as u64 > LIMIT {
                return Err("20 MB보다 커져서 올릴 수 없습니다.".to_owned());
            }
            let new = renew(server, &sftp, keys).await?;
            let sftp = new.as_ref().map_or(&sftp, |(_, sftp)| sftp);
            let saved = sftp.save(&path, (!force).then_some(&base[..]), &data).await;
            if let Ok(Saved::Done) = saved {
                // 올렸다는 기록일 뿐이므로 실패해도 저장은 끝난 것입니다.
                let _ = tokio::fs::write(&kept, &data).await;
            }
            // 저장하지 못했어도 새로 연결한 것은 다음에 씁니다.
            Ok((Some(saved), data, new))
        });
        cx.spawn(async move |this, cx| {
            let result = done.await;
            let _ = this.update(cx, |this, cx| this.finish(id, before, result, cx));
        })
        .detach();
        cx.notify();
    }

    fn finish(&mut self, id: u64, before: Option<String>, result: Result<Outcome, String>, cx: &mut Context<Self>) {
        let Some(edit) = self.find(id) else { return };
        let saved = match result {
            Ok((saved, data, new)) => {
                if let Some((client, sftp)) = new {
                    (edit.client, edit.sftp) = (Some(client), sftp);
                }
                if matches!(saved, Some(Ok(Saved::Done))) {
                    edit.base = Arc::new(data);
                }
                saved
            }
            Err(e) => Some(Err(e)),
        };
        let name = edit.name.clone();
        edit.state = match saved {
            // 내용이 같으면 올리지 않습니다.
            None => State::Open(before),
            Some(Ok(Saved::Done)) => {
                store(cx).transfers.clone().update(cx, |_, cx| cx.emit(Finished));
                State::Open(Some(jiff::ZonedDateTime::now().strftime("%H:%M:%S").to_string()))
            }
            Some(Ok(conflict)) => {
                cx.defer(move |cx| ask_conflict(id, name, conflict, cx));
                State::Conflict(conflict)
            }
            Some(Err(e)) => {
                tell(format!("'{name}'을(를) 서버에 저장하지 못했습니다"), e.clone(), cx);
                State::Failed(e)
            }
        };
        cx.notify();
    }

    /// 편집을 끝내고 받은 파일을 지웁니다. 올리지 못한 내용이 있으면 먼저 묻습니다.
    fn request_close(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.find(id) else { return };
        if !edit.unsent() {
            self.remove(id);
            return cx.notify();
        }
        let title = format!("'{}'의 편집을 끝내겠습니까?", edit.name);
        let this = cx.weak_entity();
        dialogs::confirm(title, "서버에 올리지 않은 내용을 지웁니다. 되돌릴 수 없습니다.", "지우고 끝내기", true, window, cx, move |_, cx| {
            let _ = this.update(cx, |this, cx| {
                this.remove(id);
                cx.notify();
            });
        });
    }
}

/// 저장한 결과, 올린 내용, 새로 연결했으면 그 연결입니다. 내용이 같아 저장하지 않았으면 결과가 없습니다.
type Outcome = (Option<Result<Saved, String>>, Vec<u8>, Option<(Client, Sftp)>);

fn ask_conflict(id: u64, name: String, conflict: Saved, cx: &mut App) {
    let edits = store(cx).edits.clone();
    let (title, detail, ok, danger) = match conflict {
        Saved::Missing => (
            format!("서버에서 '{name}'이(가) 없어졌습니다"),
            "편집한 내용을 새 파일로 저장하겠습니까?",
            "새로 만들기",
            false,
        ),
        _ => (
            format!("서버의 '{name}'이(가) 바뀌었습니다"),
            "편집을 시작한 뒤 서버의 파일이 바뀌어 저장하지 않았습니다. 덮어쓰면 서버에서 바뀐 내용이 없어집니다. \
             서버의 내용을 보려면 취소한 뒤 편집을 끝내고 다시 여십시오.",
            "덮어쓰기",
            true,
        ),
    };
    workspace::with_workspace(cx, |_, window, cx| {
        // 이미 묻는 중에 편집기가 또 저장했을 수 있습니다. 편집 목록에서도 고를 수 있습니다.
        if window.has_active_dialog(cx) {
            let note = Notification::warning("원격 파일 패널의 편집 목록에서 어떻게 할지 고르십시오.").title(title);
            return window.push_notification(note, cx);
        }
        dialogs::confirm(title, detail, ok, danger, window, cx, move |_, cx| {
            edits.update(cx, |edits, cx| edits.save(id, true, cx));
        });
    });
}

/// 서버의 파일을 편집기로 엽니다.
pub fn open(server: Server, fs: &Fs, entry: Entry, window: &mut Window, cx: &mut App) {
    let Fs::Remote(sftp) = fs.clone() else { return };
    let edits = store(cx).edits.clone();
    if let Err(e) = edits.update(cx, |edits, cx| edits.start(server, sftp, entry, cx)) {
        window.push_notification(Notification::error(e).title("파일을 열지 못했습니다"), cx);
    }
}

/// 편집하는 파일의 목록입니다. 없으면 아무것도 그리지 않습니다.
pub fn list(cx: &App) -> Option<impl IntoElement + use<>> {
    let entity = cx.global::<Store>().edits.clone();
    let edits = &entity.read(cx).edits;
    if edits.is_empty() {
        return None;
    }
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let rows = edits.iter().map(|edit| {
        let id = edit.id;
        let (detail, tint) = match &edit.state {
            State::Opening => ("여는 중".to_owned(), muted),
            State::Open(None) => ("편집기에서 저장하면 서버에 올립니다".into(), muted),
            State::Open(Some(time)) => (format!("서버에 저장함 · {time}"), theme.success),
            State::Saving => ("서버에 저장하는 중".into(), muted),
            State::Conflict(Saved::Missing) => ("저장하지 않음: 서버에서 파일이 없어졌습니다".into(), theme.warning),
            State::Conflict(_) => ("저장하지 않음: 서버의 파일이 바뀌었습니다".into(), theme.warning),
            State::Failed(e) => (format!("저장하지 못함: {e}"), theme.danger),
        };
        let again = match &edit.state {
            State::Conflict(Saved::Missing) => Some(("새로 만들기", true)),
            State::Conflict(_) => Some(("덮어쓰기", true)),
            State::Failed(_) => Some(("다시 저장", false)),
            _ => None,
        };
        let (reopen, close, save) = (edit.file.clone(), entity.clone(), entity.clone());
        v_flex()
            .px_2()
            .py_1()
            .gap_0p5()
            .child(
                h_flex()
                    .gap_2()
                    .text_xs()
                    .child(Icon::new(IconName::Pencil).xsmall().text_color(muted))
                    .child(div().flex_1().min_w_0().truncate().child(format!("{} · {}", edit.name, edit.server.name)))
                    .when(!matches!(edit.state, State::Opening), |row| {
                        row.child(
                            Button::new(("edit-open", id))
                                .xsmall()
                                .ghost()
                                .icon(IconName::ExternalLink)
                                .tooltip("편집기 다시 열기")
                                .on_click(move |_, window, cx| {
                                    if let Err(e) = launch(&reopen, cx) {
                                        window.push_notification(Notification::error(e).title("편집기를 열지 못했습니다"), cx);
                                    }
                                }),
                        )
                    })
                    .child(
                        Button::new(("edit-close", id)).xsmall().ghost().icon(IconName::X).tooltip("편집 끝내기").on_click(
                            move |_, window, cx| close.update(cx, |edits, cx| edits.request_close(id, window, cx)),
                        ),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .text_xs()
                    .child(div().flex_1().min_w_0().text_color(tint).child(detail))
                    .children(again.map(|(label, force)| {
                        Button::new(("edit-save", id))
                            .xsmall()
                            .outline()
                            .label(label)
                            .on_click(move |_, _, cx| save.update(cx, |edits, cx| edits.save(id, force, cx)))
                    })),
            )
    });
    Some(
        v_flex()
            .flex_none()
            .max_h(px(190.))
            .border_t_1()
            .border_color(theme.border)
            .child(div().px_2().py_1().text_xs().text_color(muted).child("편집 중"))
            .child(v_flex().id("edits").flex_1().min_h_0().overflow_y_scroll().children(rows.collect::<Vec<_>>())),
    )
}

#[cfg(test)]
mod tests {
    use super::{LOCK, clean_in};

    #[test]
    fn only_unsent_files_survive_the_next_start() {
        let root = std::env::temp_dir().join(format!("topos-edits-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let put = |home: &str, n: u32, base: Option<&str>, file: &str| {
            let folder = root.join(home).join(n.to_string());
            std::fs::create_dir_all(folder.join("file")).unwrap();
            std::fs::write(folder.join("file/a.conf"), file).unwrap();
            if let Some(base) = base {
                std::fs::write(folder.join("base"), base).unwrap();
            }
            folder
        };
        let sent = put("old", 0, Some("a"), "a");
        let unsent = put("old", 1, Some("a"), "b");
        let cut = put("old", 2, None, "b");
        let clean = put("clean", 0, Some("a"), "a");
        std::fs::write(root.join("old").join(LOCK), "").unwrap();
        assert_eq!(clean_in(&root), 1);
        assert_eq!([&sent, &unsent, &cut, &clean].map(|f| f.exists()), [false, true, false, false]);
        assert!(!root.join("clean").exists() && !root.join("old").join(LOCK).exists());

        // 지금 쓰는 폴더는 건드리지 않습니다.
        #[cfg(windows)]
        {
            let used = put("used", 0, Some("a"), "a");
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 0);
            let lock = options.open(root.join("used").join(LOCK)).unwrap();
            assert_eq!(clean_in(&root), 1);
            assert!(used.exists());
            drop(lock);
        }
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(clean_in(&root), 0);
    }
}
