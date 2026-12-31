// SPDX-License-Identifier: MIT OR Apache-2.0

//! 연결 설정 입력란입니다. 세션 편집 창의 고급 설정과 설정 화면이 함께 씁니다.
//! 실제로 연결에 반영되는 항목만 넣습니다.

use gpui::{prelude::*, *};
use gpui_component::button::Button;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::switch::Switch;
use gpui_component::{ActiveTheme as _, Selectable as _, Sizable as _, h_flex, v_flex};
use topos_core::profile::Protocol;
use topos_core::settings::{SettingsData, SettingsTextKey as Text, SettingsToggleKey as Toggle};

pub enum Kind {
    Toggle(Toggle),
    Choice(Text, &'static [&'static str]),
    Number(Text, u32, u32),
    Free(Text),
    /// 파일의 경로이며 비워 둘 수 있습니다.
    File(Text),
}

pub struct Field {
    pub protocols: &'static [Protocol],
    pub kind: Kind,
    pub label: &'static str,
    pub help: &'static str,
    /// 성능 조정용 항목입니다. 설정 화면에서만 따로 묶어 보여 줍니다.
    pub tuning: bool,
}

const SSH: &[Protocol] = &[Protocol::Ssh];
const RDP: &[Protocol] = &[Protocol::Rdp];
const VNC: &[Protocol] = &[Protocol::Vnc];
const DESKTOP: &[Protocol] = &[Protocol::Rdp, Protocol::Vnc];
const SERIAL: &[Protocol] = &[Protocol::Serial];
const RECONNECT: &[Protocol] = &[Protocol::Rdp, Protocol::Vnc, Protocol::Serial];
const TELNET_SERIAL: &[Protocol] = &[Protocol::Telnet, Protocol::Serial];
const REMOTE_TEXT: &[Protocol] = &[Protocol::Ssh, Protocol::Telnet, Protocol::Serial];
const TEXT: &[Protocol] = &[Protocol::Ssh, Protocol::Telnet, Protocol::Serial, Protocol::Local];

const fn field(protocols: &'static [Protocol], kind: Kind, label: &'static str, help: &'static str) -> Field {
    Field { protocols, kind, label, help, tuning: false }
}

const fn tuning(key: Text, max: u32, label: &'static str, help: &'static str) -> Field {
    Field { protocols: VNC, kind: Kind::Number(key, 1, max), label, help, tuning: true }
}

/// [`FIELDS`]에서 개인키 파일의 위치입니다. 세션 편집 창에서는 기본 설정에 보여 줍니다.
pub const KEY_FILE: usize = 0;

const ENCODINGS: &[&str] = &["UTF-8", "EUC-KR", "Shift_JIS", "EUC-JP", "GB18030", "Big5", "windows-1252"];

