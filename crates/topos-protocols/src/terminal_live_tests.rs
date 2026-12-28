// SPDX-License-Identifier: MIT OR Apache-2.0

//! 실제 셸과 전체 화면 프로그램을 터미널로 조작하는 시험입니다. 기본으로는 실행하지 않습니다.
//! 준비와 실행 방법은 prototypes/README.md의 "제품 연결 코드 시험"에 있습니다.

use std::time::Duration;

use futures::{StreamExt, stream::BoxStream};
use topos_core::connection::{ConnectRequest, ConnectionEvent};
#[cfg(windows)]
use topos_core::local_shell::LocalShellOption;
use topos_core::session::Session;
use topos_core::settings::SettingsData;
use topos_terminal::Terminal;
use topos_terminal::input::{Key, Modifiers};

const NONE: Modifiers = Modifiers { shift: false, ctrl: false, alt: false };
const CTRL: Modifiers = Modifiers { ctrl: true, ..NONE };

struct Shell {
    session: Session,
    events: BoxStream<'static, ConnectionEvent>,
}

impl Shell {
    fn open(request: ConnectRequest) -> Self {
        let session = Session::new(1, &request);
        Self { session, events: crate::connect(1, request, &SettingsData::default(), hooks()).fuse().boxed() }
    }

    fn terminal(&self) -> &Terminal {
        self.session.terminal().unwrap()
    }

    fn text(&self) -> String {
        self.terminal().screen_text()
    }

    fn row(&self, row: usize) -> String {
        self.text().lines().nth(row).unwrap_or_default().to_owned()
    }

    /// 정해진 시간 동안 이벤트를 처리합니다.
    async fn settle(&mut self, time: Duration) {
        let deadline = tokio::time::Instant::now() + time;
        while let Ok(Some(event)) = tokio::time::timeout_at(deadline, self.events.next()).await {
            self.session.handle_event(event);
            self.session.flush_expired_sync();
        }
        self.session.flush_expired_sync();
    }

    #[track_caller]
    fn wait(&mut self, what: &str, done: impl Fn(&Self) -> bool) -> impl Future<Output = ()> {
        let at = std::panic::Location::caller();
        async move {
            for _ in 0..200 {
                if done(self) {
                    return;
                }
                self.settle(Duration::from_millis(50)).await;
            }
            panic!("{at}: 기다리던 화면이 나오지 않았습니다: {what}\n{}", self.text());
        }
    }

    fn keys(&mut self, key: Key, count: usize) {
        for _ in 0..count {
            self.session.key(&key, NONE);
        }
    }

    fn ctrl(&mut self, key: char) {
        self.session.key(&Key::Char { key, text: None }, CTRL);
    }

    fn line(&mut self, text: &str) {
        self.session.text(text);
        self.keys(Key::Enter, 1);
    }
}

async fn ssh(rows: usize, cols: usize) -> Shell {
    let env = |name: &str, default: &str| std::env::var(name).unwrap_or_else(|_| default.to_owned());
    let mut shell = Shell::open(ConnectRequest::Ssh {
        host: env("TOPOS_TEST_HOST", "127.0.0.1"),
        port: env("TOPOS_TEST_SSH_PORT", "33822").parse().unwrap(),
        user: env("TOPOS_TEST_USER", "tester"),
        secrets: topos_core::connection::Secrets::password(env("TOPOS_TEST_PASSWORD", "")).into(),
    });
    shell.wait("SSH 접속", |s| s.session.is_connected() && s.text().contains('$')).await;
    shell.session.resize_terminal(rows, cols);
    // 화면에 찍힌 명령과 결과를 구분하려고 결과에만 READY가 나오게 합니다.
    shell.line("export LC_ALL=C.UTF-8 HISTFILE= PS1='P> '; clear; echo REA''DY");
    shell.wait("셸 준비", |s| s.text().starts_with("READY\nP>")).await;
    shell
}

#[tokio::test]
#[ignore = "실제 SSH 서버가 필요합니다"]
async fn ssh_vim_edits_korean_and_restores_screen() {
    let mut s = ssh(24, 80).await;
    s.line("rm -f /tmp/topos-vim.txt; vim /tmp/topos-vim.txt");
    s.wait("vim", |s| s.row(1).starts_with('~')).await;
    s.settle(Duration::from_millis(300)).await;
    s.session.text("i");
    s.wait("입력 상태", |s| s.text().contains("-- INSERT --")).await;
    s.session.text("한글 abc");
    s.keys(Key::Left, 4);
    s.session.text("가");
    s.keys(Key::Home, 1);
    s.session.text("<");
    s.keys(Key::End, 1);
    s.session.text(">");
    s.wait("편집 결과", |s| s.row(0) == "<한글가 abc>").await;
    s.session.resize_terminal(30, 100);
    s.keys(Key::Escape, 1);
    s.settle(Duration::from_millis(300)).await;
    assert_eq!(s.row(0), "<한글가 abc>");
    s.line(":wq");
    s.wait("원래 화면", |s| s.text().starts_with("READY\nP>") && !s.text().contains('~')).await;
    s.line("clear; cat /tmp/topos-vim.txt; rm /tmp/topos-vim.txt");
    // vim이 물어본 터미널 정보의 응답이 글로 섞이면 여기서 드러납니다.
    s.wait("저장한 내용", |s| s.text().starts_with("<한글가 abc>\nP>")).await;
}

