// SPDX-License-Identifier: MIT OR Apache-2.0

//! 설정 탭입니다. 왼쪽에서 분류를 고르거나 검색하고, 바꾸면 바로 저장합니다.

use gpui::{prelude::*, *};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::dock::{BasePanel, Panel, PanelEvent};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::notification::Notification;
use gpui_component::select::{SearchableVec, Select, SelectEvent, SelectState};
use gpui_component::switch::Switch;
use gpui_component::{ActiveTheme as _, Icon, IndexPath, Selectable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName;
use topos_core::files::data_dir;
use topos_core::profile::Protocol;
use topos_core::settings::save_settings;
use topos_core::vault::Entry;
use topos_terminal::Terminal;

use crate::options::{Changed, FIELDS, OptionsForm, setting_row};
use crate::paint::{self, Metrics};
use crate::store::{Prefs, Store, change_prefs, store};
use crate::{dialogs, theme, workspace};

const FONT_SIZES: std::ops::RangeInclusive<f32> = 8.0..=32.0;
const STRENGTHS: std::ops::RangeInclusive<u8> = 5..=60;

const SAMPLE: &str = "\x1b[1;32muser@server\x1b[0m:\x1b[1;34m~/작업\x1b[0m$ ls --color\r\n\
\x1b[34mdocs\x1b[0m  \x1b[32mrun.sh\x1b[0m  \x1b[31mbackup.tar.gz\x1b[0m  \x1b[33m설정.toml\x1b[0m\r\n\
\x1b[7m 반전 \x1b[0m \x1b[1m굵게\x1b[0m \x1b[4m밑줄\x1b[0m \x1b[35m보라\x1b[0m \x1b[36m청록\x1b[0m\r\n$ ";

#[derive(Clone, Copy, PartialEq)]
enum Category {
    Look,
    Terminal,
    Behavior,
    Passwords,
    Protocol(Protocol),
    VncTuning,
    About,
}

impl Category {
    const ALL: [Self; 10] = [
        Self::Look,
        Self::Terminal,
        Self::Behavior,
        Self::Passwords,
        Self::Protocol(Protocol::Ssh),
        Self::Protocol(Protocol::Rdp),
        Self::Protocol(Protocol::Vnc),
        Self::Protocol(Protocol::Serial),
        Self::VncTuning,
        Self::About,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Look => "테마와 배경",
            Self::Terminal => "터미널",
            Self::Behavior => "동작",
            Self::Passwords => "저장한 비밀번호",
            Self::Protocol(p) => p.label(),
            Self::VncTuning => "VNC 성능",
            Self::About => "정보",
        }
    }

    fn icon(self) -> IconName {
        match self {
            Self::Look => IconName::Palette,
            Self::Terminal => IconName::SquareTerminal,
            Self::Behavior => IconName::SlidersHorizontal,
            Self::Passwords => IconName::KeyRound,
            Self::Protocol(p) => theme::protocol_icon(p),
            Self::VncTuning => IconName::Gauge,
            Self::About => IconName::Info,
        }
    }
}

struct Row {
    category: Category,
    label: SharedString,
    help: String,
    control: AnyElement,
}

pub struct SettingsView {
    focus: FocusHandle,
    category: Category,
    search: Entity<InputState>,
    options: Entity<OptionsForm>,
    font: Entity<SelectState<SearchableVec<SharedString>>>,
    sample: Terminal,
    /// 자격 증명 관리자에 보관한 항목입니다. 분류를 고를 때 다시 읽습니다.
    kept: Vec<Entry>,
    _subs: Vec<Subscription>,
}

fn kept(cx: &App) -> Vec<Entry> {
    store(cx).vault.list().unwrap_or_else(|e| {
        log::warn!("보관한 비밀번호의 목록을 읽지 못했습니다: {e}");
        Vec::new()
    })
}

