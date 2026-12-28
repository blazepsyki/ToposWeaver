// SPDX-License-Identifier: MIT OR Apache-2.0

//! 빠른 실행입니다. 제목 줄의 찾기 칸 자리에서 열려 세션, 열린 탭, 명령을 찾고, 입력한 주소로 바로 접속합니다.
//! `>`로 시작하면 명령만 찾습니다.

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;

use gpui::{prelude::*, *};
use gpui_component::command::{Command as Palette, CommandGroup, CommandItem, CommandState};
use gpui_component::kbd::Kbd;
use gpui_component::{ActiveTheme as _, Icon, IndexPath, Sizable as _, WindowExt as _, h_flex};
use gpui_kit_assets::IconName;
use topos_core::profile::{Protocol, Target};

use crate::commands::{self, Command, Run};
use crate::store::store;
use crate::{paint, theme, workspace};

actions!(quick_open, [Close]);

/// 아무것도 입력하지 않았을 때 보여 주는 저장한 세션의 수입니다.
const SHOWN: usize = 8;
/// 아무것도 입력하지 않았을 때 보여 주는 명령입니다.
const COMMON: [&str; 3] = ["파일: 새 세션...", "파일: 설정", ALL];
/// `>`를 입력한 상태로 다시 엽니다.
const ALL: &str = "보기: 모든 명령...";

pub fn bind_keys(cx: &mut App) {
    // 라이브러리의 Esc는 입력한 글만 지웁니다.
    cx.bind_keys([KeyBinding::new("escape", Close, Some("QuickOpen > Input"))]);
}

#[derive(Clone)]
struct Entry {
    label: SharedString,
    detail: SharedString,
    icon: Option<Icon>,
    /// 화면에 보이지 않지만 찾을 수 있는 글입니다.
    keywords: String,
    keys: Option<Keystroke>,
    checked: bool,
    run: Run,
}

struct Sources {
    open: Vec<Entry>,
    saved: Vec<Entry>,
    commands: Vec<Entry>,
}

