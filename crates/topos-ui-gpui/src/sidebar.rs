// SPDX-License-Identifier: MIT OR Apache-2.0

//! 저장한 세션 목록입니다. 폴더로 묶고 이름, 주소, 태그를 보여 줍니다.

use std::collections::HashSet;

use gpui::{prelude::*, *};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName;
use topos_core::profile::{Profile, Protocol, Via};

use crate::live::{self, Place};
use crate::store::{Store, store};
use crate::{dialogs, editor, files_tab, paint, theme, workspace};

pub struct Sidebar {
    search: Entity<InputState>,
    collapsed: HashSet<String>,
    _subs: Vec<Subscription>,
}

impl Sidebar {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("이름, 주소, 태그로 찾기"));
        let subs = vec![
            cx.observe_global::<Store>(|_, cx| cx.notify()),
            cx.subscribe_in(&search, window, |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { .. } => {
                    if let Some(id) = this.found(cx).first().map(|p| p.id) {
                        workspace::open_profile(id, window, cx);
                    }
                }
                _ => {}
            }),
        ];
        Self { search, collapsed: HashSet::new(), _subs: subs }
    }

    /// 검색에 맞는 세션을 폴더, 이름 순으로 반환합니다.
    fn found(&self, cx: &App) -> Vec<Profile> {
        let query = self.search.read(cx).value();
        let mut list: Vec<_> = store(cx).profiles.list().iter().filter(|p| p.matches(&query)).cloned().collect();
        list.sort_by_key(|p| (p.folder.to_lowercase(), p.name.to_lowercase()));
        list
    }

    fn folder(&self, name: &str, count: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let closed = self.collapsed.contains(name);
        let key = name.to_owned();
        let hover = cx.theme().list_hover;
        h_flex()
            .id(SharedString::from(format!("folder-{name}")))
            .px_2()
            .py_1()
            .gap_1p5()
            .rounded(cx.theme().radius)
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .text_sm()
            .child(Icon::new(if closed { IconName::ChevronRight } else { IconName::ChevronDown }).xsmall())
            .child(Icon::new(IconName::Folder).small().text_color(cx.theme().muted_foreground))
            .child(div().flex_1().min_w_0().truncate().child(name.to_owned()))
            .child(div().text_xs().text_color(cx.theme().muted_foreground).child(count.to_string()))
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.collapsed.remove(&key) {
                    this.collapsed.insert(key.clone());
                }
                cx.notify();
            }))
    }
}

/// 거치는 세션이나 프록시의 이름입니다. 바로 접속하면 없습니다.
pub fn via_text(via: &Via, cx: &App) -> Option<String> {
    match via {
        Via::Direct => None,
        Via::Session { id } => Some(store(cx).profiles.get(*id).map_or("없는 세션".into(), |p| p.name.clone())),
        Via::Proxy { proxy, host, port, .. } => Some(format!("{} 프록시 {host}:{port}", proxy.label())),
    }
}

