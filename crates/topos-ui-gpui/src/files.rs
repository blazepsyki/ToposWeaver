// SPDX-License-Identifier: MIT OR Apache-2.0

//! 터미널 옆에 두는 원격 파일 패널입니다. 마지막으로 쓴 SSH 세션의 연결을 함께 씁니다.

use std::collections::HashMap;
use std::time::Instant;

use gpui::{prelude::*, *};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName;
use topos_core::profile::Protocol;
use topos_protocols::sftp::Sftp;

use crate::live::{self, Place, Server};
use crate::pane::{At, Fs, Pane, PaneEvent, spawn};
use crate::store::{Store, store};
use crate::transfer::{self, Finished, Work};
use crate::{edits, files_tab, paint};

struct View {
    pane: Entity<Pane>,
    /// 이 연결로 목록을 열었습니다. 다시 연결하면 값이 달라집니다.
    since: Instant,
    error: Option<String>,
    _open: Task<()>,
    _sub: Subscription,
}

pub struct Files {
    /// 세션마다 보던 폴더를 기억합니다.
    views: HashMap<u64, View>,
    _subs: Vec<Subscription>,
}

impl Files {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (transfers, edits) = (store(cx).transfers.clone(), store(cx).edits.clone());
        let subs = vec![
            cx.observe_global::<Store>(|_, cx| cx.notify()),
            cx.observe(&edits, |_, _, cx| cx.notify()),
            cx.observe(&transfers, |_, _, cx| cx.notify()),
            cx.subscribe_in(&transfers, window, |this, _, _: &Finished, window, cx| {
                if let Some(view) = store(cx).active.and_then(|id| this.views.get(&id)) {
                    view.pane.clone().update(cx, |pane, cx| pane.refresh(window, cx));
                }
            }),
        ];
        Self { views: HashMap::new(), _subs: subs }
    }

    /// 새로 연결한 세션이면 파일 목록을 엽니다.
    fn open(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.views.retain(|id, _| store(cx).live(*id).is_some());
        let Some(live) = store(cx).live(id) else { return };
        let (since, Some(client)) = (live.read(cx).since, live.read(cx).ssh.clone()) else { return };
        if self.views.get(&id).is_some_and(|v| v.since == since) {
            return;
        }
        let pane = match self.views.remove(&id) {
            Some(view) => view.pane,
            None => cx.new(|cx| Pane::new(true, window, cx)),
        };
        let sub = cx.subscribe_in(&pane, window, |this, _, event: &PaneEvent, window, cx| match event {
            PaneEvent::Copy => this.download(window, cx),
            PaneEvent::DropFiles(paths) => this.upload(paths.clone(), window, cx),
            PaneEvent::Edit(entry) => {
                let Some((server, pane)) = this.pane(cx) else { return };
                if let Some(fs) = pane.read(cx).fs().cloned() {
                    edits::open(server, &fs, entry.clone(), window, cx);
                }
            }
            PaneEvent::Move | PaneEvent::Switch | PaneEvent::DropRows(_) => {}
        });
        let opened = spawn(cx, async move { Sftp::open(&client).await });
        let open = cx.spawn_in(window, async move |this, cx| {
            let sftp = opened.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(view) = this.views.get_mut(&id) else { return };
                match sftp {
                    Ok(sftp) => view.pane.update(cx, |pane, cx| pane.attach(Fs::Remote(sftp), window, cx)),
                    Err(e) => view.error = Some(e),
                }
                cx.notify();
            });
        });
        self.views.insert(id, View { pane, since, error: None, _open: open, _sub: sub });
        cx.notify();
    }

    fn pane(&self, cx: &App) -> Option<(Server, Entity<Pane>)> {
        let id = store(cx).active?;
        Some((live::live_server(id, cx)?, self.views.get(&id)?.pane.clone()))
    }

    fn upload(&mut self, paths: Vec<std::path::PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let Some((server, pane)) = self.pane(cx) else { return };
        let pane = pane.read(cx);
        if let (Some(fs), Some(At::Remote(to))) = (pane.fs().cloned(), pane.dir().cloned()) {
            transfer::request(server, &fs, Work::Upload { items: paths, to }, false, window, cx);
        }
    }

    fn choose_upload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("보낼 파일 선택".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = chosen.await {
                let _ = this.update_in(cx, |this, window, cx| this.upload(paths, window, cx));
            }
        })
        .detach();
    }

    fn download(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((server, pane)) = self.pane(cx) else { return };
        let (fs, rows) = (pane.read(cx).fs().cloned(), pane.read(cx).selection());
        let Some(fs) = fs.filter(|_| !rows.is_empty()) else { return };
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("받을 폴더 선택".into()),
        });
        cx.spawn_in(window, async move |_, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else { return };
            let Some(to) = paths.into_iter().next() else { return };
            let Some(work) = Work::new(rows, &At::Local(to)) else { return };
            let _ = cx.update(|window, cx| transfer::request(server, &fs, work, false, window, cx));
        })
        .detach();
    }
}

