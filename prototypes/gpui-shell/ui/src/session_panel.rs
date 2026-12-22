//! 세션 하나를 보여 주는 패널. 연결은 갖지 않고 SessionManager의 세션을 참조만 합니다.

use crate::{app, keyhook, keylog::KeyLog};
use gpui::{prelude::*, *};
use gpui_component::dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState};
use gpui_component::{ActiveTheme as _, IconName, Sizable as _, button::{Button, ButtonVariants as _}};
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;
use std::time::Instant;
use topos_proto_core::terminal::{CellView, Color as TermColor, Flags, NamedColor};
use topos_proto_core::{Input, MouseButton as RemoteButton, Session, Status, scene};

/// 자동 시험이 읽는 그리기 기록.
#[derive(Default)]
pub struct PaintLog {
    pub paints: u64,
    pub last_clock: u32,
    pub fresh: Vec<Instant>,
    pub latency: Vec<f64>,
    /// 터미널: 마지막으로 그린 화면의 글자.
    pub text: String,
    /// 터미널 캐럿과 조합 중 글자.
    pub caret: Option<Bounds<Pixels>>,
    pub marked: String,
    pub bounds: Bounds<Pixels>,
    /// 그리기 함수가 쓴 시간(ms).
    pub cost: Vec<f64>,
}

#[derive(Default)]
pub struct PaintLogs(pub HashMap<String, PaintLog>);
impl Global for PaintLogs {}

pub struct SessionPanel {
    pub session: Arc<Session>,
    focus: FocusHandle,
    marked: Option<String>,
    tiles: Vec<Option<Arc<RenderImage>>>,
    generation: u64,
    /// 원격 화면이 놓인 자리와 배율.
    fit: (Point<Pixels>, f32),
    grid: (u16, u16),
    cell: Size<Pixels>,
    caret: Option<Bounds<Pixels>>,
    hwnd: isize,
    _subs: Vec<Subscription>,
    _task: Task<()>,
}

impl Drop for SessionPanel {
    fn drop(&mut self) {
        keyhook::clear_target(self.hwnd, &self.session.id);
    }
}

impl SessionPanel {
    pub fn new(session: Arc<Session>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        // 새로 만들어진 패널은 이전 타일이 없으므로 전체를 다시 올립니다.
        session.screen.lock().unwrap().mark_all();
        let mut rev = session.subscribe();
        let task = cx.spawn(async move |this, cx| {
            while rev.changed().await.is_ok() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });
        let subs = vec![
            cx.on_blur(&focus, window, |this, window, cx| {
                keyhook::clear_target(app::hwnd(window), &this.session.id);
                cx.notify();
            }),
            cx.observe_window_activation(window, |this, window, _| {
                if !window.is_window_active() {
                    this.session.send(Input::ReleaseAll);
                }
            }),
        ];
        Self {
            session,
            focus,
            marked: None,
            tiles: vec![],
            generation: 0,
            fit: Default::default(),
            grid: (0, 0),
            cell: size(px(8.), px(16.)),
            caret: None,
            hwnd: 0,
            _subs: subs,
            _task: task,
        }
    }

    fn paint_remote(&mut self, bounds: Bounds<Pixels>, window: &mut Window) -> Option<u32> {
        let mut scr = self.session.screen.lock().unwrap();
        if scr.w <= 1 {
            return None;
        }
        let mut retired = vec![];
        if scr.generation != self.generation {
            self.generation = scr.generation;
            retired.extend(self.tiles.drain(..).flatten());
            self.tiles.resize(scr.cols * scr.rows, None);
            scr.mark_all();
        }
        for i in scr.take_dirty() {
            let (_, _, w, h) = scr.tile_rect(i);
            let img = image::RgbaImage::from_raw(w as u32, h as u32, scr.tile_pixels(i)).unwrap();
            let new = Arc::new(RenderImage::new([image::Frame::new(img)]));
            retired.extend(self.tiles[i].replace(new));
        }
        let clock = scene::read_clock(&scr.data, scr.w);
        let scale = (f32::from(bounds.size.width) / scr.w as f32).min(f32::from(bounds.size.height) / scr.h as f32);
        let ox = f32::from(bounds.origin.x) + (f32::from(bounds.size.width) - scr.w as f32 * scale) / 2.;
        let oy = f32::from(bounds.origin.y) + (f32::from(bounds.size.height) - scr.h as f32 * scale) / 2.;
        self.fit = (point(px(ox), px(oy)), scale);
        // 타일 경계를 장치 픽셀에 맞춰 틈이 보이지 않게 합니다.
        let dev = window.scale_factor();
        let edge = |o: f32, at: usize| px(((o + at as f32 * scale) * dev).round() / dev);
        for (i, img) in self.tiles.iter().enumerate() {
            let (x, y, w, h) = scr.tile_rect(i);
            let b = Bounds::from_corners(point(edge(ox, x), edge(oy, y)), point(edge(ox, x + w), edge(oy, y + h)));
            if let Some(img) = img {
                let _ = window.paint_image(b, b, Corners::default(), img.clone(), 0, false);
            }
        }
        drop(scr);
        for img in retired {
            let _ = window.drop_image(img);
        }
        clock
    }