type Groups = Vec<(&'static str, Vec<Entry>)>;

// ── 찾기 ────────────────────────────────────────────────────────────────

/// 대소문자를 구분하지 않고 찾은 자리입니다. `word`는 소문자여야 합니다.
fn find(text: &str, word: &str) -> Option<Range<usize>> {
    text.char_indices().map(|(at, _)| at).find_map(|start| {
        let mut left = word.chars();
        for (at, c) in text[start..].char_indices() {
            if left.as_str().is_empty() {
                return Some(start..start + at);
            }
            for lower in c.to_lowercase() {
                if left.next() != Some(lower) {
                    return None;
                }
            }
        }
        left.as_str().is_empty().then_some(start..text.len())
    })
}

/// 단어가 모두 들어 있으면 얼마나 잘 맞는지 알려 줍니다. 작을수록 잘 맞습니다.
fn score(label: &str, others: &[&str], words: &[String]) -> Option<usize> {
    words.iter().try_fold(0, |sum, word| {
        let here = match find(label, word) {
            Some(at) if at.start == 0 => 0,
            Some(at) if !label[..at.start].ends_with(char::is_alphanumeric) => 1,
            Some(_) => 2,
            None => others.iter().any(|text| find(text, word).is_some()).then_some(3)?,
        };
        Some(sum + here)
    })
}

fn words(query: &str) -> Vec<String> {
    query.split_whitespace().map(str::to_lowercase).collect()
}

/// 맞는 항목을 잘 맞는 순서로 남깁니다. 가장 잘 맞는 점수도 알려 줍니다.
fn matching(list: &[Entry], words: &[String]) -> (Option<usize>, Vec<Entry>) {
    let found = list.iter().filter_map(|e| Some((score(&e.label, &[&e.detail, &e.keywords], words)?, e)));
    let mut found: Vec<_> = found.collect();
    found.sort_by_key(|(score, _)| *score);
    (found.first().map(|(score, _)| *score), found.into_iter().map(|(_, e)| e.clone()).collect())
}

/// 입력한 글로 접속할 수 있는 대상입니다. 프로토콜을 쓰지 않으면 포트에 맞는 것을 앞에 둡니다.
fn targets(query: &str) -> Vec<Target> {
    let query = query.trim();
    let like_address = query.contains(['@', ':', '.']) || query.eq_ignore_ascii_case("localhost");
    let Ok(target) = Target::parse(query, Protocol::Ssh) else { return Vec::new() };
    if matches!(target, Target::Serial { .. }) || query.contains("://") {
        return vec![target];
    }
    if !like_address || query.contains(char::is_whitespace) || query.ends_with('.') {
        return Vec::new();
    }
    let mut all = [Protocol::Ssh, Protocol::Rdp, Protocol::Vnc, Protocol::Telnet];
    let port = query.rsplit_once(':').and_then(|(_, port)| port.parse().ok());
    all.sort_by_key(|p| port.is_none() || p.default_port() != port);
    all.into_iter().filter_map(|p| Target::parse(query, p).ok()).collect()
}

fn groups(sources: &Sources, query: &str, cx: &App) -> Groups {
    let query = query.trim_start();
    if let Some(query) = query.strip_prefix('>') {
        let mut commands = matching(&sources.commands, &words(query)).1;
        commands.retain(|c| c.label != ALL);
        return vec![("명령", commands)];
    }
    let words = words(query);
    if words.is_empty() {
        let common = COMMON.iter().filter_map(|name| sources.commands.iter().find(|c| c.label == *name).cloned());
        let saved = sources.saved.iter().take(SHOWN).cloned().collect();
        return vec![("열린 세션", sources.open.clone()), ("저장한 세션", saved), ("명령", common.collect())];
    }
    let (open, saved) = (matching(&sources.open, &words), matching(&sources.saved, &words));
    let commands = matching(&sources.commands, &words);
    let connect: Vec<_> = targets(query).into_iter().map(|target| connect(target, cx)).collect();
    // 같은 주소로 저장한 세션이 있으면 그것을 먼저 고릅니다.
    let connect = ((!connect.is_empty()).then_some(3), connect);
    let mut all = [("열린 세션", open), ("저장한 세션", saved), ("새 연결", connect), ("명령", commands)];
    all.sort_by_key(|(_, (best, _))| best.unwrap_or(usize::MAX));
    all.into_iter().map(|(name, (_, list))| (name, list)).collect()
}

// ── 항목 ────────────────────────────────────────────────────────────────

fn protocol_icon(protocol: Protocol, cx: &App) -> Option<Icon> {
    Some(Icon::new(theme::protocol_icon(protocol)).text_color(theme::protocol_color(protocol, cx)))
}

fn connect(target: Target, cx: &App) -> Entry {
    let protocol = target.protocol();
    Entry {
        label: format!("{}에 {}로 연결", target.address(), protocol.label()).into(),
        detail: SharedString::default(),
        icon: protocol_icon(protocol, cx),
        keywords: String::new(),
        keys: None,
        checked: false,
        run: Rc::new(move |window, cx| workspace::open_target(target.clone(), window, cx)),
    }
}

fn command(menu: &str, command: Command, cx: &App) -> Entry {
    let keys = command.keys.as_ref().and_then(|action| {
        let keymap = cx.key_bindings();
        let keymap = keymap.borrow();
        let binding = keymap.bindings_for_action(&**action).last()?;
        binding.keystrokes().first().map(|key| key.inner().clone())
    });
    Entry {
        label: format!("{menu}: {}", command.label).into(),
        detail: SharedString::default(),
        icon: command.icon,
        keywords: String::new(),
        keys,
        checked: command.checked,
        run: command.run,
    }
}

fn sources(cx: &App) -> Sources {
    let store = store(cx);
    let open = store.lives.iter().map(|(id, live)| {
        let (id, live) = (*id, live.read(cx));
        Entry {
            label: live.name.clone().into(),
            detail: format!("{} · {}", live.target.address(), paint::status_text(live)).into(),
            icon: protocol_icon(live.protocol(), cx),
            keywords: live.protocol().label().into(),
            keys: None,
            checked: store.active == Some(id),
            run: Rc::new(move |_, cx| cx.defer(move |cx| workspace::reveal(id, cx))),
        }
    });
    let mut profiles: Vec<_> = store.profiles.list().iter().collect();
    profiles.sort_by_key(|p| (!p.favorite, std::cmp::Reverse(p.last_used), p.name.to_lowercase()));
    let saved = profiles.into_iter().map(|p| {
        let (id, protocol) = (p.id, p.target.protocol());
        let folder = if p.folder.is_empty() { String::new() } else { format!("{} · ", p.folder) };
        Entry {
            label: p.name.clone().into(),
            detail: format!("{folder}{}", p.target.address()).into(),
            icon: protocol_icon(protocol, cx),
            keywords: format!("{} {}", protocol.label(), p.tags.join(" ")),
            keys: None,
            checked: false,
            run: Rc::new(move |window, cx| workspace::open_profile(id, window, cx)),
        }
    });
    let mut all = Vec::new();
    for menu in commands::MENUS {
        for entry in (menu.entries)(cx) {
            match entry {
                commands::Entry::Command(one) if one.enabled => all.push(command(menu.name, one, cx)),
                commands::Entry::Submenu(name, list) if name != commands::RECENT => {
                    all.extend(list.into_iter().map(|one| command(name, one, cx)));
                }
                _ => {}
            }
        }
    }
    // 이미 열려 있는 이 창을 다시 여는 명령은 뺍니다.
    all.retain(|e| e.label != "보기: 세션 찾기와 빠른 실행...");
    Sources { open: open.collect(), saved: saved.collect(), commands: all }
}

// ── 화면 ────────────────────────────────────────────────────────────────

fn row(entry: &Entry, words: &[String], cx: &App) -> AnyElement {
    let mut found: Vec<_> = words.iter().filter_map(|word| find(&entry.label, word)).collect();
    found.sort_by_key(|at| at.start);
    let mut end = 0;
    found.retain(|at| at.start >= end && { end = at.end; true });
    let style = HighlightStyle { color: Some(cx.theme().link), font_weight: Some(FontWeight::BOLD), ..Default::default() };
    let label = StyledText::new(entry.label.clone()).with_highlights(found.into_iter().map(|at| (at, style)));
    let muted = cx.theme().muted_foreground;
    h_flex()
        .w_full()
        .gap_2()
        .text_sm()
        .children(entry.icon.clone().map(|icon| icon.small().flex_none()))
        .child(div().flex_none().max_w(relative(0.7)).truncate().child(label))
        .child(div().flex_1().min_w_0().truncate().text_xs().text_color(muted).child(entry.detail.clone()))
        .when(entry.checked, |row| row.child(Icon::new(IconName::Check).xsmall().flex_none().text_color(muted)))
        .children(entry.keys.clone().map(|key| div().flex_none().child(Kbd::new(key))))
        .into_any_element()
}

/// `query`를 입력한 상태로 엽니다.
pub fn open(query: &'static str, window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) {
        return;
    }
    let state = cx.new(|cx| CommandState::new(window, cx));
    let sources = Rc::new(sources(cx));
    let typed: Rc<RefCell<SharedString>> = Rc::new(RefCell::new(query.into()));
    let first = Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if first.replace(false) {
            state.update(cx, |state, cx| {
                if !query.is_empty() {
                    state.set_query(query, window, cx);
                }
                state.focus(window, cx);
            });
        }
        let query = typed.borrow().clone();
        let shown = Rc::new(groups(&sources, &query, cx));
        let lit = Rc::new(words(query.trim_start().trim_start_matches('>')));
        let mut palette = Palette::new(&state)
            .bordered(false)
            .filterable(false)
            .max_h(px(440.))
            .placeholder("세션 이름, 주소, 태그 또는 명령 (>를 입력하면 명령만)")
            .empty(|_, _, _| div().p_4().text_sm().child("찾는 항목이 없습니다."));
        for (title, list) in shown.iter() {
            palette = palette.group(CommandGroup::new().label(*title).items(list.iter().map(|entry| {
                let (entry, lit) = (entry.clone(), lit.clone());
                CommandItem::new().label(entry.label.clone()).child(move |_, cx| row(&entry, &lit, cx))
            })));
        }
        let typed = typed.clone();
        let palette = palette
            .on_query(move |query, window, _| {
                *typed.borrow_mut() = query.to_owned().into();
                window.refresh();
            })
            .on_confirm(move |at: IndexPath, window, cx| {
                window.close_dialog(cx);
                if let Some(entry) = shown.get(at.section).and_then(|(_, list)| list.get(at.row)) {
                    let run = entry.run.clone();
                    window.defer(cx, move |window, cx| run(window, cx));
                }
            });
        let body = div()
            .key_context("QuickOpen")
            .on_action(|_: &Close, window, cx| window.close_dialog(cx))
            // 누른 곳이 포커스를 가져간 뒤에 닫아야 원래 쓰던 곳으로 돌아갑니다.
            .on_mouse_down_out(|_, window, cx| window.defer(cx, |window, cx| window.close_dialog(cx)))
            .pb_1()
            .child(palette);
        // 창은 가장자리에서 16px 떨어지므로, 찾기 칸을 덮도록 그만큼 올립니다.
        dialog.w(px(560.)).margin_top(px(0.)).top(px(-15.)).overlay(false).close_button(false).p_0().child(body)
    });
}