#[tokio::test]
#[ignore = "실제 SSH 서버가 필요합니다"]
async fn ssh_less_and_top_scroll_and_resize() {
    let mut s = ssh(24, 80).await;
    s.line("seq 1 200 | less");
    s.wait("less", |s| s.row(0) == "1" && s.row(22) == "23").await;
    s.keys(Key::PageDown, 1);
    s.wait("PageDown", |s| s.row(0) == "24").await;
    s.keys(Key::Up, 2);
    s.wait("방향키", |s| s.row(0) == "22").await;
    s.session.wheel(false, 5, 5, NONE);
    s.wait("휠", |s| s.row(0) == "25").await;
    s.keys(Key::End, 1);
    s.wait("End", |s| s.row(22) == "200").await;
    s.session.text("q");
    s.wait("원래 화면", |s| s.text().starts_with("READY\nP>")).await;

    s.line("top -d 1");
    s.wait("top", |s| s.row(0).contains("load average") && s.text().contains("PID")).await;
    s.session.resize_terminal(12, 60);
    s.settle(Duration::from_millis(1500)).await;
    assert!(s.row(0).starts_with("top -") && s.row(6).contains("PID"), "{}", s.text());
    s.session.text("q");
    s.settle(Duration::from_millis(300)).await;
    s.line("clear; echo DO''NE");
    s.wait("top 종료", |s| s.text().starts_with("DONE\nP>")).await;
}

#[tokio::test]
#[ignore = "실제 SSH 서버가 필요합니다"]
async fn ssh_tmux_splits_and_resizes() {
    let mut s = ssh(24, 80).await;
    s.line("tmux -L topos -f /dev/null new-session \"PS1='A> ' bash --norc\"");
    s.wait("tmux", |s| s.row(23).starts_with("[0]") && s.row(0).starts_with("A>")).await;
    s.ctrl('b');
    s.session.text("%");
    s.wait("좌우 분할", |s| s.row(10).chars().nth(40) == Some('│')).await;
    s.line("PS1='B> '; clear; echo 한글''출력");
    s.wait("오른쪽 출력", |s| s.row(0).contains("│한글출력")).await;
    s.session.resize_terminal(20, 60);
    s.wait("크기 변경", |s| s.row(19).starts_with("[0]") && s.row(5).chars().nth(30) == Some('│')).await;
    assert!(s.row(0).contains("│한글출력"), "{}", s.text());
    s.line("tmux -L topos kill-server");
    s.wait("tmux 종료", |s| s.text().contains("[exited]") || s.text().contains("[server exited]")).await;
}

#[tokio::test]
#[ignore = "실제 SSH 서버가 필요합니다"]
async fn ssh_paste_waits_for_enter_and_long_korean_line_is_erased() {
    let mut s = ssh(12, 30).await;
    s.session.paste("echo A1\necho B2");
    s.settle(Duration::from_millis(500)).await;
    assert!(s.text().contains("echo B2") && !s.text().contains("\nA1"), "바로 실행됐습니다:\n{}", s.text());
    s.keys(Key::Enter, 1);
    s.wait("붙여넣은 명령", |s| s.text().contains("\nA1\nB2\nP>")).await;

    s.line("clear");
    s.wait("빈 화면", |s| s.text().trim() == "P>").await;
    s.session.text("# 가나다라마바사아자차카타파하 가나다라마바사아자차카타파하 끝");
    s.wait("세 줄 입력", |s| s.row(2).contains('끝')).await;
    s.keys(Key::Backspace, 20);
    s.settle(Duration::from_millis(500)).await;
    assert_eq!(s.text().trim_end().replace('\n', ""), "P> # 가나다라마바사아자차카");
    s.ctrl('u');
    s.wait("줄 지우기", |s| s.text().trim() == "P>").await;
}