    fn paint_terminal(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) -> String {
        let theme = cx.theme();
        let (fg, bg, dark) = (theme.foreground, theme.background, theme.is_dark());
        let size_px = theme.mono_font_size;
        let base = font(theme.mono_font_family.clone());
        let ts = window.text_system().clone();
        let id = ts.resolve_font(&base);
        let cw = ts.ch_advance(id, size_px).unwrap_or(px(8.));
        let lh = (size_px * 1.35).round();
        self.cell = size(cw, lh);
        let grid = (((bounds.size.width / cw) as u16).max(2), ((bounds.size.height / lh) as u16).max(1));
        if grid != self.grid {
            self.grid = grid;
            self.session.send(Input::Resize { cols: grid.0, rows: grid.1 });
        }
        window.paint_quad(fill(bounds, bg));
        let snap = self.session.term.as_ref().unwrap().snapshot();
        let color = |c: TermColor| color(c, fg, bg, dark);
        let style = |c: &CellView| {
            let (mut f, mut b) = (color(c.fg), color(c.bg));
            if c.flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut f, &mut b);
            }
            (f, b, c.flags & (Flags::BOLD | Flags::ITALIC | Flags::UNDERLINE | Flags::WIDE_CHAR))
        };
        let mut text = String::new();
        for (r, row) in snap.rows.iter().enumerate() {
            let y = bounds.origin.y + lh * r as f32;
            let mut i = 0;
            while i < row.len() {
                if row[i].flags.contains(Flags::WIDE_CHAR_SPACER) {
                    i += 1;
                    continue;
                }
                // 같은 모양의 칸을 묶어 한 번에 그립니다. 전각 글자는 두 칸 폭으로 따로 묶습니다.
                let st = style(&row[i]);
                let wide = st.2.contains(Flags::WIDE_CHAR);
                let (start, mut s) = (i, String::new());
                while i < row.len() {
                    let c = &row[i];
                    if c.flags.contains(Flags::WIDE_CHAR_SPACER) {
                        i += 1;
                        continue;
                    }
                    if style(c) != st {
                        break;
                    }
                    s.push(if c.c == '\0' || c.c == '\t' { ' ' } else { c.c });
                    s.extend(&c.zerowidth);
                    i += 1;
                }
                let x = bounds.origin.x + cw * start as f32;
                if st.1 != bg {
                    window.paint_quad(fill(Bounds::new(point(x, y), size(cw * (i - start) as f32, lh)), st.1));
                }
                text.push_str(&s);
                if s.trim().is_empty() {
                    continue;
                }
                let run = TextRun {
                    len: s.len(),
                    font: Font {
                        weight: if st.2.contains(Flags::BOLD) { FontWeight::BOLD } else { FontWeight::NORMAL },
                        style: if st.2.contains(Flags::ITALIC) { FontStyle::Italic } else { FontStyle::Normal },
                        ..base.clone()
                    },
                    color: st.0,
                    background_color: None,
                    underline: st.2.contains(Flags::UNDERLINE).then(|| UnderlineStyle { thickness: px(1.), color: None, wavy: false }),
                    strikethrough: None,
                };
                let step = if wide { cw * 2. } else { cw };
                let line = ts.shape_line(s.into(), size_px, &[run], Some(step));
                let _ = line.paint(point(x, y), lh, TextAlign::Left, None, window, cx);
            }
            while text.ends_with(' ') {
                text.pop();
            }
            text.push('\n');
        }
        self.caret = snap.cursor.map(|(r, c)| {
            Bounds::new(point(bounds.origin.x + cw * c as f32, bounds.origin.y + lh * r as f32), size(cw, lh))
        });
        if let Some(caret) = self.caret {
            if let Some(m) = self.marked.clone() {
                // 조합 중인 글자는 PTY로 보내지 않고 캐럿 자리에 겹쳐 그립니다.
                let n = m.chars().count() as f32;
                let run = TextRun {
                    len: m.len(),
                    font: base,
                    color: fg,
                    background_color: None,
                    underline: Some(UnderlineStyle { thickness: px(1.), color: Some(fg), wavy: false }),
                    strikethrough: None,
                };
                window.paint_quad(fill(Bounds::new(caret.origin, size(cw * 2. * n, lh)), cx.theme().secondary));
                let line = ts.shape_line(m.into(), size_px, &[run], Some(cw * 2.));
                let _ = line.paint(caret.origin, lh, TextAlign::Left, None, window, cx);
            } else if self.focus.is_focused(window) {
                window.paint_quad(fill(caret, fg.opacity(0.5)));
            } else {
                window.paint_quad(outline(caret, fg.opacity(0.5), BorderStyle::Solid));
            }
        }
        text
    }

    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let t = Instant::now();
        // GPUI의 포커스 이벤트는 창이 활성일 때만 오므로, 그릴 때의 포커스 상태로 키를 받을 세션을 정합니다.
        let h = app::hwnd(window);
        if self.focus.is_focused(window) {
            if self.session.is_terminal() {
                keyhook::clear_window(h);
            } else {
                keyhook::set_target(h, &self.session);
            }
        } else {
            keyhook::clear_target(h, &self.session.id);
        }
        self.hwnd = h;
        let (mut clock, mut text) = (None, None);
        if self.session.is_terminal() {
            text = Some(self.paint_terminal(bounds, window, cx));
            window.handle_input(&self.focus, ElementInputHandler::new(bounds, cx.entity()), cx);
        } else {
            clock = self.paint_remote(bounds, window);
        }
        let (id, caret, marked) = (self.session.id.clone(), self.caret, self.marked.clone().unwrap_or_default());
        let log = cx.default_global::<PaintLogs>().0.entry(id).or_default();
        log.paints += 1;
        log.caret = caret;
        log.marked = marked;
        log.bounds = bounds;
        log.cost.push(t.elapsed().as_secs_f64() * 1e3);
        if let Some(text) = text {
            log.text = text;
        }
        if let Some(c) = clock
            && c != log.last_clock
        {
            log.last_clock = c;
            log.fresh.push(Instant::now());
            log.latency.push(scene::now_ms().wrapping_sub(c) as f64);
        }
    }

    fn remote_pos(&self, p: Point<Pixels>) -> (u16, u16) {
        let s = self.session.screen.lock().unwrap();
        let f = |v: Pixels, max: usize| (f32::from(v) / self.fit.1.max(0.001)).clamp(0., max.max(1) as f32 - 1.) as u16;
        (f(p.x - self.fit.0.x, s.w), f(p.y - self.fit.0.y, s.h))
    }

    fn mouse_button(&mut self, b: MouseButton, down: bool, p: Point<Pixels>) {
        if self.session.is_terminal() {
            return;
        }
        let button = match b {
            MouseButton::Left => RemoteButton::Left,
            MouseButton::Middle => RemoteButton::Middle,
            MouseButton::Right => RemoteButton::Right,
            _ => return,
        };
        let (x, y) = self.remote_pos(p);
        self.session.send(Input::MouseMove { x, y });
        self.session.send(Input::MouseButton { button, down });
    }

    fn key_down(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.session.is_terminal() {
            return;
        }
        let m = e.keystroke.modifiers;
        let k = e.keystroke.key.as_str();
        let seq: Option<Vec<u8>> = match k {
            "enter" => Some(b"\r".into()),
            "backspace" => Some(b"\x7f".into()),
            "tab" => Some(if m.shift { b"\x1b[Z".into() } else { b"\t".into() }),
            "escape" => Some(b"\x1b".into()),
            "up" => Some(b"\x1b[A".into()),
            "down" => Some(b"\x1b[B".into()),
            "right" => Some(b"\x1b[C".into()),
            "left" => Some(b"\x1b[D".into()),
            "home" => Some(b"\x1b[H".into()),
            "end" => Some(b"\x1b[F".into()),
            "pageup" => Some(b"\x1b[5~".into()),
            "pagedown" => Some(b"\x1b[6~".into()),
            "delete" => Some(b"\x1b[3~".into()),
            "insert" => Some(b"\x1b[2~".into()),
            _ if m.control && !m.alt && k.len() == 1 && k.as_bytes()[0].is_ascii_alphabetic() => {
                Some(vec![k.as_bytes()[0].to_ascii_lowercase() & 0x1f])
            }
            _ => None,
        };
        // 나머지 글자는 WM_CHAR/IME를 거쳐 replace_text_in_range로 옵니다.
        if let Some(b) = seq {
            self.session.send(Input::Bytes(b));
            cx.stop_propagation();
        }
    }
}