pub const FIELDS: &[Field] = &[
    field(SSH, Kind::File(Text::SshKeyFile), "개인키 파일", "OpenSSH, PEM, PuTTY(.ppk) 형식을 씁니다. 지정하면 이 키만 씁니다."),
    field(SSH, Kind::Toggle(Toggle::SshUseAgent), "SSH agent 사용", "Windows OpenSSH, Bitwarden, 1Password, Pageant의 키로 로그인합니다."),
    field(SSH, Kind::Toggle(Toggle::UseAgentForwarding), "SSH agent 전달", "접속한 서버에서 이 컴퓨터의 키를 쓸 수 있게 합니다. 믿을 수 있는 서버에서만 켜십시오."),
    field(SSH, Kind::Number(Text::SshKeepAliveInterval, 0, 3600), "끊기지 않게 연결 유지 신호 보내기(초)", "쓰지 않는 동안 서버나 공유기가 연결을 끊는 것을 막습니다. 이 간격마다 보내며, 세 번 이어서 답이 없으면 연결을 끊고 알립니다. 0이면 보내지 않습니다."),
    field(&[Protocol::Ssh, Protocol::Telnet], Kind::Free(Text::SshTerminalType), "터미널 종류", "서버의 TERM 값입니다."),
    field(RDP, Kind::Toggle(Toggle::RdpNla), "네트워크 수준 인증(NLA)", "로그인을 확인한 뒤 화면을 엽니다."),
    field(RDP, Kind::Choice(Text::RdpColorDepth, &["16", "24", "32"]), "색 품질(비트)", ""),
    field(RDP, Kind::Toggle(Toggle::RdpEnableAudio), "소리 재생", "서버의 소리를 이 PC에서 재생합니다."),
    field(RDP, Kind::Toggle(Toggle::RdpFontSmoothing), "글꼴 다듬기", ""),
    field(RDP, Kind::Toggle(Toggle::RdpDesktopComposition), "창 효과", ""),
    field(RDP, Kind::Toggle(Toggle::RdpGraphicsPipeline), "그래픽 파이프라인(GFX) 사용", "최신 압축 방식으로 화면을 받습니다. 화면이 깨지거나 비어 보이면 끄십시오."),
    field(RDP, Kind::Toggle(Toggle::RdpH264), "H.264 화면 받기", "그래픽 파이프라인을 켰을 때만 씁니다. 서버도 지원하면 움직임이 많은 화면을 적은 데이터로 받습니다. 화면이 4096×2304보다 크면 쓰지 않습니다."),
    field(VNC, Kind::Toggle(Toggle::VncViewOnly), "보기만 하기", "키와 마우스를 보내지 않습니다."),
    field(VNC, Kind::Toggle(Toggle::VncFollowSize), "원격 화면을 탭 크기에 맞추기", "탭 크기가 바뀌면 서버의 화면 크기도 바꿉니다. 함께 쓰는 사람의 화면도 바뀝니다. 지원하지 않는 서버에서는 늘이거나 줄여 보여 줍니다."),
    field(VNC, Kind::Toggle(Toggle::VncClipboard), "클립보드 공유", "원격 화면을 쓰는 동안 이 PC와 서버에서 복사한 글을 서로 붙여넣을 수 있습니다. 보기만 하기에서는 서버에서 복사한 글만 받습니다."),
    field(VNC, Kind::Toggle(Toggle::VncSharedSession), "다른 접속과 함께 쓰기", "끄면 서버가 기존 접속을 끊을 수 있습니다."),
    field(VNC, Kind::Toggle(Toggle::VncRemoteCursor), "마우스 커서를 PC에서 그리기", ""),
    field(VNC, Kind::Toggle(Toggle::VncUseCopyRect), "화면 복사 명령(CopyRect) 사용", ""),
    field(VNC, Kind::Number(Text::VncTimeout, 1, 600), "연결 제한 시간(초)", ""),
    field(DESKTOP, Kind::Toggle(Toggle::RemoteSystemKeys), "창에서도 Windows 키와 Alt+Tab을 원격에 보내기", "전체 화면에서는 항상 보냅니다. 켜면 탭이나 별도 창에서 원격 화면을 쓰는 동안에도 보내며, Alt+Esc와 Ctrl+Esc도 포함합니다. 이 PC의 다른 창으로 가려면 마우스를 쓰십시오. Win+L과 Ctrl+Alt+Del은 항상 이 PC에서 동작합니다."),
    field(RECONNECT, Kind::Toggle(Toggle::AutoReconnect), "끊기면 자동으로 다시 연결", "서버가 세션을 끝냈거나 로그인하지 못했으면 다시 연결하지 않습니다. Serial은 분리된 장치를 다시 꽂을 때까지 기다립니다."),
    field(SERIAL, Kind::Choice(Text::SerialDataBits, &["5", "6", "7", "8"]), "데이터 비트", ""),
    field(SERIAL, Kind::Choice(Text::SerialStopBits, &["1", "2"]), "정지 비트", ""),
    field(SERIAL, Kind::Choice(Text::SerialParity, &["None", "Odd", "Even"]), "패리티", ""),
    field(SERIAL, Kind::Choice(Text::SerialFlowControl, &["None", "Hardware", "Software"]), "흐름 제어", "입력한 글자가 장비에 가지 않으면 없음으로 바꿔 보십시오."),
    field(TELNET_SERIAL, Kind::Choice(Text::LineEnd, &["Auto", "CR", "LF", "CRLF"]), "Enter가 보내는 줄 끝", "자동이면 Telnet은 CR+LF, Serial은 CR을 보냅니다. Enter가 동작하지 않거나 두 번 눌린 것처럼 동작하면 바꾸십시오."),
    field(TELNET_SERIAL, Kind::Choice(Text::LocalEcho, &["Auto", "On", "Off"]), "입력한 글자를 이 PC에서 표시", "자동이면 Telnet은 서버가 표시하지 않을 때만 표시하고, Serial은 표시하지 않습니다. 글자가 보이지 않으면 켜고, 두 번씩 보이면 끄십시오."),
    field(REMOTE_TEXT, Kind::Choice(Text::TerminalEncoding, ENCODINGS), "문자 인코딩", "한글이 깨지는 오래된 서버나 장비에서 바꿉니다. 다음 연결부터 적용합니다."),
    field(TEXT, Kind::Toggle(Toggle::TerminalRecord), "출력을 파일로 기록", "연결할 때마다 자료 폴더의 recordings 폴더에 새 파일을 만듭니다. 화면에 나온 비밀번호나 개인 정보도 그대로 남습니다."),
    field(TEXT, Kind::Toggle(Toggle::TerminalCopy), "프로그램이 클립보드에 복사(OSC 52)", "서버의 tmux나 vim에서 복사한 글을 이 PC의 클립보드에 넣습니다. 읽어 가는 요청은 켜도 거부합니다."),
    tuning(Text::VncRectCollapseThresholdDefault, 4096, "합쳐서 갱신할 영역 수", "기본 방식"),
    tuning(Text::VncMaxEventsPerTickDefault, 8192, "한 번에 처리할 갱신 수", "기본 방식"),
    tuning(Text::VncEventBudgetMsDefault, 100, "한 번에 쓸 시간(ms)", "기본 방식"),
    tuning(Text::VncRectCollapseThresholdRemoteCursor, 4096, "합쳐서 갱신할 영역 수", "커서를 PC에서 그릴 때"),
    tuning(Text::VncMaxEventsPerTickRemoteCursor, 8192, "한 번에 처리할 갱신 수", "커서를 PC에서 그릴 때"),
    tuning(Text::VncEventBudgetMsRemoteCursor, 100, "한 번에 쓸 시간(ms)", "커서를 PC에서 그릴 때"),
    tuning(Text::VncRectCollapseThresholdRemoteCursorCopyRect, 4096, "합쳐서 갱신할 영역 수", "커서와 CopyRect를 함께 쓸 때"),
    tuning(Text::VncMaxEventsPerTickRemoteCursorCopyRect, 8192, "한 번에 처리할 갱신 수", "커서와 CopyRect를 함께 쓸 때"),
    tuning(Text::VncEventBudgetMsRemoteCursorCopyRect, 100, "한 번에 쓸 시간(ms)", "커서와 CopyRect를 함께 쓸 때"),
];

