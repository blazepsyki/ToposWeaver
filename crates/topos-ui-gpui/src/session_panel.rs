// SPDX-License-Identifier: MIT OR Apache-2.0

//! 열린 세션 하나를 보여 주는 탭입니다. 연결은 [`Live`]가 갖습니다.

use std::ops::Range;
use std::time::Duration;

use gpui::{prelude::*, *};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState};
use gpui_component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_component::notification::Notification;
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme as _, Icon, Selectable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName;
use topos_core::connection::{RemoteMouseButton, SerialLine};
use topos_core::profile::{Protocol, Target};
use topos_core::record;
use topos_core::session::Screen;
use topos_protocols::clipboard;
use topos_terminal::input::{Key, Modifiers as TermModifiers, MouseAction, MouseButton as TermButton};

use crate::find::{self, Find};
use crate::live::{self, Link, Live};
use crate::paint::{self, Metrics};
use crate::remote::Fit;
use crate::store::{Store, store};
use crate::{commands, dialogs, files_tab, keyhook, menu_bar, theme, workspace};

actions!(terminal, [Copy, Paste, FindText, Tab, BackTab, Interrupt]);

const SCROLLBAR: Pixels = px(10.);

/// 전체 화면에서 도구 띠를 부르는 화면 위쪽 가장자리입니다.
const EDGE: Pixels = px(2.);
/// 원격 화면의 맨 위에 있는 탭이나 단추를 쓸 때는 띠가 나오지 않게 잠깐 기다립니다.
const EDGE_WAIT: Duration = Duration::from_millis(250);

pub struct SessionPanel {
    pub live: Entity<Live>,
    pub id: u64,
    focus: FocusHandle,
    /// 별도 창에 있으면 창 분리 단추 대신 되돌리기 단추를 보여 줍니다.
    detached: bool,
    full: bool,
    bar: FullBar,
    /// 조합 중인 글자입니다. 완성되기 전에는 보내지 않습니다.
    marked: Option<String>,
    /// 터미널이나 원격 화면을 그린 자리입니다.
    area: Bounds<Pixels>,
    metrics: Option<Metrics>,
    selecting: bool,
    scrolling: bool,
    wheel: f32,
    /// 마우스가 있는 칸과, 그곳의 주소를 열 수 있는 키를 누르고 있는지입니다.
    over: (usize, usize),
    hovering: bool,
    pointing: bool,
    find: Option<(Entity<Find>, Subscription)>,
    /// 탭의 메뉴가 열려 있습니다.
    menu_open: bool,
    hwnd: isize,
    _subs: Vec<Subscription>,
}

/// 전체 화면의 위쪽에 나오는 도구 띠입니다.
#[derive(Default)]
struct FullBar {
    shown: bool,
    pinned: bool,
    /// 마우스가 띠 위에 있습니다.
    over: bool,
    /// 띠를 보이거나 숨길 때까지 기다리는 일입니다.
    wait: Option<Task<()>>,
}

impl Drop for SessionPanel {
    fn drop(&mut self) {
        keyhook::clear_target(self.hwnd, self.id);
    }
}

pub fn hwnd(window: &Window) -> isize {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(handle)) => handle.hwnd.get(),
        _ => 0,
    }
}

fn modifiers(m: Modifiers) -> TermModifiers {
    TermModifiers { shift: m.shift, ctrl: m.control, alt: m.alt }
}

/// 터미널로 직접 보낼 키입니다. 일반 글자는 IME를 거쳐 따로 오므로 `None`입니다.
fn terminal_key(event: &KeyDownEvent) -> Option<Key> {
    let stroke = &event.keystroke;
    let mods = stroke.modifiers;
    Some(match stroke.key.as_str() {
        "enter" => Key::Enter,
        "backspace" => Key::Backspace,
        "escape" => Key::Escape,
        "up" => Key::Up,
        "down" => Key::Down,
        "right" => Key::Right,
        "left" => Key::Left,
        "home" => Key::Home,
        "end" => Key::End,
        "insert" => Key::Insert,
        "delete" => Key::Delete,
        "pageup" => Key::PageUp,
        "pagedown" => Key::PageDown,
        key => {
            if let Some(n) = key.strip_prefix('f').and_then(|n| n.parse().ok()) {
                return Some(Key::F(n));
            }
            // AltGr로 입력한 글자도 Ctrl+Alt로 보이므로 글자 입력으로 둡니다.
            if !(mods.control || mods.alt) || event.prefer_character_input {
                return None;
            }
            let key = if key == "space" { ' ' } else { Some(key).filter(|k| k.chars().count() == 1)?.chars().next()? };
            Key::Char { key, text: None }
        }
    })
}

impl SessionPanel {
    pub fn new(live: Entity<Live>, detached: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let id = live.read(cx).id;
        let subs = vec![
            cx.observe(&live, |_, _, cx| cx.notify()),
            cx.observe_global::<Store>(|_, cx| cx.notify()),
            cx.on_focus(&focus, window, |this, _, cx| {
                this.live.update(cx, |live, _| live.session.set_focus(true));
                cx.notify();
            }),
            cx.on_blur(&focus, window, |this, window, cx| {
                keyhook::clear_target(hwnd(window), this.id);
                this.marked = None;
                this.live.update(cx, |live, cx| {
                    live.session.set_focus(false);
                    live.watch(false, cx);
                });
                cx.notify();
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                if this.focus.is_focused(window) {
                    let active = window.is_window_active();
                    this.live.update(cx, |live, cx| {
                        live.watch(active, cx);
                        if !active {
                            live.release_keys();
                        }
                        live.session.set_focus(active);
                    });
                    keyhook::capture_system_keys(hwnd(window), this.id, active && this.live.read(cx).wants_system_keys(this.full));
                }
            }),
        ];
        Self {
            live,
            id,
            focus,
            detached,
            full: false,
            bar: FullBar::default(),
            marked: None,
            area: Bounds::default(),
            metrics: None,
            selecting: false,
            scrolling: false,
            wheel: 0.,
            over: (0, 0),
            hovering: false,
            pointing: false,
            find: None,
            menu_open: false,
            hwnd: 0,
            _subs: subs,
        }
    }