/// 세션 한 줄입니다. 누르면 접속하고, 오른쪽 단추로 편집합니다.
pub fn profile_row(p: &Profile, cx: &App) -> impl IntoElement + use<> {
    let id = p.id;
    let protocol = p.target.protocol();
    let tint = theme::protocol_color(protocol, cx);
    let favorite = p.favorite;
    let ssh = protocol == Protocol::Ssh;
    let address = p.target.address();
    let address = via_text(&p.via, cx).map(|via| format!("{address} · {via} 경유")).unwrap_or(address);
    let hover = cx.theme().list_hover;
    let connected = store(cx).lives.iter().any(|(_, l)| l.read(cx).profile == Some(id) && l.read(cx).is_connected());
    h_flex()
        .id(("profile", id))
        .px_2()
        .py_1p5()
        .gap_2()
        .rounded(cx.theme().radius)
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .on_click(move |event, window, cx| {
            // 두 번 클릭해도 한 번만 접속합니다.
            if event.click_count() == 1 {
                workspace::open_profile(id, window, cx);
            }
        })
        .child(
            div()
                .flex_none()
                .p_1p5()
                .rounded(cx.theme().radius)
                .bg(tint.opacity(0.14))
                .child(Icon::new(theme::protocol_icon(protocol)).small().text_color(tint)),
        )
        .child(paint::two_lines(p.name.clone(), address, cx))
        .children(p.tags.iter().take(2).map(|tag| {
            div()
                .flex_none()
                .max_w_20()
                .truncate()
                .px_1p5()
                .rounded_sm()
                .text_xs()
                .bg(cx.theme().muted)
                .text_color(cx.theme().muted_foreground)
                .child(tag.clone())
        }))
        .when(favorite, |row| row.child(Icon::new(IconName::Star).xsmall().text_color(cx.theme().warning)))
        .when(connected, |row| row.child(div().flex_none().size_2().rounded_full().bg(cx.theme().success)))
        .context_menu(move |menu, _, cx| {
            let entries = store(cx).profiles.get(id).map(|p| live::profile_entries(p, cx)).unwrap_or_default();
            let kept = entries.iter().any(|entry| store(cx).vault.get(entry).is_some());
            menu.item(
                PopupMenuItem::new("접속")
                    .icon(IconName::Play)
                    .on_click(move |_, window, cx| workspace::open_profile(id, window, cx)),
            )
            .when(ssh, |menu| {
                menu.item(
                    PopupMenuItem::new("파일 전송 탭 열기")
                        .icon(IconName::ArrowLeftRight)
                        .on_click(move |_, window, cx| files_tab::open(Place::Profile(id), window, cx)),
                )
            })
            .item(
                PopupMenuItem::new("편집")
                    .icon(IconName::Pencil)
                    .on_click(move |_, window, cx| editor::open(Some(id), window, cx)),
            )
            .item(PopupMenuItem::new("복제").icon(IconName::Copy).on_click(move |_, window, cx| {
                let Some(mut copy) = store(cx).profiles.get(id).cloned() else { return };
                copy.id = 0;
                copy.name.push_str(" 사본");
                let result = cx.global_mut::<Store>().profiles.save(copy).map(|_| ());
                dialogs::report(result, window, cx);
            }))
            .item(
                PopupMenuItem::new(if favorite { "즐겨찾기 해제" } else { "즐겨찾기" }).icon(IconName::Star).on_click(
                    move |_, window, cx| {
                        let result = cx.global_mut::<Store>().profiles.update(id, |p| p.favorite = !p.favorite);
                        dialogs::report(result, window, cx);
                    },
                ),
            )
            .separator()
            .when(kept, |menu| {
                menu.item(
                    PopupMenuItem::new("저장한 비밀번호 지우기")
                        .icon(IconName::KeyRound)
                        .on_click(move |_, window, cx| dialogs::forget_password(id, window, cx)),
                )
            })
            .item(
                PopupMenuItem::new("삭제")
                    .icon(IconName::Trash)
                    .danger()
                    .on_click(move |_, window, cx| dialogs::delete_profile(id, window, cx)),
            )
        })
}

impl Render for Sidebar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let found = self.found(cx);
        let searching = !self.search.read(cx).value().trim().is_empty();
        let mut rows: Vec<AnyElement> = Vec::new();
        for group in found.chunk_by(|a, b| a.folder == b.folder) {
            let folder = &group[0].folder;
            let named = !folder.is_empty();
            if named {
                rows.push(self.folder(folder, group.len(), cx).into_any_element());
            }
            if !named || searching || !self.collapsed.contains(folder) {
                rows.extend(group.iter().map(|p| div().when(named, |d| d.pl_3()).child(profile_row(p, cx)).into_any_element()));
            }
        }
        let empty = store(cx).profiles.list().is_empty();
        let error = store(cx).profiles.error().map(str::to_owned);
        let muted = cx.theme().muted_foreground;
        v_flex()
            .size_full()
            .bg(cx.theme().sidebar)
            .child(
                h_flex().flex_none().px_3().pt_2().child(div().flex_1().text_sm().child("세션")).when(!empty, |row| {
                    row.child(
                        Button::new("export").xsmall().ghost().icon(IconName::FileOutput).tooltip("세션 내보내기").on_click(
                            |_, window, cx| dialogs::export_sessions(window, cx),
                        ),
                    )
                })
                .child(
                    Button::new("add").xsmall().ghost().icon(IconName::Plus).tooltip("새 세션").on_click(
                        |_, window, cx| editor::open(None, window, cx),
                    ),
                ),
            )
            .child(
                div().flex_none().p_2().child(
                    Input::new(&self.search).small().cleanable(true).prefix(Icon::new(IconName::Search).xsmall().text_color(muted)),
                ),
            )
            .children(error.map(|e| {
                div().m_2().p_2().rounded(cx.theme().radius).text_xs().bg(cx.theme().danger.opacity(0.15)).child(format!(
                    "세션 파일을 읽지 못해 저장을 막았습니다. 파일을 고치거나 다른 곳으로 옮긴 뒤 앱을 다시 시작하십시오. {e}"
                ))
            }))
            .child(
                v_flex()
                    .id("profiles")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_2()
                    .pb_2()
                    .gap_0p5()
                    .children(rows)
                    .when(found.is_empty(), |list| {
                        list.child(div().p_2().text_sm().text_color(muted).child(if empty {
                            "저장한 세션이 없습니다."
                        } else {
                            "찾는 세션이 없습니다."
                        }))
                    }),
            )
    }
}