/// 값이 바뀌었을 때 보냅니다. 올바르지 않은 값으로는 보내지 않습니다.
pub struct Changed;

pub struct OptionsForm {
    pub data: SettingsData,
    /// [`FIELDS`]와 같은 순서이며 직접 입력하는 항목에만 있습니다.
    inputs: Vec<Option<Entity<InputState>>>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<Changed> for OptionsForm {}

fn valid(kind: &Kind, value: &str) -> bool {
    match kind {
        Kind::Number(_, min, max) => value.parse().is_ok_and(|n: u32| (*min..=*max).contains(&n)),
        Kind::Free(_) => !value.is_empty() && value.chars().all(|c| c.is_ascii_graphic()),
        Kind::Toggle(_) | Kind::Choice(..) | Kind::File(_) => true,
    }
}

/// 단추에 보여 줄 이름입니다.
fn choice_label(value: &'static str) -> &'static str {
    match value {
        "None" => "없음",
        "Odd" => "홀수",
        "Even" => "짝수",
        "Hardware" => "RTS/CTS",
        "Software" => "XON/XOFF",
        "Auto" => "자동",
        "On" => "켬",
        "Off" => "끔",
        "CRLF" => "CR+LF",
        value => value,
    }
}

impl OptionsForm {
    pub fn new(data: SettingsData, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut subs = Vec::new();
        let inputs = FIELDS
            .iter()
            .map(|field| {
                let (Kind::Number(key, ..) | Kind::Free(key) | Kind::File(key)) = field.kind else { return None };
                let hint = if matches!(field.kind, Kind::File(_)) { "지정하지 않음" } else { "" };
                let input =
                    cx.new(|cx| InputState::new(window, cx).default_value(data.text(key).to_owned()).placeholder(hint));
                subs.push(cx.subscribe(&input, move |this: &mut Self, input, event: &InputEvent, cx| {
                    if let InputEvent::Change = event {
                        // 탐색기에서 경로를 복사하면 따옴표가 붙습니다.
                        let value = input.read(cx).value();
                        let value = value.trim().trim_matches('"').to_owned();
                        if valid(&field.kind, &value) && this.data.text(key) != value {
                            this.data.set_text(key, value);
                            cx.emit(Changed);
                        }
                        cx.notify();
                    }
                }));
                Some(input)
            })
            .collect();
        Self { data, inputs, _subs: subs }
    }

    /// 잘못 입력한 항목의 이름입니다.
    pub fn invalid(&self, protocol: Protocol, cx: &App) -> Option<&'static str> {
        let wrong = |(field, input): &(&Field, &Option<Entity<InputState>>)| {
            let input = input.as_ref().map(|i| i.read(cx).value());
            field.protocols.contains(&protocol) && input.is_some_and(|v| !valid(&field.kind, v.trim()))
        };
        FIELDS.iter().zip(&self.inputs).find(wrong).map(|(field, _)| field.label)
    }

    /// 파일 경로 입력란과 찾기 단추입니다.
    pub fn file(&self, index: usize, small: bool, cx: &mut Context<Self>) -> Div {
        let button = Button::new(("browse", index)).label("찾기");
        let input = self.inputs[index].as_ref().map(Input::new);
        h_flex()
            .w_full()
            .gap_1()
            .child(div().flex_1().min_w(px(200.)).children(input.map(|i| if small { i.small() } else { i })))
            .child(
                if small { button.small() } else { button }
                    .on_click(cx.listener(move |this, _, window, cx| this.choose_file(index, window, cx))),
            )
    }

    fn choose_file(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Kind::File(key) = FIELDS[index].kind else { return };
        let options = PathPromptOptions { files: true, directories: false, multiple: false, prompt: None };
        let chosen = cx.prompt_for_paths(options);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else { return };
            let Some(path) = paths.first().map(|p| p.display().to_string()) else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                this.data.set_text(key, path.clone());
                if let Some(input) = &this.inputs[index] {
                    input.update(cx, |input, cx| input.set_value(path, window, cx));
                }
                cx.emit(Changed);
                cx.notify();
            });
        })
        .detach();
    }

    /// 항목 하나를 바꾸는 부분입니다.
    pub fn control(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        match &FIELDS[index].kind {
            Kind::Toggle(key) => {
                let key = *key;
                Switch::new(("toggle", index))
                    .checked(self.data.toggle_value(key))
                    .on_click(cx.listener(move |this, _: &bool, _, cx| {
                        this.data.toggle(key);
                        cx.emit(Changed);
                        cx.notify();
                    }))
                    .into_any_element()
            }
            Kind::Choice(key, values) => {
                let key = *key;
                let current = self.data.text(key).to_owned();
                h_flex()
                    .flex_wrap()
                    .gap_1()
                    .children(values.iter().enumerate().map(|(i, value)| {
                        let label = choice_label(value);
                        Button::new(("choice", index * 100 + i)).small().label(label).selected(current == *value).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.data.set_text(key, value.to_string());
                                cx.emit(Changed);
                                cx.notify();
                            }),
                        )
                    }))
                    .into_any_element()
            }
            Kind::File(_) => self.file(index, true, cx).into_any_element(),
            kind @ (Kind::Number(..) | Kind::Free(_)) => {
                let Some(input) = &self.inputs[index] else { return div().into_any_element() };
                let ok = valid(kind, input.read(cx).value().trim());
                let hint = match kind {
                    _ if ok => None,
                    Kind::Number(_, min, max) => Some(format!("{min}~{max} 사이의 숫자를 입력하십시오.")),
                    _ => Some("영문, 숫자, 기호로 입력하십시오.".to_owned()),
                };
                v_flex()
                    .w_40()
                    .child(Input::new(input).small())
                    .children(hint.map(|h| div().text_xs().text_color(cx.theme().danger).child(h)))
                    .into_any_element()
            }
        }
    }
}