    // ── 터미널 입력 ─────────────────────────────────────────────────────

    /// 이 세션이 동시 입력 대상이면 모든 대상을, 아니면 이 세션만 반환합니다.
    fn targets(&self, cx: &App) -> Vec<Entity<Live>> {
        let store = store(cx);
        let Some(excluded) = store.broadcast.as_ref().filter(|e| !e.contains(&self.id)) else {
            return vec![self.live.clone()];
        };
        let targets = store.lives.iter().filter(|(id, live)| !excluded.contains(id) && live.read(cx).is_terminal());
        targets.map(|(_, live)| live.clone()).collect()
    }

    fn type_into(&mut self, cx: &mut Context<Self>, input: impl Fn(&mut Live)) {
        for live in self.targets(cx) {
            live.update(cx, |live, cx| {
                input(live);
                cx.notify();
            });
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.live.read(cx).is_terminal() {
            return;
        }
        let plain = !event.keystroke.modifiers.modified();
        if plain && event.keystroke.key == "escape" && self.broadcasting(cx) {
            cx.global_mut::<Store>().broadcast = None;
            cx.stop_propagation();
            return;
        }
        if plain && event.keystroke.key == "enter" && matches!(self.live.read(cx).link, Link::Ended(_)) {
            live::reconnect(&self.live, window, cx);
            cx.stop_propagation();
            return;
        }
        if let Some(key) = terminal_key(event) {
            let mods = modifiers(event.keystroke.modifiers);
            self.type_into(cx, |live| live.session.key(&key, mods));
            cx.stop_propagation();
        }
    }

    /// 라이브러리가 Tab을 포커스 이동에, Ctrl+C를 복사에 쓰므로 따로 받아 터미널에 보냅니다. 원격
    /// 화면의 키는 키보드 훅이 이미 보냈으므로 여기서는 라이브러리로 넘어가지 않게만 합니다.
    fn send_key(&mut self, key: Key, mods: TermModifiers, cx: &mut Context<Self>) {
        if self.live.read(cx).is_terminal() {
            self.type_into(cx, |live| live.session.key(&key, mods));
        }
    }

    fn broadcasting(&self, cx: &App) -> bool {
        store(cx).broadcast.as_ref().is_some_and(|excluded| !excluded.contains(&self.id))
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let text = self.live.read(cx).session.terminal().and_then(|t| t.selected_text());
        if let Some(text) = text {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else { return };
        // 셸이 붙여넣기를 구분하지 못하면 줄마다 바로 실행합니다.
        let runs = |live: &Entity<Live>| {
            let live = live.read(cx);
            live.is_connected() && live.session.terminal().is_some_and(|t| !t.holds_paste())
        };
        let ask = store(cx).prefs.confirm_paste && text.contains(['\n', '\r']) && self.targets(cx).iter().any(runs);
        if !ask {
            return self.type_into(cx, |live| live.session.paste(&text));
        }
        const SHOWN: usize = 8;
        let lines: Vec<&str> = text.lines().collect();
        let mut detail = String::from("줄마다 명령으로 바로 실행될 수 있습니다.\n");
        for line in lines.iter().take(SHOWN) {
            detail.push('\n');
            detail.extend(line.chars().take(80));
            if line.chars().nth(80).is_some() {
                detail.push('…');
            }
        }
        if lines.len() > SHOWN {
            detail.push_str(&format!("\n… 외 {}줄", lines.len() - SHOWN));
        }
        let title = format!("{}줄을 붙여넣겠습니까?", lines.len());
        let this = cx.weak_entity();
        dialogs::confirm(title, detail, "붙여넣기", false, window, cx, move |window, cx| {
            let _ = this.update(cx, |this, cx| {
                this.type_into(cx, |live| live.session.paste(&text));
                window.focus(&this.focus, cx);
            });
        });
    }

    fn find(&mut self, _: &FindText, window: &mut Window, cx: &mut Context<Self>) {
        if !self.live.read(cx).is_terminal() {
            return;
        }
        if let Some((find, _)) = &self.find {
            return find.update(cx, |find, cx| find.focus(window, cx));
        }
        let find = cx.new(|cx| Find::new(self.live.clone(), window, cx));
        let closed = cx.subscribe_in(&find, window, |this, _, _: &find::Closed, window, cx| {
            this.find = None;
            window.focus(&this.focus, cx);
            cx.notify();
        });
        self.find = Some((find, closed));
        cx.notify();
    }

    // ── 주소 열기 ───────────────────────────────────────────────────────

    /// Ctrl을 누르고 가리킨 곳의 주소입니다.
    fn link(&self, cx: &App) -> Option<topos_terminal::Link> {
        let (row, col) = self.pointing.then_some(self.over)?;
        self.live.read(cx).session.terminal()?.link_at(row, col)
    }

    /// 프로그램이 마우스를 쓰면 Shift도 함께 눌러야 합니다.
    fn point_at(&mut self, over: Option<(usize, usize)>, mods: Modifiers, cx: &mut Context<Self>) {
        let wants_mouse = self.live.read(cx).session.terminal().is_some_and(|t| t.wants_mouse());
        let pointing = over.is_some() && mods.control && !mods.alt && (mods.shift || !wants_mouse);
        let over = over.unwrap_or(self.over);
        if (pointing || self.pointing) && (pointing, over) != (self.pointing, self.over) {
            cx.notify();
        }
        (self.pointing, self.over) = (pointing, over);
    }

    // ── 마우스 ──────────────────────────────────────────────────────────

    /// 위치에 있는 칸과, 그 칸의 오른쪽 절반인지를 반환합니다.
    fn cell_at(&self, position: Point<Pixels>) -> Option<(usize, usize, bool)> {
        let m = self.metrics.as_ref()?;
        let col = (position.x - self.area.origin.x).max(px(0.)) / m.cell.width;
        let row = (position.y - self.area.origin.y).max(px(0.)) / m.cell.height;
        Some((row as usize, col as usize, col.fract() > 0.5))
    }

    fn scroll_to(&mut self, y: Pixels, cx: &mut Context<Self>) {
        let ratio = ((y - self.area.origin.y) / self.area.size.height).clamp(0., 1.);
        self.live.update(cx, |live, cx| {
            if let Some(t) = live.session.terminal_mut() {
                let total = (t.history_len() + t.rows()) as f32;
                let top = (ratio * total - t.rows() as f32 / 2.).max(0.) as usize;
                t.scroll_to(t.history_len().saturating_sub(top));
                cx.notify();
            }
        });
    }

    fn mouse(&mut self, button: MouseButton, down: bool, event: (Point<Pixels>, Modifiers), cx: &mut Context<Self>) {
        let (position, mods) = event;
        if !self.live.read(cx).is_terminal() {
            let button = match button {
                MouseButton::Left => RemoteMouseButton::Left,
                MouseButton::Middle => RemoteMouseButton::Middle,
                MouseButton::Right => RemoteMouseButton::Right,
                _ => return,
            };
            return self.remote_pointer(position, Some((button, down)), cx);
        }
        let Some((row, col, right_half)) = self.cell_at(position) else { return };
        let was_scrolling = std::mem::replace(&mut self.scrolling, false);
        if button == MouseButton::Left && down && position.x > self.area.right() - SCROLLBAR {
            self.scrolling = true;
            return self.scroll_to(position.y, cx);
        }
        if was_scrolling {
            return;
        }
        if button == MouseButton::Left && down {
            self.point_at(Some((row, col)), mods, cx);
            if let Some(link) = self.link(cx) {
                return cx.open_url(&link.uri);
            }
        }
        let wants_mouse = self.live.read(cx).session.terminal().is_some_and(|t| t.wants_mouse());
        self.live.update(cx, |live, cx| {
            if wants_mouse && !mods.shift && !self.selecting {
                let button = match button {
                    MouseButton::Left => TermButton::Left,
                    MouseButton::Middle => TermButton::Middle,
                    MouseButton::Right => TermButton::Right,
                    _ => return,
                };
                let action = if down { MouseAction::Press(button) } else { MouseAction::Release(button) };
                live.session.mouse(action, row, col, modifiers(mods));
            } else if button == MouseButton::Left {
                self.selecting = down;
                if down && let Some(t) = live.session.terminal_mut() {
                    t.select_start(row, col, right_half);
                }
            }
            cx.notify();
        });
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.touch_edge(event, window, cx);
        if !self.live.read(cx).is_terminal() {
            return self.remote_pointer(event.position, None, cx);
        }
        if self.scrolling && event.pressed_button == Some(MouseButton::Left) {
            return self.scroll_to(event.position.y, cx);
        }
        let Some((row, col, right_half)) = self.cell_at(event.position) else { return };
        self.point_at(Some((row, col)), event.modifiers, cx);
        let selecting = self.selecting && event.pressed_button == Some(MouseButton::Left);
        self.live.update(cx, |live, cx| {
            if selecting {
                if let Some(t) = live.session.terminal_mut() {
                    t.select_update(row, col, right_half);
                    cx.notify();
                }
            } else {
                let button = match event.pressed_button {
                    Some(MouseButton::Left) => Some(TermButton::Left),
                    Some(MouseButton::Middle) => Some(TermButton::Middle),
                    Some(MouseButton::Right) => Some(TermButton::Right),
                    _ => None,
                };
                live.session.mouse(MouseAction::Move(button), row, col, modifiers(event.modifiers));
            }
        });
    }

    fn remote_pointer(&mut self, at: Point<Pixels>, button: Option<(RemoteMouseButton, bool)>, cx: &mut Context<Self>) {
        let area = self.area;
        self.live.update(cx, |live, cx| {
            let Screen::Remote { display, .. } = live.session.screen() else { return };
            let (width, height) = (display.width, display.height);
            let (x, y) = Fit::new(area, width as usize, height as usize).to_remote(at, width, height);
            live.pointer(x, y, button, cx);
        });
    }

    fn scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        const LINES_PER_NOTCH: f32 = 3.;
        let line = self.metrics.as_ref().map_or(px(18.), |m| m.cell.height);
        self.wheel += f32::from(event.delta.pixel_delta(line).y) / f32::from(line) / LINES_PER_NOTCH;
        let notches = self.wheel.trunc();
        self.wheel -= notches;
        if notches == 0. {
            return;
        }
        let up = notches > 0.;
        let (row, col, _) = self.cell_at(event.position).unwrap_or_default();
        self.live.update(cx, |live, cx| {
            if live.is_terminal() {
                for _ in 0..notches.abs() as usize {
                    live.session.wheel(up, row, col, modifiers(event.modifiers));
                }
                cx.notify();
            } else {
                let delta = (notches * 120.).clamp(-1200., 1200.) as i16;
                live.session.remote_input(topos_core::connection::RemoteInput::MouseWheel { delta });
            }
        });
    }

    // ── 그리기 ──────────────────────────────────────────────────────────

    /// 이 창이 지금 쓰는 창인지입니다. 창마다 포커스가 따로 있어, 확인하지 않으면 두 창의 세션이 서로 자기를 지금 쓰는
    /// 세션으로 바꾸며 끝없이 다시 그립니다. 앱이 뒤에 있으면 앞서 쓰던 창을 그대로 둡니다.
    fn in_use(&self, window: &Window, cx: &App) -> bool {
        let store = store(cx);
        let same_window = |active| store.detached.get(&active) == store.detached.get(&self.id);
        let last_used = store.active.filter(|active| store.live(*active).is_some()).is_none_or(same_window);
        window.is_window_active() || cx.active_window().is_none() && last_used
    }

    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.area = bounds;
        self.hwnd = hwnd(window);
        let focused = self.focus.is_focused(window);
        let is_terminal = self.live.read(cx).is_terminal();
        // GPUI의 포커스 이벤트는 창이 활성일 때만 오므로, 그릴 때의 상태로 지금 쓰는 세션과 키를 받을
        // 세션을 정합니다.
        if focused && store(cx).active != Some(self.id) && self.in_use(window, cx) {
            let id = self.id;
            cx.defer(move |cx| cx.global_mut::<Store>().active = Some(id));
        }
        if focused && !is_terminal && self.live.read(cx).is_connected() {
            let live = self.live.read(cx);
            keyhook::set_target(self.hwnd, self.id, &self.focus, &live.keys);
            keyhook::capture_system_keys(self.hwnd, self.id, live.wants_system_keys(self.full) && window.is_window_active());
        } else {
            keyhook::clear_target(self.hwnd, self.id);
        }
        if focused && window.is_window_active() {
            self.live.update(cx, |live, cx| live.watch(true, cx));
        }
        if is_terminal {
            self.paint_terminal(bounds, focused, window, cx);
            window.handle_input(&self.focus, ElementInputHandler::new(bounds, cx.entity()), cx);
        } else {
            let device = |v: Pixels| (f32::from(v) * window.scale_factor()).round().clamp(1., 8192.) as u16;
            let (width, height) = (device(bounds.size.width), device(bounds.size.height));
            self.live.update(cx, |live, cx| {
                live.fit(width, height);
                live.paint_remote(bounds, window, cx);
            });
        }
    }

