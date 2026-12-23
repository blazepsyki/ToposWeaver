// SPDX-License-Identifier: MIT OR Apache-2.0

//! 마지막으로 쓴 SSH 세션의 서버 상태를 보여 주는 패널입니다. 패널이 열려 있을 때만 읽습니다.

use std::time::{Duration, Instant};

use gpui::{prelude::*, *};
use gpui_component::progress::Progress;
use gpui_component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use topos_core::profile::Protocol;
use topos_protocols::monitor::{self, Sample};

use crate::pane::{size_text, spawn};
use crate::paint;
use crate::store::{RightPanel, Store, store};

const PERIOD: Duration = Duration::from_secs(3);
/// CPU 사용률과 속도는 두 번 읽어야 나오므로 처음에는 빨리 한 번 더 읽습니다.
const FIRST: Duration = Duration::from_millis(700);
const TIMEOUT: Duration = Duration::from_secs(10);

pub struct Status {
    /// 보고 있는 세션과 그 연결입니다.
    watching: Option<(u64, Instant)>,
    current: Option<(Instant, Sample)>,
    cpu: Option<f32>,
    /// 초당 받은 양과 보낸 양입니다.
    speed: Option<(u64, u64)>,
    error: Option<String>,
    poll: Task<()>,
}

impl Status {
    pub fn new(cx: &mut Context<Self>) -> Self {
        cx.observe_global::<Store>(|_, cx| cx.notify()).detach();
        Self { watching: None, current: None, cpu: None, speed: None, error: None, poll: Task::ready(()) }
    }

    fn watch(&mut self, key: (u64, Instant), cx: &mut Context<Self>) {
        let Some(client) = store(cx).live(key.0).and_then(|l| l.read(cx).ssh.clone()) else { return };
        *self = Self { watching: Some(key), current: None, cpu: None, speed: None, error: None, poll: Task::ready(()) };
        self.poll = cx.spawn(async move |this, cx| {
            let mut count = 0;
            loop {
                let visible = this.update(cx, |_, cx| {
                    let visible = store(cx).prefs.right_side == Some(RightPanel::Status);
                    let client = client.clone();
                    visible.then(|| {
                        spawn(cx, async move {
                            let read = tokio::time::timeout(TIMEOUT, monitor::read(&client)).await;
                            read.unwrap_or_else(|_| Err("서버가 응답하지 않습니다.".into()))
                        })
                    })
                });
                let Ok(reading) = visible else { return };
                let Some(reading) = reading else {
                    // 다시 열면 새로 시작합니다.
                    let _ = this.update(cx, |this, _| this.watching = None);
                    return;
                };
                let result = reading.await;
                let more = this.update(cx, |this, cx| this.receive(result, cx));
                if !more.unwrap_or(false) {
                    return;
                }
                count += 1;
                cx.background_executor().timer(if count == 1 { FIRST } else { PERIOD }).await;
            }
        });
    }

    /// 계속 읽을지 반환합니다.
    fn receive(&mut self, result: Result<Option<Sample>, String>, cx: &mut Context<Self>) -> bool {
        cx.notify();
        let sample = match result {
            Ok(Some(sample)) => sample,
            Ok(None) => {
                self.error = Some("Linux 서버의 상태만 볼 수 있습니다.".into());
                return false;
            }
            Err(e) => {
                self.error = Some(format!("상태를 읽지 못했습니다. {e}"));
                return true;
            }
        };
        self.error = None;
        let now = Instant::now();
        if let Some((at, before)) = &self.current {
            let seconds = now.duration_since(*at).as_secs_f64().max(0.001);
            let rate = |new: u64, old: u64| (new.saturating_sub(old) as f64 / seconds) as u64;
            self.cpu = sample.cpu_since(before);
            self.speed = Some((rate(sample.received, before.received), rate(sample.sent, before.sent)));
        }
        self.current = Some((now, sample));
        true
    }
}

