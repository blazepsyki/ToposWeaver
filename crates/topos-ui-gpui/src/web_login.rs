// SPDX-License-Identifier: MIT OR Apache-2.0

//! RD Gateway의 웹 로그인입니다. 브라우저에서 로그인하면 토큰이 든 `.rdp` 파일을 내려받으므로, 그 파일을 받습니다.
//! 토큰은 메모리에만 둡니다.

use std::path::Path;

use gpui::{prelude::*, *};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::notification::Notification;
use gpui_component::{ActiveTheme as _, Icon, WindowExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName;
use topos_core::profile::{Gateway, Target};
use topos_core::rdp_file::{self, RdpFile};

use crate::live::Open;
use crate::store::{Store, store};
use crate::{dialogs, workspace};

/// 만료되기 직전의 토큰으로 접속을 시작하지 않습니다.
const MARGIN: i64 = 5;

/// 아직 쓸 수 있는 토큰인지입니다. 만료 시각을 모르면 게이트웨이가 판단하게 합니다.
pub fn usable(token: &str) -> bool {
    let now = jiff::Timestamp::now().as_second();
    !token.is_empty() && rdp_file::expiry(token).is_none_or(|at| at > now + MARGIN)
}

/// 게이트웨이에 웹 로그인이 필요하면 로그인을 받은 뒤, 아니면 바로 `then`에 토큰을 넘깁니다. `token`은 전에 받은
/// 토큰입니다. 사용자가 그만두면 `then`을 부르지 않습니다.
pub fn ensure(
    target: &Target,
    token: String,
    window: AnyWindowHandle,
    cx: &mut App,
    then: impl FnOnce(String, &mut App) + 'static,
) {
    let target = target.clone();
    cx.defer(move |cx| match target.gateway().filter(|_| target.needs_web_login() && !usable(&token)).cloned() {
        None => then(token, cx),
        Some(gateway) => {
            let _ = window.update(cx, |_, window, cx| ask(target, gateway, Box::new(then), window, cx));
        }
    });
}

type Then = Box<dyn FnOnce(String, &mut App)>;

/// 내려받은 파일을 기다리는 창입니다.
pub struct WebLogin {
    target: Target,
    gateway: Gateway,
    url: String,
    then: Option<Then>,
    opened: bool,
    error: Option<String>,
}

fn ask(target: Target, gateway: Gateway, then: Then, window: &mut Window, cx: &mut App) {
    let Target::Rdp { host, port, .. } = &target else { return };
    let url = gateway.sign_in_url(host, *port);
    // 시험할 때는 브라우저를 띄우지 않습니다.
    let opened = !store(cx).background;
    if opened {
        cx.open_url(&url);
    }
    let form = cx.new(|_| WebLogin { target, gateway, url, then: Some(then), opened, error: None });
    cx.global_mut::<Store>().web_login = Some((form.downgrade(), window.window_handle()));
    window.open_dialog(cx, move |dialog, _, _| {
        dialog.w(px(480.)).overlay_closable(false).title("RD Gateway 로그인").child(form.clone())
    });
}

/// 받은 파일이 `target`에 쓸 수 있는 것인지 확인하고 토큰을 꺼냅니다.
fn token_for(target: &Target, file: RdpFile) -> Result<String, String> {
    if file.token.is_empty() {
        return Err("로그인 토큰이 없는 파일입니다. 브라우저에서 로그인하고 받은 파일을 고르십시오.".into());
    }
    let place = |target: &Target| {
        let Target::Rdp { host, port, gateway, .. } = target else { return Default::default() };
        let gateway = gateway.as_ref().map(|g| format!("{}:{}", g.host.to_lowercase(), g.port)).unwrap_or_default();
        (gateway, format!("{}:{port}", host.to_lowercase()))
    };
    let ((gateway, server), (file_gateway, file_server)) = (place(target), place(&file.target));
    if gateway != file_gateway {
        return Err(format!("다른 게이트웨이({file_gateway})에서 받은 파일입니다. 세션의 게이트웨이는 {gateway}입니다."));
    }
    if server != file_server {
        return Err(format!("다른 서버({file_server})에 접속하는 파일입니다. 세션의 서버는 {server}입니다."));
    }
    if !usable(&file.token) {
        return Err("파일을 받은 지 오래되어 로그인이 만료됐습니다. 브라우저에서 다시 로그인하십시오.".into());
    }
    Ok(file.token)
}

impl WebLogin {
    fn take(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        match rdp_file::read(path).and_then(|file| token_for(&self.target, file)) {
            Ok(token) => {
                if let Some(then) = self.then.take() {
                    window.close_dialog(cx);
                    cx.defer(move |cx| then(token, cx));
                }
            }
            Err(e) => {
                self.error = Some(e);
                cx.notify();
            }
        }
    }

    fn browse(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        cx.open_url(&self.url);
        (self.opened, self.error) = (true, None);
        cx.notify();
    }

    fn pick(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = pick_file(cx);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let _ = this.update_in(cx, |this, window, cx| this.take(&path, window, cx));
        })
        .detach();
    }
}

type Chosen = futures::channel::oneshot::Receiver<anyhow::Result<Option<Vec<std::path::PathBuf>>>>;

fn pick_file(cx: &App) -> Chosen {
    // 이 글은 파일 창의 확인 단추 이름이 됩니다.
    let prompt = Some("연결 파일(.rdp) 선택".into());
    cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt })
}