/// 예전에 보정 코드로 막으려던 한글 잔상이 남는지 확인합니다.
///
/// Windows PowerShell 5.1은 확인하지 않습니다. 함께 설치되는 PSReadLine 2.0.0이 한글의 폭을 잘못 세어
/// 콘솔에 실제로 글자를 남기므로 어느 터미널에서나 보입니다.
#[cfg(windows)]
#[tokio::test]
#[ignore = "PowerShell 7이 필요합니다"]
async fn local_pwsh_history_leaves_no_ghost_text() {
    // 사용자의 명령 기록 파일에 시험 내용이 남지 않게 합니다.
    let setup = "Import-Module PSReadLine; \
        Set-PSReadLineOption -HistorySaveStyle SaveNothing -PredictionSource None; \
        function prompt { 'P> ' }; Clear-Host";
    let args = ["-NoLogo", "-NoProfile", "-NoExit", "-Command", setup].map(str::to_owned).to_vec();
    let option = LocalShellOption { name: "pwsh".into(), program: "pwsh.exe".into(), args };
    let mut s = Shell::open(ConnectRequest::Local(option));
    s.wait("PowerShell", |s| s.text().trim() == "P>").await;
    s.session.resize_terminal(14, 40);
    s.settle(Duration::from_millis(500)).await;

    let long = format!("# {}", "가나다라마바사아자차카타파하 ".repeat(4).trim_end());
    let short = "# 짧은 명령";
    let shown = |command: &str| format!("P> {command}").replace(' ', "");
    // 마지막 프롬프트부터 화면 끝까지의 글입니다. 줄 끝 공백이 빠지므로 공백은 비교하지 않습니다.
    let tail = |s: &Shell| {
        let text = s.text();
        text[text.rfind("P>").unwrap_or(0)..].replace(['\n', ' '], "")
    };
    s.line(&long);
    s.wait("긴 명령 실행", |s| tail(s) == "P>").await;
    s.line(short);
    s.wait("짧은 명령 실행", |s| tail(s) == "P>").await;
    for round in 0..3 {
        s.keys(Key::Up, 1);
        s.wait(&format!("{round}: 짧은 명령"), |s| tail(s) == shown(short)).await;
        s.keys(Key::Up, 1);
        s.wait(&format!("{round}: 긴 명령"), |s| tail(s) == shown(&long)).await;
        s.keys(Key::Down, 1);
        s.wait(&format!("{round}: 다시 짧은 명령"), |s| tail(s) == shown(short)).await;
        s.keys(Key::Up, 1);
        s.wait(&format!("{round}: 다시 긴 명령"), |s| tail(s) == shown(&long)).await;
        s.keys(Key::Escape, 1);
        s.wait(&format!("{round}: 지우기"), |s| tail(s) == "P>").await;
    }

    // 두 줄에 걸친 글을 한 글자씩 지웁니다.
    s.session.text(&long);
    s.wait("긴 입력", |s| tail(s) == shown(&long)).await;
    let mut rest: Vec<char> = long.chars().collect();
    for _ in 0..5 {
        s.keys(Key::Backspace, 10);
        rest.truncate(rest.len() - 10);
        let rest: String = rest.iter().collect();
        s.wait("백스페이스", |s| tail(s) == shown(&rest)).await;
    }
    s.keys(Key::Escape, 1);
    s.wait("지우기", |s| tail(s) == "P>").await;

    // 여러 줄 명령을 불러왔다가 짧은 명령으로 바꿉니다.
    s.line("if ($true) {");
    s.wait("이어지는 줄", |s| s.text().trim_end().ends_with(">>")).await;
    s.line("# 가나다라 두 번째 줄");
    s.line("}");
    s.wait("여러 줄 실행", |s| tail(s) == "P>").await;
    s.line(short);
    s.wait("짧은 명령 실행", |s| tail(s) == "P>").await;
    s.keys(Key::Up, 2);
    s.wait("여러 줄 명령", |s| tail(s).ends_with('}') && tail(s).contains("두번째줄")).await;
    s.keys(Key::Down, 1);
    s.wait("짧은 명령으로 교체", |s| tail(s) == shown(short)).await;

    // 창 크기를 바꾼 뒤에도 입력과 출력이 이어집니다.
    s.keys(Key::Escape, 1);
    s.session.resize_terminal(20, 70);
    s.settle(Duration::from_millis(500)).await;
    s.line("Clear-Host; '한글' + '출력'");
    s.wait("크기 변경 뒤 출력", |s| s.text().trim_end() == "한글출력\nP>").await;
}