/// 이름, 값, 사용률 막대입니다. 많이 쓰면 색과 함께 글로도 알립니다.
fn meter(id: impl Into<ElementId>, label: String, value: String, ratio: f32, cx: &App) -> Div {
    let theme = cx.theme();
    let (tint, note) = match ratio {
        r if r >= 0.9 => (theme.danger, " · 매우 높음"),
        r if r >= 0.75 => (theme.warning, " · 높음"),
        _ => (theme.ring, ""),
    };
    v_flex()
        .gap_1()
        .child(
            h_flex()
                .gap_2()
                .text_xs()
                .child(div().flex_1().min_w_0().truncate().child(label))
                .child(div().flex_none().child(format!("{:.0}%{note}", ratio * 100.))),
        )
        .child(Progress::new(id).value(ratio * 100.).color(tint).small())
        .child(div().text_xs().text_color(theme.muted_foreground).child(value))
}

fn ratio(used: u64, total: u64) -> f32 {
    if total == 0 { 0. } else { (used as f32 / total as f32).clamp(0., 1.) }
}

fn uptime_text(seconds: u64) -> String {
    let (days, hours, minutes) = (seconds / 86400, seconds / 3600 % 24, seconds / 60 % 60);
    match (days, hours) {
        (0, 0) => format!("{minutes}분"),
        (0, _) => format!("{hours}시간 {minutes}분"),
        _ => format!("{days}일 {hours}시간"),
    }
}

impl Render for Status {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let page = v_flex().id("status").size_full().overflow_y_scroll().p_3().gap_3().bg(cx.theme().sidebar);
        let hint = |text: &'static str| div().text_sm().text_color(muted).child(text);
        let title = div().text_sm().child("서버 상태");
        let live = store(cx).active.and_then(|id| store(cx).live(id)).cloned();
        let Some(live) = live.filter(|l| l.read(cx).protocol() == Protocol::Ssh) else {
            return page.child(title).child(hint("SSH 세션을 고르면 서버의 상태를 보여 줍니다."));
        };
        let live = live.read(cx);
        let key = (live.id, live.since);
        let page = page.child(
            h_flex()
                .gap_2()
                .child(title)
                .child(paint::status_dot(live, cx))
                .child(div().flex_1().min_w_0().truncate().text_xs().text_color(muted).child(live.name.clone())),
        );
        if live.ssh.is_none() {
            return page.child(hint("연결되면 서버의 상태를 보여 줍니다."));
        }
        if self.watching != Some(key) {
            cx.defer_in(window, move |this, _, cx| this.watch(key, cx));
            return page.child(hint("읽는 중입니다."));
        }
        let page = page.children(self.error.clone().map(|e| div().text_sm().text_color(cx.theme().warning).child(e)));
        let Some((_, s)) = &self.current else {
            return page.when(self.error.is_none(), |p| p.child(hint("읽는 중입니다.")));
        };
        let used = |used: u64, total: u64| format!("{} / {}", size_text(used), size_text(total));
        let [one, five, fifteen] = s.load;
        let mut rows = vec![("켜진 시간", uptime_text(s.uptime)), ("평균 부하 (1·5·15분)", format!("{one:.2} · {five:.2} · {fifteen:.2}"))];
        if let Some((down, up)) = self.speed {
            rows.push(("네트워크", format!("받음 {}/s · 보냄 {}/s", size_text(down), size_text(up))));
        }
        page.child(meter("cpu", "CPU".into(), format!("코어 {}개", s.cores), self.cpu.unwrap_or(0.), cx))
            .child(meter("memory", "메모리".into(), used(s.mem_used, s.mem_total), ratio(s.mem_used, s.mem_total), cx))
            .when(s.swap_total > 0, |p| {
                p.child(meter("swap", "스왑".into(), used(s.swap_used, s.swap_total), ratio(s.swap_used, s.swap_total), cx))
            })
            .children(rows.into_iter().map(|(label, value)| {
                v_flex().child(div().text_xs().text_color(muted).child(label)).child(div().text_sm().child(value))
            }))
            .children(s.disks.iter().enumerate().map(|(i, d)| {
                meter(("disk", i), format!("디스크 {}", d.mount), used(d.used, d.total), ratio(d.used, d.total), cx)
            }))
            .child(div().text_xs().text_color(muted).child("이 패널을 열어 둔 동안 3초마다 읽습니다."))
    }
}

#[cfg(test)]
mod tests {
    use super::uptime_text;

    #[test]
    fn uptimes() {
        assert_eq!([59, 3600, 90061].map(uptime_text), ["0분", "1시간 0분", "1일 1시간"]);
    }
}