/// 설치된 글꼴 가운데 글자 폭이 모두 같은 것입니다. 모두 열어 봐야 하므로 한 번만 구합니다.
fn fixed_width_fonts(cx: &App) -> Vec<SharedString> {
    static FONTS: std::sync::OnceLock<Vec<SharedString>> = std::sync::OnceLock::new();
    let find = || {
        let text = cx.text_system();
        let fixed = |name: &String| {
            let id = text.resolve_font(&font(SharedString::from(name.clone())));
            // 없는 글꼴 대신 고른 것이면 이름이 다릅니다.
            let same = text.get_font_for_id(id).is_some_and(|f| f.family.as_ref() == name);
            let width = |c| text.advance(id, px(100.), c).ok().map(|size| size.width).filter(|w| *w > px(0.));
            same && width('i').is_some() && ['M', '0', '.'].iter().all(|c| width(*c) == width('i'))
        };
        // `@`로 시작하는 이름은 세로쓰기용입니다.
        let names = text.all_font_names().into_iter().filter(|name| !name.starts_with(['@', '.']) && fixed(name));
        names.map(SharedString::from).collect()
    };
    FONTS.get_or_init(find).clone()
}

impl SettingsView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let settings = store(cx).settings.clone();
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("설정 찾기"));
        let options = cx.new(|cx| OptionsForm::new(settings, window, cx));
        let fonts = fixed_width_fonts(cx);
        let chosen = store(cx).prefs.terminal_font.clone().map_or(paint::FONT.into(), SharedString::from);
        let at = fonts.iter().position(|f| *f == chosen).map(IndexPath::new);
        let font = cx.new(|cx| SelectState::new(SearchableVec::new(fonts), at, window, cx).searchable(true));
        let subs = vec![
            cx.subscribe_in(&font, window, |_, _, event: &SelectEvent<SearchableVec<SharedString>>, window, cx| {
                let SelectEvent::Confirm(name) = event;
                let name = name.as_ref().filter(|name| *name != paint::FONT).map(|name| name.to_string());
                Self::change(window, cx, |p| p.terminal_font = name);
            }),
            cx.observe_global::<Store>(|_, cx| cx.notify()),
            cx.observe(&options, |_, _, cx| cx.notify()),
            cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    cx.notify();
                }
            }),
            cx.subscribe_in(&options, window, |_, options, _: &Changed, window, cx| {
                let data = options.read(cx).data.clone();
                let result = save_settings(&data);
                cx.global_mut::<Store>().settings = data;
                dialogs::report(result, window, cx);
            }),
        ];
        let mut sample = Terminal::new(4, 60);
        let _ = sample.advance(SAMPLE.as_bytes());
        Self { focus: cx.focus_handle(), category: Category::Look, search, options, font, sample, kept: kept(cx), _subs: subs }
    }

    fn change(window: &mut Window, cx: &mut App, change: impl FnOnce(&mut Prefs)) {
        let result = change_prefs(cx, change);
        dialogs::report(result, window, cx);
        crate::apply_look(cx);
    }

    /// 고른 항목을 지우고 목록을 다시 읽습니다.
    fn forget(&mut self, entry: &Entry, window: &mut Window, cx: &mut Context<Self>) {
        let result = store(cx).vault.remove(entry);
        self.kept = kept(cx);
        if let Err(e) = result {
            window.push_notification(Notification::error(e).title("비밀번호를 지우지 못했습니다"), cx);
        }
        cx.notify();
    }

    fn choose_background(window: &mut Window, cx: &mut App) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("배경 이미지 선택".into()),
        });
        window
            .spawn(cx, async move |cx| {
                let Ok(Ok(Some(paths))) = chosen.await else { return };
                let _ = cx.update(|window, cx| Self::change(window, cx, |p| p.background_image = paths.into_iter().next()));
            })
            .detach();
    }

    fn choose_editor(window: &mut Window, cx: &mut App) {
        let options = PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("편집기 선택".into()) };
        let chosen = cx.prompt_for_paths(options);
        window
            .spawn(cx, async move |cx| {
                let Ok(Ok(Some(paths))) = chosen.await else { return };
                let _ = cx.update(|window, cx| Self::change(window, cx, |p| p.editor = paths.into_iter().next()));
            })
            .detach();
    }

    fn rows(&self, cx: &mut Context<Self>) -> Vec<Row> {
        let prefs = store(cx).prefs.clone();
        // 줄이기, 지금 값, 늘리기 순서로 둡니다.
        let stepper = |name: &'static str, value: String, step: fn(&mut Prefs, i8)| {
            let button = |icon, by: i8| {
                Button::new(SharedString::from(format!("{name}{by}")))
                    .small()
                    .icon(icon)
                    .on_click(move |_, window, cx| Self::change(window, cx, |p| step(p, by)))
            };
            h_flex()
                .gap_2()
                .child(button(IconName::Minus, -1))
                .child(div().w_12().text_center().text_sm().child(value))
                .child(button(IconName::Plus, 1))
                .into_any_element()
        };
        let row = |category, label: &'static str, help: &str, control: AnyElement| Row { category, label: SharedString::from(label), help: help.into(), control };
        let themes = h_flex().flex_wrap().justify_end().gap_1().children(theme::names(cx).into_iter().map(|name| {
            let chosen = name.clone();
            Button::new(name.clone()).small().selected(prefs.theme == name.as_ref()).label(name).on_click(
                move |_, window, cx| Self::change(window, cx, |p| p.theme = chosen.to_string()),
            )
        }));
        let image = h_flex()
            .gap_1()
            .child(Button::new("choose").small().icon(IconName::Image).label("이미지 선택").on_click(
                |_, window, cx| Self::choose_background(window, cx),
            ))
            .when(prefs.background_image.is_some(), |d| {
                d.child(Button::new("remove").small().ghost().label("지우기").on_click(|_, window, cx| {
                    Self::change(window, cx, |p| p.background_image = None);
                }))
            });
        let image_help = prefs.background_image.as_ref().map(|p| p.display().to_string());
        let mut rows = vec![
            row(
                Category::Look,
                "테마",
                "자료 폴더의 themes 폴더에 JSON 파일을 넣으면 여기에 추가됩니다. 앱을 다시 시작해야 합니다.",
                themes.into_any_element(),
            ),
            row(
                Category::Look,
                "터미널 배경 이미지",
                image_help.as_deref().unwrap_or("터미널 뒤에 이미지를 깝니다."),
                image.into_any_element(),
            ),
        ];
        if prefs.background_image.is_some() {
            rows.push(row(
                Category::Look,
                "배경 이미지 진하기",
                "진하면 글자가 잘 안 보일 수 있습니다.",
                stepper("strength", format!("{}%", prefs.background_strength), |p, by| {
                    p.background_strength =
                        p.background_strength.saturating_add_signed(by * 5).clamp(*STRENGTHS.start(), *STRENGTHS.end());
                }),
            ));
        }
        let font = h_flex()
            .gap_1()
            .child(div().w(px(220.)).child(Select::new(&self.font).small().search_placeholder("글꼴 찾기")))
            .when(prefs.terminal_font.is_some(), |d| {
                d.child(Button::new("default-font").small().ghost().label("기본값").on_click(cx.listener(|this, _, window, cx| {
                    Self::change(window, cx, |p| p.terminal_font = None);
                    this.font.update(cx, |font, cx| font.set_selected_value(&paint::FONT.into(), window, cx));
                })))
            });
        rows.push(row(
            Category::Terminal,
            "글꼴",
            "이 PC에 설치된 고정폭 글꼴입니다. 글꼴에 없는 글자는 기본 글꼴(D2Coding)로 표시합니다.",
            font.into_any_element(),
        ));
        rows.push(row(
            Category::Terminal,
            "글자 크기",
            "열린 터미널에도 바로 적용합니다.",
            stepper("font", format!("{}", prefs.terminal_font_size), |p, by| {
                p.terminal_font_size = (p.terminal_font_size + f32::from(by)).clamp(*FONT_SIZES.start(), *FONT_SIZES.end());
            }),
        ));
        rows.push(row(
            Category::Behavior,
            "연결을 닫기 전에 확인",
            "연결 중인 탭을 닫거나 앱을 끝낼 때 묻습니다.",
            Switch::new("confirm")
                .checked(prefs.confirm_close)
                .on_click(|on: &bool, window, cx| {
                    let on = *on;
                    Self::change(window, cx, |p| p.confirm_close = on);
                })
                .into_any_element(),
        ));
        rows.push(row(
            Category::Behavior,
            "앱을 시작할 때 지난번 배치 열기",
            "묻지 않고 로그인할 수 있는 세션만 바로 연결하고, 나머지는 탭만 열어 둡니다. 끄면 시작 화면에서 열 수 있습니다.",
            Switch::new("restore-layout")
                .checked(prefs.restore_layout)
                .on_click(|on: &bool, window, cx| {
                    let on = *on;
                    Self::change(window, cx, |p| p.restore_layout = on);
                })
                .into_any_element(),
        ));
        rows.push(row(
            Category::Terminal,
            "여러 줄을 붙여넣기 전에 확인",
            "붙여넣은 줄이 바로 실행되는 셸에서만 묻습니다.",
            Switch::new("confirm-paste")
                .checked(prefs.confirm_paste)
                .on_click(|on: &bool, window, cx| {
                    let on = *on;
                    Self::change(window, cx, |p| p.confirm_paste = on);
                })
                .into_any_element(),
        ));
        let editor = h_flex()
            .gap_1()
            .child(Button::new("choose-editor").small().icon(IconName::SquarePen).label("프로그램 선택").on_click(
                |_, window, cx| Self::choose_editor(window, cx),
            ))
            .when(prefs.editor.is_some(), |d| {
                d.child(Button::new("default-editor").small().ghost().label("기본값").on_click(|_, window, cx| {
                    Self::change(window, cx, |p| p.editor = None);
                }))
            });
        let program = prefs.editor.as_ref().map_or("메모장".into(), |p| p.display().to_string());
        rows.push(row(
            Category::Behavior,
            "원격 파일을 편집할 프로그램",
            &format!("서버의 파일을 이 프로그램으로 열고, 저장하면 서버에 올립니다. 지금: {program}"),
            editor.into_any_element(),
        ));
        for (i, entry) in self.kept.iter().enumerate() {
            let (kind, account) = entry.label();
            let entry = entry.clone();
            let remove = Button::new(("forget", i)).small().label("지우기").on_click(
                cx.listener(move |this, _, window, cx| this.forget(&entry, window, cx)),
            );
            let control = remove.into_any_element();
            rows.push(Row { category: Category::Passwords, label: account.to_owned().into(), help: kind, control });
        }
        for (i, f) in FIELDS.iter().enumerate() {
            let control = self.options.update(cx, |form, cx| form.control(i, cx));
            let (category, help) = match f.protocols {
                _ if f.tuning => (Category::VncTuning, f.help.to_owned()),
                [one] => (Category::Protocol(*one), f.help.to_owned()),
                shared if shared.contains(&Protocol::Rdp) => {
                    (Category::Behavior, format!("새로 만드는 세션의 기본값입니다. {}", f.help))
                }
                _ => (Category::Terminal, format!("새로 만드는 세션의 기본값입니다. {}", f.help)),
            };
            rows.push(row(category, f.label, &help, control));
        }
        let version = div().text_sm().child(env!("CARGO_PKG_VERSION")).into_any_element();
        rows.push(row(Category::About, "버전", "", version));
        let folder = data_dir();
        let help = format!("설정, 세션 목록, 로그, 출력 기록이 있습니다. {}", folder.display());
        let open = Button::new("data-folder").small().icon(IconName::FolderOpen).label("열기");
        let open = open.on_click(move |_, _, cx| cx.open_with_system(&folder)).into_any_element();
        rows.push(row(Category::About, "자료 폴더", &help, open));
        // 설치 프로그램이 넣는 파일입니다. 설치하지 않고 실행했으면 없습니다.
        let exe = std::env::current_exe().unwrap_or_default();
        let notices = exe.with_file_name("licenses").join("THIRD-PARTY-NOTICES.txt");
        if notices.is_file() {
            let open = Button::new("notices").small().icon(IconName::FileText).label("열기");
            let open = open.on_click(move |_, _, cx| cx.open_with_system(&notices)).into_any_element();
            let help = "이 앱에 들어 있는 라이브러리의 목록과 저작권 표시, 라이선스 원문입니다.";
            rows.push(row(Category::About, "오픈소스 라이선스", help, open));
        }
        rows
    }

    /// 버전과 자료 폴더를 보여 줍니다.
    pub fn show_about(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |search, cx| search.set_value("", window, cx));
        self.category = Category::About;
        cx.notify();
    }

    /// 지금 테마와 글자 크기로 그린 예시입니다.
    fn preview(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let palette = theme::terminal_palette(cx);
        if *self.sample.palette() != palette {
            self.sample.set_palette(palette);
        }
        let this = cx.entity();
        let font = px(store(cx).prefs.terminal_font_size);
        div()
            .relative()
            .h(font * 1.3 * 4. + px(24.))
            .rounded(cx.theme().radius_lg)
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .overflow_hidden()
            .children(paint::backdrop(cx))
            .child(
                div().size_full().p_3().child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, window, cx| {
                            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                                this.update(cx, |this, cx| {
                                    let m = Metrics::new(font, window, cx);
                                    paint::terminal(&this.sample, bounds.origin, &m, window, cx);
                                    paint::cursor(&this.sample, bounds.origin, &m, true, window);
                                });
                            });
                        },
                    )
                    .size_full(),
                ),
            )
    }
}