const ANSI: [u32; 16] = [
    0x2e3436, 0xcc4444, 0x4e9a06, 0xb58900, 0x3465a4, 0x8a5a9e, 0x069a9a, 0xc0c4bc, 0x7a7d78, 0xef5a5a, 0x73c936,
    0xe0c040, 0x729fcf, 0xad7fa8, 0x34e2e2, 0xf2f2f0,
];

fn color(c: TermColor, fg: Hsla, bg: Hsla, dark: bool) -> Hsla {
    let idx = |i: usize| -> Hsla {
        match i {
            0..16 => rgb(ANSI[i]).into(),
            16..232 => {
                let i = i - 16;
                let v = |n: usize| if n == 0 { 0 } else { 55 + n as u32 * 40 };
                rgb(v(i / 36) << 16 | v(i / 6 % 6) << 8 | v(i % 6)).into()
            }
            _ => rgb((8 + (i.min(255) as u32 - 232) * 10) * 0x010101).into(),
        }
    };
    match c {
        TermColor::Spec(c) => rgb((c.r as u32) << 16 | (c.g as u32) << 8 | c.b as u32).into(),
        TermColor::Indexed(i) => idx(i as usize),
        TermColor::Named(n) => match n {
            NamedColor::Foreground | NamedColor::BrightForeground => fg,
            NamedColor::Background => bg,
            // 밝은 테마에서 흰 글자가 사라지지 않게 합니다.
            NamedColor::White | NamedColor::BrightWhite if !dark => fg,
            n if (n as usize) < 16 => idx(n as usize),
            _ => fg.opacity(0.7),
        },
    }
}

