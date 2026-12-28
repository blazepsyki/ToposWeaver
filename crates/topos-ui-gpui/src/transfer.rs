// SPDX-License-Identifier: MIT OR Apache-2.0

//! 파일 전송 목록입니다. 원격 파일 패널과 전송 탭이 함께 씁니다.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

use gpui::{prelude::*, *};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::notification::Notification;
use gpui_component::progress::Progress as Bar;
use gpui_component::{ActiveTheme as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName;
use topos_protocols::sftp::{CANCELLED, Entry, Progress, RemotePath, Sftp, local_name};
use topos_protocols::ssh::Client;
use topos_protocols::ssh_auth::Prompts;
use topos_protocols::trust::Trust;

use crate::live::Server;
use crate::pane::{At, Fs, Row, size_text, spawn};
use crate::store::store;

const TICK: Duration = Duration::from_millis(500);

/// 목록 하나에서 다른 쪽으로 옮길 내용입니다.
#[derive(Clone)]
pub enum Work {
    Upload { items: Vec<PathBuf>, to: RemotePath },
    Download { items: Vec<Entry>, to: PathBuf },
}

impl Work {
    /// 고른 항목을 `to` 폴더로 보내는 작업을 만듭니다. 같은 쪽끼리는 만들지 않습니다.
    pub fn new(rows: Vec<Row>, to: &At) -> Option<Self> {
        match to {
            At::Remote(to) => {
                let items: Vec<_> = rows.into_iter().filter_map(|r| if let At::Local(p) = r.at { Some(p) } else { None }).collect();
                (!items.is_empty()).then(|| Self::Upload { items, to: to.clone() })
            }
            At::Local(to) => {
                let items: Vec<_> = rows.iter().filter_map(Row::entry).collect();
                (!items.is_empty() && !to.as_os_str().is_empty()).then(|| Self::Download { items, to: to.clone() })
            }
        }
    }

    fn names(&self) -> Vec<String> {
        match self {
            Self::Upload { items, .. } => {
                items.iter().map(|p| p.file_name().unwrap_or_default().to_string_lossy().into_owned()).collect()
            }
            Self::Download { items, .. } => items.iter().map(|e| local_name(&e.name)).collect(),
        }
    }

    /// 받는 쪽에 이미 있는 이름입니다.
    async fn conflicts(self, sftp: Sftp) -> Result<HashSet<String>, String> {
        let names = self.names();
        match self {
            Self::Upload { to, .. } => {
                let there: HashSet<String> = sftp.list(&to).await?.into_iter().map(|e| e.name).collect();
                Ok(names.into_iter().filter(|n| there.contains(n)).collect())
            }
            Self::Download { to, .. } => Ok(names.into_iter().filter(|n| to.join(n).symlink_metadata().is_ok()).collect()),
        }
    }

    fn without(self, skip: &HashSet<String>) -> Self {
        let names = self.names();
        let mut keep = names.iter().map(|n| !skip.contains(n));
        let mut keep = || keep.next().unwrap_or(true);
        match self {
            Self::Upload { mut items, to } => {
                items.retain(|_| keep());
                Self::Upload { items, to }
            }
            Self::Download { mut items, to } => {
                items.retain(|_| keep());
                Self::Download { items, to }
            }
        }
    }

    async fn run(self, sftp: Sftp, progress: Arc<Progress>, remove_source: bool) -> Result<(), String> {
        // 이어서 전송할 때는 전에 마친 항목을 건너뜁니다.
        let finished = progress.items_done();
        // 옮기지 않은 것이 있으면 원본을 지우지 않습니다.
        let complete = |before: usize| progress.skipped().len() == before;
        match self {
            Self::Upload { items, to } => {
                for item in items.into_iter().skip(finished) {
                    let before = progress.skipped().len();
                    sftp.upload(&item, &to, &progress).await?;
                    if remove_source && complete(before) {
                        let done = tokio::task::spawn_blocking(move || crate::local_files::recycle(vec![item])).await;
                        done.map_err(|e| e.to_string())??;
                    }
                    progress.item_done();
                }
            }
            Self::Download { items, to } => {
                for item in items.into_iter().skip(finished) {
                    let before = progress.skipped().len();
                    sftp.download(&item, &to, &progress).await?;
                    if remove_source && complete(before) {
                        sftp.remove(&item).await?;
                    }
                    progress.item_done();
                }
            }
        }
        Ok(())
    }
}

/// 연결이 끊겼으면 새로 연결합니다. 쓸 수 있으면 `None`입니다.
pub async fn renew(server: Server, sftp: &Sftp, (trust, prompts): (Trust, Prompts)) -> Result<Option<(Client, Sftp)>, String> {
    if sftp.is_alive().await {
        return Ok(None);
    }
    let client = Client::connect(server.login, server.route, trust, prompts).await?;
    let sftp = Sftp::open(&client).await?;
    Ok(Some((client, sftp)))
}

enum Status {
    Running,
    Done,
    Cancelled,
    Failed(String),
}

struct Job {
    id: u64,
    title: String,
    task: Transfer,
    progress: Arc<Progress>,
    status: Status,
    /// 초당 바이트이며 최근 값에 무게를 둡니다.
    speed: f64,
    seen: u64,
}

/// 멈춘 뒤에 이어 갈 수 있도록 남겨 두는 내용입니다.
#[derive(Clone)]
struct Transfer {
    server: Server,
    sftp: Sftp,
    work: Work,
    /// 다 옮긴 뒤 원본을 지웁니다.
    remove_source: bool,
}

#[derive(Default)]
pub struct Transfers {
    jobs: Vec<Job>,
    next: u64,
    tick: Option<Task<()>>,
}

impl Job {
    fn upload(&self) -> bool {
        matches!(self.task.work, Work::Upload { .. })
    }

    /// 이어서 전송할 수 있는 상태입니다.
    fn stopped(&self) -> bool {
        matches!(self.status, Status::Cancelled | Status::Failed(_))
    }
}

/// 전송 하나가 끝났습니다. 목록을 새로 읽을 때입니다.
pub struct Finished;

impl EventEmitter<Finished> for Transfers {}

impl Transfers {
    pub fn running(&self) -> usize {
        self.jobs.iter().filter(|j| matches!(j.status, Status::Running)).count()
    }

    pub fn is_empty(&self) -> bool {
        self.jobs.is_empty()
    }

    fn start(&mut self, task: Transfer, cx: &mut Context<Self>) {
        let names = task.work.names();
        let Some(first) = names.first() else { return };
        let what = if names.len() == 1 { first.clone() } else { format!("{first} 외 {}개", names.len() - 1) };
        let id = self.next;
        self.next += 1;
        self.jobs.push(Job {
            id,
            title: format!("{what} · {}", task.server.name),
            task,
            progress: Arc::default(),
            status: Status::Running,
            speed: 0.,
            seen: 0,
        });
        self.run(id, None, cx);
    }

    /// 멈춘 전송을 이어 갑니다. 연결이 끊겼으면 새로 연결합니다.
    fn resume(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(job) = self.jobs.iter_mut().find(|j| j.id == id && j.stopped()) else { return };
        job.progress = Arc::new(job.progress.again());
        job.status = Status::Running;
        (job.speed, job.seen) = (0., 0);
        let keys = (store(cx).trust.clone(), store(cx).prompts.clone());
        self.run(id, Some(keys), cx);
    }

    /// 이어 가지 않을 전송을 목록에서 뺍니다. 받다가 만 임시 파일도 지웁니다.
    fn forget(&mut self, gone: impl Fn(&Job) -> bool) {
        self.jobs.retain(|job| {
            let gone = !matches!(job.status, Status::Running) && gone(job);
            if gone {
                job.progress.discard();
            }
            !gone
        });
    }

    fn run(&mut self, id: u64, again: Option<(Trust, Prompts)>, cx: &mut Context<Self>) {
        let Some(job) = self.jobs.iter().find(|j| j.id == id) else { return };
        let (Transfer { server, sftp, work, remove_source }, progress) = (job.task.clone(), job.progress.clone());
        let done = spawn(cx, async move {
            let mut sftp = sftp;
            // 새로 연결했으면 전송이 끝날 때까지 갖고 있어야 합니다.
            let mut _client = None;
            if let Some(keys) = again
                && let Some((client, new)) = progress.run(renew(server, &sftp, keys)).await?
            {
                (_client, sftp) = (Some(client), new);
            }
            work.run(sftp, progress, remove_source).await
        });
        cx.spawn(async move |this, cx| {
            let result = done.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(job) = this.jobs.iter_mut().find(|j| j.id == id) {
                    job.status = match result {
                        Ok(()) => Status::Done,
                        Err(e) if e == CANCELLED => Status::Cancelled,
                        Err(e) => Status::Failed(e),
                    };
                }
                cx.emit(Finished);
                cx.notify();
            });
        })
        .detach();
        self.tick.get_or_insert_with(|| {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(TICK).await;
                    let more = this.update(cx, |this, cx| {
                        for job in this.jobs.iter_mut().filter(|j| matches!(j.status, Status::Running)) {
                            let done = job.progress.moved.load(Relaxed);
                            let now = done.saturating_sub(job.seen) as f64 / TICK.as_secs_f64();
                            job.speed = if job.speed == 0. { now } else { job.speed * 0.7 + now * 0.3 };
                            job.seen = done;
                        }
                        cx.notify();
                        let more = this.running() > 0;
                        if !more {
                            this.tick = None;
                        }
                        more
                    });
                    if !more.unwrap_or(false) {
                        break;
                    }
                }
            })
        });
        cx.notify();
    }
}