#[cfg(windows)]
#[tokio::test]
#[ignore = "명령 프롬프트가 필요합니다"]
async fn local_cmd_edits_korean() {
    let args = ["/k", "prompt P$G$S& cls"].map(str::to_owned).to_vec();
    let option = LocalShellOption { name: "cmd".into(), program: "cmd.exe".into(), args };
    let mut s = Shell::open(ConnectRequest::Local(option));
    s.wait("cmd", |s| s.text().trim() == "P>").await;
    s.session.resize_terminal(10, 40);
    s.settle(Duration::from_millis(500)).await;
    s.session.text("echo 가나다라마바사아자차카타파하가나다라마바사");
    s.wait("두 줄 입력", |s| s.row(1).contains('사')).await;
    s.keys(Key::Backspace, 10);
    s.settle(Duration::from_millis(500)).await;
    assert_eq!(s.text().trim_end().replace('\n', ""), "P> echo 가나다라마바사아자차카");
    s.keys(Key::Enter, 1);
    s.wait("출력", |s| s.text().contains("\n가나다라마바사아자차카\n")).await;
}

/// 만든 곳이 다른 두 Telnet 서버에 로그인해 협상한 결과와 한글 입력을 확인합니다.
#[tokio::test]
#[ignore = "실제 Telnet 서버가 필요합니다"]
async fn telnet_negotiates_and_edits_korean() {
    let password = std::env::var("TOPOS_TEST_PASSWORD").unwrap();
    for port in [33823, 33824] {
        let mut s = Shell::open(ConnectRequest::Telnet { host: "127.0.0.1".into(), port });
        s.wait("이름 묻기", |s| s.text().trim_end().ends_with("login:")).await;
        s.line("tester");
        s.wait("비밀번호 묻기", |s| s.text().trim_end().ends_with("Password:")).await;
        // 로그인하면 환영 글이 길어 이 줄이 화면 밖으로 밀려날 수 있습니다.
        assert!(s.text().contains("login: tester\n"), "{port}: 이름이 한 번만 보여야 합니다.\n{}", s.text());
        s.line(&password);
        s.wait("셸", |s| s.text().trim_end().ends_with('$')).await;
        assert!(!s.text().contains(&password), "{port}: 비밀번호가 보입니다.");

        s.session.resize_terminal(20, 90);
        s.line("PS1='P> '; clear");
        s.wait("화면 지우기", |s| s.text().trim_end() == "P>").await;
        // Enter 한 번에 프롬프트가 하나만 나와야 합니다.
        s.line("echo $TERM $(stty size)");
        s.wait("터미널 종류와 크기", |s| s.text().trim_end().ends_with("\nxterm-256color 20 90\nP>")).await;
        s.keys(Key::Enter, 1);
        s.wait("빈 줄", |s| s.text().trim_end().ends_with("\nP>\nP>")).await;
        s.settle(Duration::from_millis(300)).await;
        assert_eq!(s.text().matches("P>").count(), 3, "{port}: {}", s.text());

        s.session.text("echo 한글과 é 가나다");
        s.keys(Key::Backspace, 2);
        s.keys(Key::Enter, 1);
        s.wait("한글", |s| s.text().trim_end().ends_with("P> echo 한글과 é 가\n한글과 é 가\nP>")).await;
        s.line("sleep 30");
        s.ctrl('c');
        s.wait("Ctrl+C", |s| s.text().trim_end().ends_with("^C\nP>")).await;
        s.line("exit");
        s.wait("끝", |s| !s.session.is_connected()).await;
    }
}

/// 셸 목록에 나온 WSL 배포판을 골라 엽니다.
#[cfg(windows)]
#[tokio::test]
#[ignore = "시험용 WSL 배포판이 필요합니다"]
async fn local_wsl_starts_the_chosen_distribution_at_home() {
    let shells = topos_core::local_shell::detect_local_shells();
    let option = shells.into_iter().find(|s| s.name == "WSL: topos-rdp-test").expect("목록에 배포판이 없습니다.");
    let mut s = Shell::open(ConnectRequest::Local(option));
    s.wait("셸", |s| s.text().trim_end().ends_with(['#', '$'])).await;
    s.line("PS1='P> '; clear");
    s.wait("화면 지우기", |s| s.text().trim_end() == "P>").await;
    s.line("echo $WSL_DISTRO_NAME ${PWD/$HOME/home} 한글");
    s.wait("배포판과 폴더", |s| s.text().trim_end().ends_with("\ntopos-rdp-test home 한글\nP>")).await;
}

/// 묻지 않고 허용하며 사용자의 자료 폴더에 아무것도 남기지 않습니다.
fn hooks() -> crate::Hooks {
    let file = std::env::temp_dir().join("topos-live-tests-no-such-file.json");
    crate::Hooks { trust: crate::trust::Trust::with_file(file, None), ..Default::default() }
}