impl Render for Files {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let live = store(cx).active.and_then(|id| store(cx).live(id)).cloned();
        let page = v_flex().size_full().bg(cx.theme().sidebar);
        // 터미널을 닫아도 편집과 전송은 이어지므로 목록을 늘 보여 줍니다.
        let lists = (edits::list(cx), transfer::list(cx));
        let finish = move |page: Div| page.children(lists.0).children(lists.1);
        let hint = |text: &'static str| div().flex_1().min_h_0().p_3().text_sm().text_color(muted).child(text);
        let title = div().text_sm().child("원격 파일");
        let Some(live) = live.filter(|l| l.read(cx).protocol() == Protocol::Ssh) else {
            return finish(page.child(h_flex().p_3().pb_0().child(title)).child(hint("SSH 세션을 고르면 서버의 파일을 보여 줍니다.")));
        };
        let live = live.read(cx);
        let (id, since) = (live.id, live.since);
        let head = h_flex()
            .flex_none()
            .px_3()
            .pt_2()
            .gap_2()
            .child(title)
            .child(paint::status_dot(live, cx))
            .child(div().flex_1().min_w_0().truncate().text_xs().text_color(muted).child(live.name.clone()));
        if live.ssh.is_none() {
            return finish(page.child(head).child(hint("연결되면 서버의 파일을 보여 줍니다.")));
        }
        let Some(view) = self.views.get(&id).filter(|v| v.since == since) else {
            cx.defer_in(window, move |this, window, cx| this.open(id, window, cx));
            return finish(page.child(head).child(div().flex_1()));
        };
        if let Some(e) = &view.error {
            let error = div().flex_1().min_h_0().p_3().text_sm().text_color(cx.theme().danger).child(e.clone());
            return finish(page.child(head).child(error));
        }
        let pane = view.pane.clone();
        let chosen = !pane.read(cx).selection().is_empty();
        let tool = |name: &'static str, icon, tip: &'static str| Button::new(name).xsmall().ghost().icon(icon).tooltip(tip);
        use gpui_component::Disableable as _;
        finish(page.child(
            head.child(tool("upload", IconName::Upload, "파일 보내기 (탐색기에서 끌어다 놓아도 됩니다)").on_click(
                cx.listener(|this, _, window, cx| this.choose_upload(window, cx)),
            ))
            .child(
                tool("download", IconName::Download, "고른 항목 받기 (F5)")
                    .disabled(!chosen)
                    .on_click(cx.listener(|this, _, window, cx| this.download(window, cx))),
            )
            .child(tool("delete", IconName::Trash, "고른 항목 지우기 (Delete)").disabled(!chosen).on_click({
                let pane = pane.clone();
                move |_, window, cx| pane.update(cx, |pane, cx| pane.remove(window, cx))
            }))
            .child(tool("open-tab", IconName::ArrowLeftRight, "두 칸 전송 탭 열기").on_click(move |_, window, cx| {
                files_tab::open(Place::Live(id), window, cx)
            })),
        )
        .child(div().flex_1().min_h_0().child(pane)))
    }
}