impl EventEmitter<PanelEvent> for SettingsView {}

impl Focusable for SettingsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl BasePanel for SettingsView {
    fn panel_name(&self) -> &'static str {
        "settings"
    }

    fn closable(&self, _: &App) -> bool {
        false
    }
}

impl Panel for SettingsView {
    fn title(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex().gap_2().child(Icon::new(IconName::Settings).xsmall()).child("설정").child(workspace::view_close(cx))
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }
}

impl Render for SettingsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.search.read(cx).value().trim().to_lowercase();
        let searching = !query.is_empty();
        let current = self.category;
        let shown: Vec<_> = self
            .rows(cx)
            .into_iter()
            .filter(|r| {
                let text = format!("{} {} {}", r.category.label(), r.label, r.help).to_lowercase();
                if searching { query.split_whitespace().all(|w| text.contains(w)) } else { r.category == current }
            })
            .collect();
        let with_preview = !searching && matches!(current, Category::Look | Category::Terminal);
        let preview = with_preview.then(|| self.preview(cx).into_any_element());
        let note = match current {
            Category::Passwords if !searching && self.kept.is_empty() => {
                Some("저장한 비밀번호가 없습니다. 접속할 때 저장을 고르면 여기에 표시합니다.")
            }
            Category::Passwords if !searching => {
                Some("Windows 자격 증명 관리자에 보관한 값입니다. 지우면 다음에 접속할 때 다시 묻습니다.")
            }
            Category::Protocol(_) if !searching => Some("새로 만드는 세션의 기본값입니다. 저장한 세션은 편집 창에서 따로 바꿉니다."),
            _ => None,
        };
        let title = if searching { format!("검색 결과 {}개", shown.len()) } else { current.label().to_owned() };
        let hover = cx.theme().list_hover;
        h_flex()
            .size_full()
            .items_stretch()
            .track_focus(&self.focus)
            .child(
                v_flex()
                    .flex_none()
                    .w(relative(0.3))
                    .min_w(px(110.))
                    .max_w(px(200.))
                    .p_2()
                    .gap_1()
                    .bg(cx.theme().sidebar)
                    .border_r_1()
                    .border_color(cx.theme().border)
                    .child(
                        div().pb_2().child(
                            Input::new(&self.search).small().cleanable(true).prefix(Icon::new(IconName::Search).xsmall()),
                        ),
                    )
                    .children(Category::ALL.map(|c| {
                        h_flex()
                            .id(c.label())
                            .px_2()
                            .py_1p5()
                            .gap_2()
                            .rounded(cx.theme().radius)
                            .text_sm()
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover))
                            .when(c == current && !searching, |d| d.bg(cx.theme().secondary_active))
                            .child(Icon::new(c.icon()).small())
                            .child(c.label())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.category = c;
                                this.kept = kept(cx);
                                this.search.update(cx, |input, cx| input.set_value("", window, cx));
                                cx.notify();
                            }))
                    })),
            )
            .child(
                div().id("settings").flex_1().min_w_0().overflow_y_scroll().child(
                    v_flex()
                        .max_w(px(760.))
                        .p_5()
                        .gap_3()
                        .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child(title))
                        .children(note.map(|n| div().text_sm().text_color(cx.theme().muted_foreground).child(n)))
                        .children(preview)
                        .child(v_flex().children(shown.into_iter().map(|r| {
                            let label = if searching { format!("{} · {}", r.category.label(), r.label).into() } else { r.label };
                            setting_row(label, r.help, r.control, cx)
                        }))),
                ),
            )
    }
}