/// 겹치는 이름이 있으면 어떻게 할지 묻고 전송을 시작합니다.
pub fn request(server: Server, fs: &Fs, work: Work, remove_source: bool, window: &mut Window, cx: &mut App) {
    let Fs::Remote(sftp) = fs.clone() else { return };
    let found = spawn(cx, work.clone().conflicts(sftp.clone()));
    let task = Transfer { server, sftp, work, remove_source };
    window
        .spawn(cx, async move |cx| {
            let found = found.await;
            let _ = cx.update(|window, cx| match found {
                Ok(names) if names.is_empty() => begin(task, cx),
                Ok(names) => ask_overwrite(names, task, window, cx),
                Err(e) => window.push_notification(Notification::error(e).title("전송하지 못했습니다"), cx),
            });
        })
        .detach();
}

fn begin(task: Transfer, cx: &mut App) {
    let transfers = store(cx).transfers.clone();
    transfers.update(cx, |t, cx| t.start(task, cx));
}

fn ask_overwrite(names: HashSet<String>, task: Transfer, window: &mut Window, cx: &mut App) {
    let mut sorted: Vec<_> = names.iter().cloned().collect();
    sorted.sort();
    window.open_dialog(cx, move |dialog, _, cx| {
        let go = |skip: HashSet<String>| {
            let task = task.clone();
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                window.close_dialog(cx);
                let work = task.work.clone().without(&skip);
                begin(Transfer { work, ..task.clone() }, cx);
            }
        };
        let rest = names.len() < task.work.names().len();
        dialog.w(px(460.)).title(format!("같은 이름이 {}개 있습니다", names.len())).child(
            v_flex()
                .gap_3()
                .child(div().text_sm().child("파일은 덮어쓰고, 폴더는 안의 내용을 합칩니다."))
                .child(
                    v_flex()
                        .id("names")
                        .max_h(px(160.))
                        .overflow_y_scroll()
                        .p_2()
                        .rounded(cx.theme().radius)
                        .bg(cx.theme().muted)
                        .text_xs()
                        .children(sorted.clone()),
                )
                .child(
                    h_flex()
                        .justify_end()
                        .gap_2()
                        .child(Button::new("cancel").ghost().label("취소").on_click(|_, window, cx| window.close_dialog(cx)))
                        .when(rest, |row| {
                            row.child(Button::new("skip").label("겹치는 것은 빼고 전송").on_click(go(names.clone())))
                        })
                        .child(Button::new("overwrite").danger().label("덮어쓰기").on_click(go(HashSet::new()))),
                ),
        )
    });
}