impl EntityInputHandler for SessionPanel {
    fn text_for_range(&mut self, r: Range<usize>, actual: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        let u: Vec<u16> = self.marked.as_deref().unwrap_or("").encode_utf16().collect();
        let r = r.start.min(u.len())..r.end.min(u.len());
        actual.replace(r.clone());
        Some(String::from_utf16_lossy(&u[r]))
    }
    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let n = self.marked.as_deref().map_or(0, |m| m.encode_utf16().count());
        Some(UTF16Selection { range: n..n, reversed: false })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|m| 0..m.encode_utf16().count())
    }
    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }
    fn replace_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        if !text.is_empty() {
            self.session.send(Input::Bytes(text.as_bytes().to_vec()));
        }
        cx.notify();
    }
    fn replace_and_mark_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, _: Option<Range<usize>>, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = (!text.is_empty()).then(|| text.to_string());
        cx.notify();
    }
    fn bounds_for_range(&mut self, r: Range<usize>, _: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        // 조합 창과 후보 창이 캐럿 자리에 뜨게 합니다. 조합 글자는 두 칸 폭입니다.
        let mut b = self.caret?;
        b.origin.x += self.cell.width * 2. * r.start as f32;
        Some(b)
    }
    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
    fn accepts_text_input(&self, _: &mut Window, _: &mut Context<Self>) -> bool {
        self.session.is_terminal()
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
    /// 배치 파일에는 세션 ID만 남깁니다. 주소와 비밀번호는 저장하지 않습니다.
    fn dump(&self, _: &App) -> PanelState {
        let mut s = PanelState::new(self.panel_name());
        s.info = PanelInfo::panel(serde_json::json!({ "session": self.session.id }));
        s
    }
}
impl Panel for SessionPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let mark = match self.session.status() {
            Status::Connecting => "…",
            Status::Connected => "●",
            Status::Closed(_) => "×",
        };
        format!("{mark} {}", self.session.id)
    }
    fn inner_padding(&self, _: &App) -> bool {
        false
    }
    fn toolbar_buttons(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<Vec<Button>> {
        let id = self.session.id.clone();
        Some(vec![
            Button::new("detach").icon(IconName::ExternalLink).xsmall().ghost().tooltip("별도 창으로 분리").on_click(move |_, _, cx| {
                let id = id.clone();
                cx.defer(move |cx| app::detach(&id, cx));
            }),
        ])
    }
}