impl Render for WebLogin {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, ring) = (theme.muted_foreground, theme.ring);
        let line = |label: &'static str, value: String| {
            h_flex().gap_2().text_sm().child(div().w(px(84.)).flex_none().text_color(muted).child(label)).child(value)
        };
        let first = if self.opened { "브라우저에서 로그인하십시오." } else { "브라우저를 열어 로그인하십시오." };
        v_flex()
            .gap_3()
            .child(line("게이트웨이", self.gateway.address()))
            .child(line("서버", self.target.address()))
            .child(div().text_sm().child(format!(
                "{first} 로그인하면 연결 파일(.rdp)을 내려받습니다. 그 파일을 아래에 끌어다 놓으면 접속합니다."
            )))
            .child(
                v_flex()
                    .id("drop")
                    .py_6()
                    .gap_2()
                    .items_center()
                    .rounded(theme.radius)
                    .border_1()
                    .border_dashed()
                    .border_color(theme.border)
                    .text_sm()
                    .text_color(muted)
                    .drag_over::<ExternalPaths>(move |s, _, _, _| s.bg(ring.opacity(0.12)))
                    .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                        if let Some(path) = paths.paths().first() {
                            this.take(path, window, cx);
                        }
                    }))
                    .child(Icon::new(IconName::FileDown))
                    .child("여기에 연결 파일을 끌어다 놓으십시오."),
            )
            .children(self.error.clone().map(|e| div().text_sm().text_color(theme.danger).child(e)))
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(Button::new("cancel").ghost().label("취소").on_click(|_, window, cx| window.close_dialog(cx)))
                    .child(
                        Button::new("browse")
                            .map(|b| if self.opened { b } else { b.primary() })
                            .label(if self.opened { "브라우저 다시 열기" } else { "브라우저 열기" })
                            .on_click(cx.listener(Self::browse)),
                    )
                    .child(
                        Button::new("pick")
                            .map(|b| if self.opened { b.primary() } else { b })
                            .label("파일 고르기...")
                            .on_click(cx.listener(Self::pick)),
                    ),
            )
    }
}

// ── 파일로 접속하기 ─────────────────────────────────────────────────────

/// `.rdp` 파일을 골라 접속합니다.
pub fn choose_file(window: &mut Window, cx: &mut App) {
    let chosen = pick_file(cx);
    window
        .spawn(cx, async move |cx| {
            let Ok(Ok(Some(paths))) = chosen.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let _ = cx.update(|_, cx| open_file(&path, cx));
        })
        .detach();
}

/// 탐색기나 메뉴에서 연 `.rdp` 파일입니다. 기다리던 웹 로그인의 파일이면 그 세션을 접속하고, 아니면 접속할 곳을
/// 보여 주고 묻습니다.
pub fn open_file(path: &Path, cx: &mut App) {
    let read = rdp_file::read(path);
    let waiting = store(cx).web_login.clone().and_then(|(form, window)| Some((form.upgrade()?, window)));
    if let (Some((form, window)), Ok(file)) = (waiting, &read)
        && form.read(cx).then.is_some()
        && token_for(&form.read(cx).target, file.clone()).is_ok()
    {
        let path = path.to_owned();
        return cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| {
                show(window, cx);
                form.update(cx, |form, cx| form.take(&path, window, cx));
            });
        });
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    cx.defer(move |cx| {
        workspace::with_workspace(cx, |_, window, cx| {
            show(window, cx);
            match read {
                Ok(file) => window.defer(cx, move |window, cx| confirm(name, file, window, cx)),
                Err(e) => {
                    let title = format!("'{name}' 파일을 열지 못했습니다");
                    window.push_notification(Notification::error(e).title(title), cx);
                }
            }
        });
    });
}

fn show(window: &mut Window, cx: &App) {
    if !store(cx).background {
        window.activate_window();
    }
}

fn confirm(name: String, RdpFile { target, token }: RdpFile, window: &mut Window, cx: &mut App) {
    let through = target.gateway().map(|g| format!("\nRD Gateway: {}", g.address())).unwrap_or_default();
    let detail = format!(
        "서버: {}{through}\n\n다른 사람에게 받은 파일이면 주소를 확인하십시오. 화면 크기와 장치 설정은 파일의 값을 쓰지 않습니다.",
        target.address()
    );
    dialogs::confirm(format!("'{name}' 파일로 접속하시겠습니까?"), detail, "접속", false, window, cx, move |window, cx| {
        let (via, route, secrets) = Default::default();
        let options = store(cx).settings.clone();
        let (name, target, gate) = (target.address(), target.clone(), token.clone());
        workspace::start(
            Open { name, target, profile: None, options, via, route, secrets, gate, keep: None, quiet: false },
            window,
            cx,
        );
    });
}

#[cfg(test)]
mod tests {
    use topos_core::profile::{Gateway, GatewayLogin, Target};
    use topos_core::rdp_file::RdpFile;

    use super::token_for;

    #[test]
    fn only_the_file_of_this_session_is_used() {
        let target = |host: &str, gateway: &str| {
            let gateway = Some(Gateway { host: gateway.into(), port: 443, login: GatewayLogin::Web });
            Target::Rdp { host: host.into(), port: 3389, user: "me".into(), width: 0, height: 0, gateway }
        };
        let file = |target: Target, token: &str| RdpFile { target, token: token.into() };
        let session = target("PC", "gw.example.test");
        assert_eq!(token_for(&session, file(target("pc", "GW.example.test"), "t")), Ok("t".into()));
        let refused = [
            (file(target("pc", "gw.example.test"), ""), "토큰이 없는"),
            (file(target("pc", "evil.test"), "t"), "다른 게이트웨이"),
            (file(target("other", "gw.example.test"), "t"), "다른 서버"),
            // 2026년 1월에 만료된 토큰입니다.
            (file(target("pc", "gw.example.test"), "e30.eyJleHAiOjE3NjcxODg4MDB9.x"), "만료됐습니다"),
        ];
        for (file, reason) in refused {
            assert!(token_for(&session, file).unwrap_err().contains(reason), "{reason}");
        }
    }
}