#[cfg(test)]
mod tests {
    use topos_core::profile::{Protocol, Target};

    use super::{find, score, targets, words};

    fn scored(label: &str, other: &str, query: &str) -> Option<usize> {
        score(label, &[other], &words(query))
    }

    #[test]
    fn finds_every_word_and_prefers_the_name() {
        assert_eq!(scored("web 한글", "운영/웹 · deploy@10.0.0.5 linux prod", "web prod"), Some(3));
        assert_eq!(scored("web 한글", "prod", "WEB 한"), Some(1));
        assert_eq!(scored("web-01", "", "web db"), None);
        assert_eq!(scored("보기: 세션 목록", "", "목록"), Some(1));
        assert_eq!(scored("office", "", "ice"), Some(2));
        assert_eq!(scored("anything", "", ""), Some(0));
        // 소문자로 바꾸면 길이가 달라지는 글자가 있어도 자리가 맞아야 합니다.
        assert_eq!(find("İstanbul WEB", "web"), Some(10..13));
        assert_eq!(find("서버", "버"), Some(3..6));
    }

    #[test]
    fn connects_to_typed_addresses() {
        let protocols = |query| targets(query).iter().map(Target::protocol).collect::<Vec<_>>();
        use Protocol::*;
        assert_eq!(protocols("root@10.0.0.99"), [Ssh, Rdp, Vnc, Telnet]);
        assert_eq!(protocols("pc:3389"), [Rdp, Ssh, Vnc, Telnet]);
        assert_eq!(protocols("vnc://10.0.0.9"), [Vnc]);
        assert_eq!(protocols("COM3"), [Serial]);
        for not_address in ["web", "web prod", "10.", "파일: 설정", ""] {
            assert!(targets(not_address).is_empty(), "{not_address}");
        }
    }
}