    fn paint_terminal(&mut self, bounds: Bounds<Pixels>, focused: bool, window: &mut Window, cx: &mut Context<Self>) {
        let m = Metrics::new(px(store(cx).prefs.terminal_font_size), window, cx);
        let (rows, cols) = m.grid(size(bounds.size.width - SCROLLBAR, bounds.size.height));
        let marked = self.marked.clone();
        let link = self.link(cx);
        self.live.update(cx, |live, cx| {
            live.session.resize_terminal(rows, cols);
            if let Some(t) = live.session.terminal_mut() {
                t.refresh_search();
            }
            let Some(t) = live.session.terminal() else { return };
            paint::terminal(t, bounds.origin, &m, window, cx);
            if let Some(link) = &link {
                paint::link(&link.cells, bounds.origin, &m, window, cx);
            }
            if let (Some(text), Some(at)) = (&marked, t.cursor()) {
                Self::paint_marked(text, m.at(bounds.origin, at.row, at.col), &m, window, cx);
            } else if live.is_open() {
                paint::cursor(t, bounds.origin, &m, focused, window);
            }
            if t.history_len() > 0 {
                let total = (t.history_len() + t.rows()) as f32;
                let part = |lines: usize| bounds.size.height * (lines as f32 / total);
                let top = part(t.history_len() - t.scroll_offset());
                let thumb = Bounds::new(
                    point(bounds.right() - SCROLLBAR + px(3.), bounds.top() + top),
                    size(SCROLLBAR - px(5.), part(t.rows()).max(px(16.))),
                );
                let strength = if t.scroll_offset() > 0 { 0.6 } else { 0.25 };
                window.paint_quad(fill(thumb, cx.theme().muted_foreground.opacity(strength)).corner_radii(px(3.)));
            }
        });
        self.metrics = Some(m);
    }