/// 전송 목록입니다. 전송한 적이 없으면 아무것도 그리지 않습니다.
pub fn list(cx: &App) -> Option<impl IntoElement + use<>> {
    let transfers = store(cx).transfers.clone();
    let t = transfers.read(cx);
    if t.is_empty() {
        return None;
    }
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let clear = transfers.clone();
    let jobs = t.jobs.iter().rev().map(|job| {
        let (id, entity, resume) = (job.id, transfers.clone(), transfers.clone());
        let (done, total) = (job.progress.done.load(Relaxed), job.progress.total.load(Relaxed));
        let counted = job.progress.counted.load(Relaxed);
        let running = matches!(job.status, Status::Running);
        let (detail, tint) = match &job.status {
            Status::Running if !counted => ("준비하는 중".to_owned(), muted),
            Status::Running => (format!("{} / {} · {}/s", size_text(done), size_text(total), size_text(job.speed as u64)), muted),
            Status::Done => (format!("마침 · {}", size_text(done)), theme.success),
            Status::Cancelled if job.upload() => ("취소함 · 서버에 일부만 보낸 파일이 남을 수 있습니다".into(), muted),
            Status::Cancelled => ("취소함".into(), muted),
            Status::Failed(e) => (format!("실패: {e}"), theme.danger),
        };
        let skipped = job.progress.skipped().len();
        let percent = if total == 0 { 0. } else { done as f32 / total as f32 * 100. };
        v_flex()
            .px_2()
            .py_1()
            .gap_0p5()
            .child(
                h_flex()
                    .gap_2()
                    .text_xs()
                    .child(Icon::new(if job.upload() { IconName::Upload } else { IconName::Download }).xsmall().text_color(muted))
                    .child(div().flex_1().min_w_0().truncate().child(job.title.clone()))
                    .child(
                        Button::new(("job", id))
                            .xsmall()
                            .ghost()
                            .icon(IconName::X)
                            .tooltip(if running { "취소" } else { "목록에서 빼기" })
                            .on_click(move |_, _, cx| {
                                entity.update(cx, |t, cx| {
                                    match t.jobs.iter().find(|j| j.id == id) {
                                        Some(job) if matches!(job.status, Status::Running) => job.progress.cancel(),
                                        _ => t.forget(|j| j.id == id),
                                    }
                                    cx.notify();
                                })
                            }),
                    ),
            )
            .when(running, |v| v.child(Bar::new(("bar", id)).value(percent).xsmall()))
            .when(running && counted, |v| {
                v.child(div().text_xs().truncate().text_color(muted).child(job.progress.current()))
            })
            .child(
                h_flex().gap_2().text_xs().child(div().flex_1().min_w_0().text_color(tint).child(detail)).when(job.stopped(), |row| {
                    row.child(
                        Button::new(("resume", id))
                            .xsmall()
                            .outline()
                            .label("이어서 전송")
                            .on_click(move |_, _, cx| resume.update(cx, |t, cx| t.resume(id, cx))),
                    )
                }),
            )
            .when(skipped > 0, |v| {
                v.child(div().text_xs().text_color(theme.warning).child(format!("폴더를 가리키는 링크 {skipped}개는 옮기지 않았습니다.")))
            })
    });
    Some(
        v_flex()
            .flex_none()
            .max_h(px(190.))
            .border_t_1()
            .border_color(theme.border)
            .child(
                h_flex().px_2().py_1().text_xs().text_color(muted).child(div().flex_1().child("전송")).child(
                    Button::new("clear").xsmall().ghost().label("끝난 항목 지우기").on_click(move |_, _, cx| {
                        clear.update(cx, |t, cx| {
                            t.forget(|_| true);
                            cx.notify();
                        })
                    }),
                ),
            )
            .child(v_flex().id("jobs").flex_1().min_h_0().overflow_y_scroll().children(jobs.collect::<Vec<_>>())),
    )
}
