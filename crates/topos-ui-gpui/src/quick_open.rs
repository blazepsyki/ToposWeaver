// SPDX-License-Identifier: MIT OR Apache-2.0

//! 빠른 실행 창입니다. 세션, 열린 탭, 자주 쓰는 동작을 이름으로 찾습니다.

use std::rc::Rc;

use gpui::{prelude::*, *};
use gpui_component::command::{Command, CommandGroup, CommandItem, CommandState};
use gpui_component::{Icon, IndexPath, WindowExt as _};
use gpui_kit_assets::IconName;
use topos_core::local_shell::detect_local_shells;
use topos_core::profile::Target;

use crate::store::store;
use crate::{dialogs, editor, layouts, paint, theme, workspace};

type Run = Rc<dyn Fn(&mut Window, &mut App)>;

struct Entry {
    label: String,
    detail: String,
    icon: Icon,
    keywords: Vec<String>,
    run: Run,
}

fn entry(label: impl Into<String>, icon: IconName, run: impl Fn(&mut Window, &mut App) + 'static) -> Entry {
    Entry { label: label.into(), detail: String::new(), icon: Icon::new(icon), keywords: vec![], run: Rc::new(run) }
}

fn entries(cx: &App) -> Vec<(&'static str, Vec<Entry>)> {
    let store = store(cx);
    let colored = |p| Icon::new(theme::protocol_icon(p)).text_color(theme::protocol_color(p, cx));
    let open = store.lives.iter().map(|(id, live)| {
        let (id, live) = (*id, live.read(cx));
        Entry {
            detail: format!("{} · {}", live.target.address(), paint::status_text(live)),
            icon: colored(live.protocol()),
            ..entry(live.name.clone(), IconName::Server, move |_, cx| cx.defer(move |cx| workspace::reveal(id, cx)))
        }
    });
    let mut profiles: Vec<_> = store.profiles.list().iter().collect();
    profiles.sort_by_key(|p| (!p.favorite, std::cmp::Reverse(p.last_used), p.name.to_lowercase()));
    let saved = profiles.into_iter().map(|p| {
        let id = p.id;
        let folder = if p.folder.is_empty() { String::new() } else { format!("{} · ", p.folder) };
        Entry {
            detail: format!("{folder}{}", p.target.address()),
            icon: colored(p.target.protocol()),
            keywords: p.tags.iter().cloned().chain([p.target.protocol().label().to_owned()]).collect(),
            ..entry(p.name.clone(), IconName::Server, move |window, cx| workspace::open_profile(id, window, cx))
        }
    });
    let shells = detect_local_shells().into_iter().map(|shell| {
        entry(shell.name.clone(), IconName::SquareTerminal, move |window, cx| {
            let target = Target::Local { program: shell.program.clone(), args: shell.args.clone() };
            workspace::open_named(shell.name.clone(), target, window, cx);
        })
    });
    let on_workspace = |act: fn(&mut workspace::Workspace, &mut Window, &mut Context<workspace::Workspace>)| {
        move |_: &mut Window, cx: &mut App| cx.defer(move |cx| workspace::with_workspace(cx, act))
    };
    let mut actions = vec![
        entry("새 세션 만들기", IconName::Plus, |window, cx| editor::open(None, window, cx)),
        entry("MobaXterm 세션 가져오기", IconName::FileInput, dialogs::import_sessions),
        entry("시작 화면", IconName::House, on_workspace(|w, window, cx| w.open_home(window, cx))),
        entry("설정", IconName::Settings, on_workspace(|w, window, cx| w.open_settings(window, cx))),
    ];
    if !store.lives.is_empty() {
        actions.push(entry("열린 세션 전체 보기", IconName::LayoutGrid, on_workspace(|w, window, cx| w.toggle_overview(window, cx))));
        actions.push(entry("지금 배치 저장", IconName::Save, layouts::save_current));
        actions.push(entry("여러 터미널에 동시 입력", IconName::RadioTower, |_, cx| workspace::toggle_broadcast(cx)));
    }
    let previous = store.previous.iter().map(|layout| ("지난번 배치", layout));
    let arranged = previous.chain(store.layouts.data().saved.iter().map(|layout| (layout.name.as_str(), layout)));
    let arranged = arranged.map(|(name, layout)| {
        let chosen = layout.clone();
        let open = move |_: &mut Window, cx: &mut App| layouts::open(chosen.clone(), cx);
        Entry { detail: layouts::summary(layout, cx), keywords: vec!["배치".into()], ..entry(name, IconName::LayoutGrid, open) }
    });
    let arranged = arranged.collect();
    let groups = [("열린 세션", open.collect()), ("저장한 세션", saved.collect()), ("배치", arranged), ("이 PC의 셸", shells.collect()), ("동작", actions)];
    groups.into_iter().filter(|(_, list): &(_, Vec<Entry>)| !list.is_empty()).collect()
}

pub fn open(window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) {
        return;
    }
    let state = cx.new(|cx| CommandState::new(window, cx));
    let groups = Rc::new(entries(cx));
    let focus = std::cell::Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if focus.replace(false) {
            state.update(cx, |state, cx| state.focus(window, cx));
        }
        let mut command = Command::new(&state)
            .bordered(false)
            .max_h(px(420.))
            .placeholder("세션, 주소, 태그, 동작 찾기")
            .empty(|_, _, _| div().p_4().text_sm().child("찾는 항목이 없습니다."));
        for (title, list) in groups.iter() {
            command = command.group(CommandGroup::new().label(*title).items(list.iter().map(|e| {
                let label = if e.detail.is_empty() { e.label.clone() } else { format!("{}   {}", e.label, e.detail) };
                CommandItem::new().label(label).icon(e.icon.clone()).keywords(e.keywords.clone())
            })));
        }
        let run = groups.clone();
        dialog.w(px(620.)).close_button(false).p_1().child(command.on_confirm(move |at: IndexPath, window, cx| {
            window.close_dialog(cx);
            if let Some(entry) = run.get(at.section).and_then(|(_, list)| list.get(at.row)) {
                let run = entry.run.clone();
                window.defer(cx, move |window, cx| run(window, cx));
            }
        }))
    });
}