    /// 조합 중인 글자를 커서 자리에 겹쳐 그립니다.
    fn paint_marked(text: &str, at: Point<Pixels>, m: &Metrics, window: &mut Window, cx: &mut App) {
        let fg = cx.theme().foreground;
        let run = TextRun {
            len: text.len(),
            font: m.font.clone(),
            color: fg,
            background_color: None,
            underline: Some(UnderlineStyle { thickness: px(1.), color: Some(fg), wavy: false }),
            strikethrough: None,
        };
        let step = m.cell.width * 2.;
        window.paint_quad(fill(Bounds::new(at, size(step * text.chars().count() as f32, m.cell.height)), cx.theme().secondary));
        let line = window.text_system().shape_line(text.to_owned().into(), m.size, &[run], Some(step));
        let _ = line.paint(at, m.cell.height, TextAlign::Left, None, window, cx);
    }

    /// RDP와 VNC 화면 위에 고정된 도구 띠입니다.
    fn remote_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (send, ctrl_alt_del, link) = (self.send_button(cx), self.ctrl_alt_del_button(cx), self.link_buttons(cx));
        let live = self.live.read(cx);
        let protocol = live.protocol();
        let connected = live.is_connected();
        let size = match live.session.screen() {
            Screen::Remote { display, .. } if connected => format!("{}×{}", display.width, display.height),
            _ => String::new(),
        };
        h_flex()
            .flex_none()
            .h_9()
            .px_3()
            .gap_2()
            .bg(cx.theme().sidebar)
            .border_b_1()
            .border_color(cx.theme().border)
            .child(Icon::new(theme::protocol_icon(protocol)).small().text_color(theme::protocol_color(protocol, cx)))
            .child(div().min_w_0().truncate().text_sm().child(live.target.address()))
            .child(div().flex_1().min_w_0().truncate().text_xs().text_color(cx.theme().muted_foreground).child(size))
            .children(ctrl_alt_del)
            .children(send)
            .child(self.full_button())
            .child(self.window_button().label(if self.detached { "탭으로 되돌리기" } else { "별도 창" }))
            .children(link)
    }

    fn ctrl_alt_del_button(&self, cx: &mut Context<Self>) -> Option<Button> {
        let live = self.live.read(cx);
        (live.is_connected() && !live.is_terminal()).then(|| {
            Button::new("cad").small().ghost().icon(IconName::Keyboard).label("Ctrl+Alt+Del").on_click(cx.listener(
                |this, _, window, cx| {
                    this.live.update(cx, |live, _| live.ctrl_alt_del());
                    window.focus(&this.focus, cx);
                },
            ))
        })
    }

    fn link_buttons(&self, cx: &mut Context<Self>) -> Vec<Button> {
        let id = self.id;
        if self.live.read(cx).is_open() {
            return vec![Button::new("stop").small().danger().icon(IconName::Unplug).label("끊기").on_click(
                cx.listener(|this, _, _, cx| this.live.update(cx, |live, cx| live.disconnect(cx))),
            )];
        }
        vec![
            Button::new("again").small().primary().icon(IconName::RefreshCw).label("다시 연결").on_click(
                cx.listener(|this, _, window, cx| live::reconnect(&this.live, window, cx)),
            ),
            Button::new("close")
                .small()
                .ghost()
                .icon(IconName::X)
                .label("닫기")
                .on_click(move |_, window, cx| workspace::request_close(id, window, cx)),
        ]
    }

    // ── 전체 화면 ───────────────────────────────────────────────────────

    fn full_button(&self) -> Button {
        let id = self.id;
        Button::new("full")
            .small()
            .ghost()
            .icon(IconName::Maximize)
            .tooltip("전체 화면 (Ctrl+Alt+Break)")
            .on_click(move |_, _, cx| cx.defer(move |cx| workspace::toggle_full(id, cx)))
    }

    /// 전체 화면이 켜지거나 꺼졌으면 띠를 맞춥니다. 켠 직후에는 띠가 있다는 것을 알 수 있게 잠시 보여 줍니다.
    fn follow_full(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let full = self.detached && window.is_fullscreen();
        if full != self.full {
            self.full = full;
            self.bar = FullBar::default();
            if full {
                self.show_bar(Duration::from_secs(3), window, cx);
            }
        }
    }

    /// 단추를 누르지 않고 화면 맨 위에 잠깐 머무르면 띠를 보여 줍니다.
    fn touch_edge(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.full || self.bar.shown {
            return;
        }
        if event.position.y >= EDGE || event.pressed_button.is_some() {
            self.bar.wait = None;
        } else if self.bar.wait.is_none() {
            self.bar.wait = Some(cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(EDGE_WAIT).await;
                let _ = this.update_in(cx, |this, window, cx| this.show_bar(Duration::from_secs(1), window, cx));
            }));
        }
    }

    /// 띠를 적어도 `least` 동안 보여 주고, 마우스가 떠나면 숨깁니다.
    fn show_bar(&mut self, least: Duration, window: &mut Window, cx: &mut Context<Self>) {
        const STEP: Duration = Duration::from_millis(100);
        const AWAY: u32 = 5;
        self.bar.shown = true;
        cx.notify();
        self.bar.wait = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(least).await;
            let mut away = 0;
            while away < AWAY {
                cx.background_executor().timer(STEP).await;
                let near = this.update_in(cx, |this, window, _| {
                    window.is_window_hovered() && (this.bar.over || window.mouse_position().y < EDGE)
                });
                match near {
                    Ok(true) => away = 0,
                    Ok(false) => away += 1,
                    Err(_) => return,
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.bar = FullBar::default();
                cx.notify();
            });
        }));
    }

    fn pin_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.bar.pinned = !self.bar.pinned;
        if self.bar.pinned {
            self.bar.wait = None;
        } else {
            self.show_bar(Duration::ZERO, window, cx);
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn full_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        if !self.full || !self.bar.shown {
            return None;
        }
        // VNC의 파일 보내기는 뒤에 있는 주 창에 전송 탭을 열므로 넣지 않습니다.
        let is_rdp = self.live.read(cx).protocol() == Protocol::Rdp;
        let send = is_rdp.then(|| self.send_button(cx)).flatten();
        let (ctrl_alt_del, link) = (self.ctrl_alt_del_button(cx), self.link_buttons(cx));
        let live = self.live.read(cx);
        let (id, protocol, pinned) = (self.id, live.protocol(), self.bar.pinned);
        let bar = h_flex()
            .id("full-bar")
            .occlude()
            .on_hover(cx.listener(|this, over: &bool, _, _| this.bar.over = *over))
            .px_2()
            .py_1()
            .gap_1()
            .rounded_b(cx.theme().radius_lg)
            .border_1()
            .border_t_0()
            .border_color(cx.theme().border)
            .bg(cx.theme().sidebar)
            .text_color(cx.theme().sidebar_foreground)
            .shadow_lg()
            .child(
                Button::new("pin")
                    .small()
                    .ghost()
                    .selected(pinned)
                    .icon(if pinned { IconName::PinOff } else { IconName::Pin })
                    .tooltip(if pinned { "고정 해제" } else { "항상 보이게 고정" })
                    .on_click(cx.listener(|this, _, window, cx| this.pin_bar(window, cx))),
            )
            .child(Icon::new(theme::protocol_icon(protocol)).small().text_color(theme::protocol_color(protocol, cx)))
            .child(div().max_w_80().px_1().truncate().text_sm().child(live.name.clone()))
            .children(ctrl_alt_del)
            .children(send)
            .child(
                Button::new("minimize")
                    .small()
                    .ghost()
                    .icon(IconName::Minus)
                    .tooltip("최소화")
                    .on_click(|_, window, _| window.minimize_window()),
            )
            .child(
                Button::new("leave-full")
                    .small()
                    .ghost()
                    .icon(IconName::Minimize)
                    .label("전체 화면 끝내기")
                    .tooltip("Ctrl+Alt+Break")
                    .on_click(move |_, _, cx| cx.defer(move |cx| workspace::toggle_full(id, cx))),
            )
            .children(link);
        Some(h_flex().absolute().top_0().left_0().right_0().justify_center().child(bar))
    }

    /// RDP는 클립보드로, 화면만 다루는 VNC는 같은 주소의 SSH로 파일을 보냅니다.
    fn send_button(&self, cx: &mut Context<Self>) -> Option<Button> {
        let live = self.live.read(cx);
        let button = Button::new("send").small().ghost().icon(IconName::Upload);
        match &live.target {
            Target::Rdp { .. } if live.is_connected() => Some(
                button
                    .label("파일 보내기")
                    .tooltip("고른 파일을 원격 클립보드에 넣습니다. 탐색기에서 끌어다 놓아도 됩니다.")
                    .on_click(cx.listener(|_, _, window, cx| {
                        let chosen = cx.prompt_for_paths(PathPromptOptions {
                            files: true,
                            directories: false,
                            multiple: true,
                            prompt: Some("보낼 파일 선택".into()),
                        });
                        cx.spawn_in(window, async move |this, cx| {
                            if let Ok(Ok(Some(paths))) = chosen.await {
                                let _ = this.update_in(cx, |this, window, cx| this.send_files(&paths, window, cx));
                            }
                        })
                        .detach();
                    })),
            ),
            Target::Vnc { host, .. } => {
                let (host, route) = (host.clone(), live.route.clone());
                Some(
                    button
                        .label("파일 보내기(SSH)")
                        .tooltip("VNC에는 파일을 보내는 표준 방법이 없어 같은 주소에 SSH로 접속해 전송 탭을 엽니다.")
                        .on_click(move |_, window, cx| {
                            files_tab::open_for_host(&host, route.clone(), window, cx)
                        }),
                )
            }
            _ => None,
        }
    }

    /// 파일을 클립보드에 넣어 원격에서 붙여넣게 합니다.
    fn send_files(&mut self, paths: &[std::path::PathBuf], window: &mut Window, cx: &mut Context<Self>) {
        if let Err(e) = clipboard::copy_files(paths, self.hwnd) {
            return window.push_notification(Notification::error(e).title("파일을 보내지 못했습니다"), cx);
        }
        let id = self.id;
        window.focus(&self.focus, cx);
        cx.spawn_in(window, async move |_, cx| {
            // Windows가 클립보드 변경을 알리고, 그 내용이 서버로 갈 때까지 기다립니다.
            let mut count = 0;
            for _ in 0..20 {
                cx.background_executor().timer(std::time::Duration::from_millis(100)).await;
                count = clipboard::offered_files(id);
                if count > 0 {
                    break;
                }
            }
            let _ = cx.update(|window, cx| {
                let note = if count > 0 {
                    Notification::success("원격에서 받을 폴더를 열고 Ctrl+V로 붙여넣으십시오.")
                        .title(format!("파일 {count}개를 원격 클립보드에 넣었습니다"))
                } else {
                    Notification::warning("서버 설정에서 클립보드와 드라이브 공유가 막혀 있을 수 있습니다.")
                        .title("이 서버는 파일 붙여넣기를 받지 않습니다")
                };
                window.push_notification(note, cx);
            });
        })
        .detach();
    }

    fn window_button(&self) -> Button {
        let id = self.id;
        if self.detached {
            Button::new("attach").small().ghost().icon(IconName::PanelTop).tooltip("탭으로 되돌리기").on_click(
                move |_, _, cx| cx.defer(move |cx| workspace::attach(id, cx)),
            )
        } else {
            Button::new("detach").small().ghost().icon(IconName::ExternalLink).tooltip("별도 창으로 분리").on_click(
                move |_, _, cx| cx.defer(move |cx| workspace::detach(id, cx)),
            )
        }
    }

    /// 동시 입력 중임을 알리는 띠입니다.
    fn broadcast_band(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let excluded = store(cx).broadcast.as_ref()?;
        if !self.live.read(cx).is_terminal() {
            return None;
        }
        let included = !excluded.contains(&self.id);
        let count = store(cx).lives.iter().filter(|(id, l)| !excluded.contains(id) && l.read(cx).is_terminal()).count();
        let id = self.id;
        let theme = cx.theme();
        let (bg, fg) = if included { (theme.danger, theme.danger_foreground) } else { (theme.muted, theme.muted_foreground) };
        let text = if included {
            format!("터미널 {count}개에 동시 입력 중 (Esc: 중지)")
        } else {
            "동시 입력에서 제외한 터미널입니다.".into()
        };
        let toggle = move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            if let Some(excluded) = &mut cx.global_mut::<Store>().broadcast
                && !excluded.remove(&id)
            {
                excluded.insert(id);
            }
        };
        let link = |name: &'static str, label: &'static str| {
            div().id(name).px_2().rounded_sm().border_1().border_color(fg.opacity(0.6)).cursor_pointer().child(label)
        };
        Some(
            h_flex()
                .flex_none()
                .px_3()
                .py_1()
                .gap_2()
                .text_xs()
                .bg(bg)
                .text_color(fg)
                .child(Icon::new(IconName::RadioTower).xsmall())
                .child(div().flex_1().min_w_0().truncate().child(text))
                .child(link("target", if included { "이 터미널 제외" } else { "이 터미널 포함" }).on_click(toggle))
                .child(link("stop-broadcast", "모두 중지").on_click(|_, _, cx| cx.global_mut::<Store>().broadcast = None)),
        )
    }

    /// 연결 중이거나 끊겼을 때의 안내입니다.
    fn notice(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let live = self.live.read(cx);
        let (title, detail) = match &live.link {
            Link::Connected => return None,
            Link::Connecting => (format!("{}에 연결하고 있습니다.", live.target.address()), None),
            Link::Reconnecting(text) => (text.clone(), None),
            Link::Ended(_) if live.needs_login => ("로그인 정보가 없어 아직 연결하지 않았습니다.".to_owned(), None),
            Link::Ended(None) => ("연결이 끝났습니다.".to_owned(), None),
            Link::Ended(Some(reason)) => ("연결하지 못했거나 연결이 끊겼습니다.".to_owned(), Some(reason.clone())),
        };
        let ended = !live.is_open();
        let relogin = live.can_log_in_again() && !live.needs_login;
        let again = match (live.needs_login, live.is_terminal()) {
            (true, true) => "로그인 (Enter)",
            (true, false) => "로그인",
            (false, true) => "다시 연결 (Enter)",
            (false, false) => "다시 연결",
        };
        let id = self.id;
        Some(
            h_flex().absolute().bottom_3().left_0().right_0().justify_center().child(
                v_flex()
                    .occlude()
                    .max_w(relative(0.9))
                    .p_3()
                    .gap_2()
                    .rounded(cx.theme().radius_lg)
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().popover)
                    .text_color(cx.theme().popover_foreground)
                    .shadow_lg()
                    .child(div().text_sm().child(title))
                    .children(detail.map(|d| div().text_xs().text_color(cx.theme().muted_foreground).child(d)))
                    .child(
                        h_flex()
                            .gap_2()
                            .when(ended, |row| {
                                row.child(
                                    Button::new("reconnect")
                                        .small()
                                        .primary()
                                        .label(again)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            window.focus(&this.focus, cx);
                                            live::reconnect(&this.live, window, cx);
                                        })),
                                )
                            })
                            .when(relogin, |row| {
                                row.child(Button::new("relogin").small().label("로그인 정보 다시 입력").on_click(
                                    cx.listener(|this, _, window, cx| live::ask_login(&this.live, window, cx)),
                                ))
                            })
                            .child(
                                Button::new("dismiss")
                                    .small()
                                    .label(if ended { "탭 닫기" } else { "취소" })
                                    .on_click(move |_, _, cx| cx.defer(move |cx| workspace::close_now(id, cx))),
                            ),
                    ),
            ),
        )
    }
}