impl Render for SessionPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        let focused = self.focus.is_focused(window);
        let status = self.session.status();
        div()
            .id("session")
            .size_full()
            .relative()
            .track_focus(&self.focus)
            .bg(if self.session.is_terminal() { cx.theme().background } else { gpui::black() })
            .border_1()
            .border_color(if focused { cx.theme().ring } else { gpui::transparent_black() })
            .on_key_down(cx.listener(Self::key_down))
            .on_any_mouse_down(cx.listener(|this, e: &MouseDownEvent, window, cx| {
                window.focus(&this.focus, cx);
                this.mouse_button(e.button, true, e.position);
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, e: &MouseUpEvent, _, _| this.mouse_button(e.button, false, e.position)))
            .on_mouse_up(MouseButton::Right, cx.listener(|this, e: &MouseUpEvent, _, _| this.mouse_button(e.button, false, e.position)))
            .on_mouse_up(MouseButton::Middle, cx.listener(|this, e: &MouseUpEvent, _, _| this.mouse_button(e.button, false, e.position)))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, _| {
                if !this.session.is_terminal() {
                    let (x, y) = this.remote_pos(e.position);
                    this.session.send(Input::MouseMove { x, y });
                }
            }))
            .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| {
                let d = f32::from(e.delta.pixel_delta(this.cell.height).y);
                match &this.session.term {
                    Some(t) => {
                        t.scroll((d / f32::from(this.cell.height)).round() as i32);
                        cx.notify();
                    }
                    None => this.session.send(Input::Wheel { delta: if d > 0. { 120 } else { -120 } }),
                }
            }))
            .child(
                canvas(|_, _, _| (), move |bounds, _, window, cx| {
                    window.with_content_mask(Some(ContentMask { bounds }), |window| {
                        this.update(cx, |this, cx| this.paint(bounds, window, cx));
                    });
                })
                .size_full(),
            )
            .when_some(cx.try_global::<KeyLog>().filter(|_| !self.session.is_terminal()), |d, log| {
                let feed = log.0.get(&self.session.id);
                let (down, up) = feed.map_or((0, 0), |f| (f.down, f.up));
                d.child(
                    div()
                        .absolute()
                        .bottom_4()
                        .left_4()
                        .p_3()
                        .rounded_md()
                        .bg(gpui::black().opacity(0.8))
                        .text_color(gpui::white())
                        .child(format!("서버가 받은 키: 누름 {down}회, 뗌 {up}회"))
                        .children(feed.into_iter().flat_map(|f| f.recent.iter().cloned()).map(|l| div().child(l)))
                        .when(!focused, |d| d.child("화면을 클릭한 뒤 키를 누르십시오.")),
                )
            })
            .when(status != Status::Connected, |d| {
                d.child(div().absolute().top_4().left_4().text_color(cx.theme().muted_foreground).child(match status {
                    Status::Closed(e) => format!("연결 끊김: {e}"),
                    _ => "연결 중…".into(),
                }))
            })
    }
}