/// 이름과 설명을 왼쪽에, 바꾸는 부분을 오른쪽에 둡니다.
pub fn setting_row(label: impl IntoElement, help: impl Into<SharedString>, control: impl IntoElement, cx: &App) -> Div {
    let help = help.into();
    // 자리가 좁으면 바꾸는 부분이 다음 줄로 내려갑니다.
    h_flex()
        .flex_wrap()
        .py_2p5()
        .gap_x_4()
        .gap_y_2()
        .items_center()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(
            v_flex()
                .flex_1()
                .min_w(px(220.))
                .child(div().text_sm().child(label))
                .when(!help.is_empty(), |d| {
                    d.child(div().text_xs().text_color(cx.theme().muted_foreground).child(help))
                }),
        )
        .child(div().max_w_full().child(control))
}

#[cfg(test)]
mod tests {
    use super::{FIELDS, Kind, SettingsData, Text, valid};

    #[test]
    fn defaults_are_valid_and_selectable() {
        let data = SettingsData::default();
        for field in FIELDS {
            match &field.kind {
                Kind::Number(key, ..) | Kind::Free(key) => assert!(valid(&field.kind, data.text(*key)), "{}", field.label),
                Kind::Choice(key, values) => assert!(values.contains(&data.text(*key)), "{}", field.label),
                Kind::Toggle(_) | Kind::File(_) => {}
            }
        }
    }

    #[test]
    fn key_file_is_where_the_editor_looks() {
        assert!(matches!(FIELDS[super::KEY_FILE].kind, Kind::File(Text::SshKeyFile)));
    }

    #[test]
    fn rejects_values_out_of_range() {
        let kind = Kind::Number(Text::VncTimeout, 1, 600);
        assert!(valid(&kind, "600"));
        for value in ["", "0", "601", "-1", "a"] {
            assert!(!valid(&kind, value), "{value}");
        }
        assert!(!valid(&Kind::Free(Text::SshTerminalType), "한글"));
    }
}