impl EntityInputHandler for SessionPanel {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let text: Vec<u16> = self.marked.as_deref().unwrap_or_default().encode_utf16().collect();
        let range = range.start.min(text.len())..range.end.min(text.len());
        actual.replace(range.clone());
        Some(String::from_utf16_lossy(&text[range]))
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let end = self.marked.as_deref().map_or(0, |m| m.encode_utf16().count());
        Some(UTF16Selection { range: end..end, reversed: false })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|m| 0..m.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = None;
        if !text.is_empty() {
            self.type_into(cx, |live| live.session.text(text));
        }
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = (!text.is_empty()).then(|| text.to_owned());
        cx.notify();
    }

    /// 조합 창과 후보 창이 커서 자리에 뜨게 합니다. 조합 중인 글자는 두 칸을 씁니다.
    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let m = self.metrics.as_ref()?;
        let cursor = self.live.read(cx).session.terminal()?.cursor()?;
        Some(Bounds::new(m.at(self.area.origin, cursor.row, cursor.col + range.start * 2), m.cell))
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }

    /// 원격 화면에서는 로컬 IME를 끕니다. 한/영과 한자는 원격에서 처리합니다.
    fn accepts_text_input(&self, _: &mut Window, cx: &mut Context<Self>) -> bool {
        self.live.read(cx).is_terminal()
    }
}

impl EventEmitter<PanelEvent> for SessionPanel {}

impl Focusable for SessionPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl BasePanel for SessionPanel {
    fn panel_name(&self) -> &'static str {
        "session"
    }

    /// 탭의 닫기 단추는 확인을 거치도록 직접 그립니다.
    fn closable(&self, _: &App) -> bool {
        false
    }

    fn set_active(&mut self, active: bool, window: &mut Window, cx: &mut Context<Self>) {
        if active {
            window.focus(&self.focus, cx);
        }
    }

    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        state.info = PanelInfo::panel(serde_json::json!({ "session": self.id }));
        state
    }
}

impl Panel for SessionPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let live = self.live.read(cx);
        let protocol = live.protocol();
        let id = self.id;
        let panel = cx.weak_entity();
        let bell = live.bell.then(|| Icon::new(IconName::Bell).xsmall().text_color(cx.theme().warning));
        let recording = live.session.recorder().map(|_| Icon::new(IconName::Disc).xsmall().text_color(cx.theme().danger));
        let mut tip = vec![format!("{}  {}", live.name, live.target.address())];
        tip.extend(live.session.terminal().and_then(|t| t.title()).map(|title| format!("프로그램 제목: {title}")));
        tip.extend(live.bell.then(|| "보지 않는 동안 벨이 울렸습니다.".into()));
        tip.extend(recording.is_some().then(|| "출력을 파일로 기록하고 있습니다.".into()));
        let tip = tip.join("\n");
        h_flex()
            .id(("tab", id))
            // 탭의 가장자리를 눌러도 메뉴가 열리게 라이브러리가 둔 여백까지 넓힙니다.
            .px_3()
            .mx(-rems(0.75))
            .h(rems(1.875))
            .gap_2()
            // 설명이 메뉴를 가리지 않게 합니다.
            .when(!self.menu_open, |tab| tab.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx)))
            .child(paint::status_dot(live, cx))
            .child(Icon::new(theme::protocol_icon(protocol)).xsmall().text_color(theme::protocol_color(protocol, cx)))
            .child(div().max_w_48().truncate().child(live.name.clone()))
            .children(recording)
            .children(bell)
            .child(workspace::tab_close(id, move |window, cx| workspace::request_close(id, window, cx), cx))
            .on_mouse_down(MouseButton::Middle, move |_, window, cx| workspace::request_close(id, window, cx))
            .context_menu(move |menu, window, cx| {
                let set = |open: bool, panel: &WeakEntity<Self>, cx: &mut App| {
                    let _ = panel.update(cx, |panel, cx| {
                        panel.menu_open = open;
                        cx.notify();
                    });
                };
                set(true, &panel, cx);
                let closed = panel.clone();
                cx.subscribe(&cx.entity(), move |_, _, _: &DismissEvent, cx| set(false, &closed, cx)).detach();
                let entries = commands::tab(id, cx);
                menu_bar::fill(menu.min_w(px(200.)), entries, window, cx)
            })
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }

    fn toolbar_buttons(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Option<Vec<Button>> {
        self.live.read(cx).is_terminal().then(|| vec![self.full_button(), self.window_button()])
    }
}

impl Render for SessionPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow_full(window, cx);
        let this = cx.entity();
        let is_terminal = self.live.read(cx).is_terminal();
        let wants_mouse = self.live.read(cx).session.terminal().is_some_and(|t| t.wants_mouse());
        let selected = self.live.read(cx).session.terminal().is_some_and(|t| t.selected_text().is_some());
        let focused = self.focus.is_focused(window);
        let is_rdp = self.live.read(cx).protocol() == Protocol::Rdp && self.live.read(cx).is_connected();
        let on = |down: bool, button: MouseButton| (down, button);
        let release = |(_, button): (bool, MouseButton)| {
            cx.listener(move |this: &mut Self, e: &MouseUpEvent, _, cx| {
                this.mouse(button, false, (e.position, e.modifiers), cx)
            })
        };
        let link = self.link(cx);
        let screen = div()
            .id("screen")
            .size_full()
            .relative()
            .overflow_hidden()
            .on_any_mouse_down(cx.listener(|this, e: &MouseDownEvent, window, cx| {
                window.focus(&this.focus, cx);
                this.mouse(e.button, true, (e.position, e.modifiers), cx);
            }))
            .on_mouse_up(MouseButton::Left, release(on(false, MouseButton::Left)))
            .on_mouse_up(MouseButton::Middle, release(on(false, MouseButton::Middle)))
            .on_mouse_up(MouseButton::Right, release(on(false, MouseButton::Right)))
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, e: &MouseUpEvent, _, cx| {
                    if this.selecting || this.scrolling {
                        this.mouse(MouseButton::Left, false, (e.position, e.modifiers), cx);
                    }
                }),
            )
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                this.hovering = *over;
                if !over {
                    this.point_at(None, Modifiers::default(), cx);
                }
            }))
            .when(link.is_some(), |s| s.cursor_pointer())
            .on_scroll(cx.listener(Self::scroll))
            .when(is_rdp, |s| {
                s.on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                    this.send_files(paths.paths(), window, cx);
                }))
            })
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        window.with_content_mask(Some(ContentMask { bounds }), |window| {
                            this.update(cx, |this, cx| this.paint(bounds, window, cx));
                        });
                    },
                )
                .size_full(),
            );
        // 프로그램이 마우스를 직접 쓰면 오른쪽 단추도 프로그램에 보냅니다.
        let screen = if is_terminal && !wants_mouse {
            let (focus, live) = (self.focus.clone(), self.live.clone());
            screen
                .context_menu(move |menu, _, cx| {
                    let file = live.read(cx).session.recorder().map(|r| r.path().to_owned());
                    let toggle = live.clone();
                    let (can_break, signals) = (live.read(cx).can_break(), live.read(cx).signals);
                    let lines = signals.map(|s| [("DTR", SerialLine::Dtr, Some(s.dtr)), ("RTS", SerialLine::Rts, s.rts)]);
                    let serial = live.clone();
                    menu.action_context(focus.clone())
                        .item(PopupMenuItem::new("복사").action(Box::new(Copy)).disabled(!selected))
                        .item(PopupMenuItem::new("붙여넣기").action(Box::new(Paste)))
                        .item(PopupMenuItem::new("찾기").action(Box::new(FindText)))
                        .separator()
                        .item(
                            PopupMenuItem::new(if file.is_some() { "출력 기록 중지" } else { "출력을 파일로 기록" })
                                .on_click(move |_, _, cx| toggle.update(cx, |live, cx| live.toggle_recording(cx))),
                        )
                        .when(file.is_some() || record::folder().is_dir(), |menu| {
                            menu.item(PopupMenuItem::new("기록 폴더 열기").on_click(move |_, _, cx| match &file {
                                Some(file) => cx.reveal_path(file),
                                None => cx.open_with_system(&record::folder()),
                            }))
                        })
                        .when(can_break, |menu| {
                            let live = serial.clone();
                            menu.separator().item(
                                PopupMenuItem::new("Break 보내기")
                                    .on_click(move |_, _, cx| live.read(cx).session.send_break()),
                            )
                        })
                        .map(|menu| {
                            lines.into_iter().flatten().fold(menu, |menu, (name, line, on)| {
                                let Some(on) = on else { return menu };
                                let live = serial.clone();
                                menu.item(
                                    PopupMenuItem::new(format!("{name} {}", if on { "끄기" } else { "켜기" }))
                                        .on_click(move |_, _, cx| live.read(cx).session.set_line(line, !on)),
                                )
                            })
                        })
                })
                .into_any_element()
        } else {
            screen.into_any_element()
        };
        let address = link.map(|link| {
            div()
                .absolute()
                .bottom_0()
                .left_0()
                .max_w(relative(0.9))
                .px_2()
                .py_0p5()
                .text_xs()
                .truncate()
                .bg(cx.theme().popover)
                .text_color(cx.theme().popover_foreground)
                .border_1()
                .border_color(cx.theme().border)
                .child(link.uri)
        });
        let find = self.find.as_ref().map(|(find, _)| div().absolute().top_1().right_4().child(find.clone()));
        let panel = v_flex()
            .size_full()
            .relative()
            .track_focus(&self.focus)
            .key_context("Session")
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::find))
            .on_modifiers_changed(cx.listener(|this, e: &ModifiersChangedEvent, _, cx| {
                this.point_at(this.hovering.then_some(this.over), e.modifiers, cx);
            }))
            .on_action(cx.listener(|this, _: &Tab, _, cx| this.send_key(Key::Tab, TermModifiers::default(), cx)))
            .on_action(cx.listener(|this, _: &BackTab, _, cx| {
                this.send_key(Key::Tab, TermModifiers { shift: true, ..Default::default() }, cx)
            }))
            .on_action(cx.listener(|this, _: &Interrupt, _, cx| {
                this.send_key(Key::Char { key: 'c', text: None }, TermModifiers { ctrl: true, ..Default::default() }, cx)
            }))
            .on_key_down(cx.listener(Self::key_down))
            .bg(if is_terminal { cx.theme().background } else { black() })
            // 전체 화면에서는 원격 화면의 크기가 모니터와 같아야 하므로 테두리와 띠를 두지 않습니다.
            .when(!self.full, |panel| {
                panel.border_1().border_color(if focused { cx.theme().ring.opacity(0.5) } else { transparent_black() })
            })
            .children(self.broadcast_band(cx))
            .when(!is_terminal && !self.full, |panel| panel.child(self.remote_bar(cx)))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .when(is_terminal, |area| area.children(paint::backdrop(cx)))
                    .child(div().size_full().when(is_terminal, |d| d.pl_1()).child(screen))
                    .children(address)
                    .children(self.notice(cx)),
            );
        // 찾기 띠의 키가 터미널로 가지 않도록 터미널 바깥에 둡니다.
        div().size_full().relative().child(panel).children(find).children(self.full_bar(cx))
    }
}

/// 연결 방식의 이름과 색을 함께 보여 줍니다.
pub fn protocol_badge(protocol: Protocol, cx: &App) -> Div {
    let tint = theme::protocol_color(protocol, cx);
    div().flex_none().px_1p5().rounded_sm().text_xs().text_color(tint).bg(tint.opacity(0.14)).child(protocol.label())
}
