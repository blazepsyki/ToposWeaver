# 구조와 구현 현황

현재 구현은 이 문서에서, 남은 작업과 검증은 [개발·검증 계획](development-plan.md), 날짜별 기록은 [개발 기록](development-log.md), 실행 방법은 [README](../README.md)에서 관리합니다.

- 기준: 2026-12-24, 버전 0.1.2, commit `00f0c7d`입니다. 이전 프로젝트 이름은 kterm입니다.
- **확인**은 소스·의존성·실행 결과, **기존 기록**은 과거 문서의 검증 기록, **추론**은 예상 영향입니다.

## 새 화면(GPUI)

실행 파일은 `topos-weaver-gpui`이며 연결·terminal·저장은 아래의 공통 crate를 사용합니다. 이전 `iced` 앱은 [릴리즈를 새 앱으로 바꿀 때](development-plan.md#새-앱으로-전환)까지 유지합니다.

| `topos-ui-gpui` | 역할 |
|---|---|
| [main.rs](../crates/topos-ui-gpui/src/main.rs) | 인자, 글꼴·테마·단축키 초기화와 주 창입니다. |
| [store.rs](../crates/topos-ui-gpui/src/store.rs) | 앱 전체 상태입니다. 설정, 화면 설정(`Prefs`), 저장 세션, 열린 세션 목록을 가집니다. |
| [live.rs](../crates/topos-ui-gpui/src/live.rs) | 열린 세션 하나입니다. `Session`과 연결 작업을 소유하며, 탭·미리보기·별도 창이 함께 참조합니다. |
| [session_panel.rs](../crates/topos-ui-gpui/src/session_panel.rs), [paint.rs](../crates/topos-ui-gpui/src/paint.rs) | 세션 탭의 입력·IME·선택과 terminal 그리기, 미리보기입니다. |
| [remote.rs](../crates/topos-ui-gpui/src/remote.rs), [keyhook.rs](../crates/topos-ui-gpui/src/keyhook.rs) | 원격 화면을 조각 이미지로 그리는 부분과 scancode를 읽는 Windows 메시지 훅입니다. |
| [workspace.rs](../crates/topos-ui-gpui/src/workspace.rs) | 양쪽 아이콘 줄, 탭·분할, 별도 창, 전체 보기, 동시 입력, 닫기·종료 확인입니다. |
| [home.rs](../crates/topos-ui-gpui/src/home.rs), [sidebar.rs](../crates/topos-ui-gpui/src/sidebar.rs), [info.rs](../crates/topos-ui-gpui/src/info.rs), [quick_open.rs](../crates/topos-ui-gpui/src/quick_open.rs) | 시작 화면, 세션 목록, 세션 정보, 빠른 실행입니다. |
| [pane.rs](../crates/topos-ui-gpui/src/pane.rs), [local_files.rs](../crates/topos-ui-gpui/src/local_files.rs) | 파일 목록 부품입니다. 이 컴퓨터와 서버의 폴더를 같은 화면과 단축키로 다룹니다. |
| [files.rs](../crates/topos-ui-gpui/src/files.rs), [files_tab.rs](../crates/topos-ui-gpui/src/files_tab.rs), [transfer.rs](../crates/topos-ui-gpui/src/transfer.rs) | 원격 파일 패널, 두 칸 전송 탭, 전송 목록과 겹치는 이름 확인입니다. |
| [tunnels.rs](../crates/topos-ui-gpui/src/tunnels.rs), [status.rs](../crates/topos-ui-gpui/src/status.rs) | 터널 관리 패널과 서버 상태 패널입니다. |
| [editor.rs](../crates/topos-ui-gpui/src/editor.rs), [options.rs](../crates/topos-ui-gpui/src/options.rs), [settings_view.rs](../crates/topos-ui-gpui/src/settings_view.rs), [dialogs.rs](../crates/topos-ui-gpui/src/dialogs.rs) | 세션 편집, 연결 설정 항목, 설정 탭, 로그인·서버 신뢰·가져오기·삭제 확인입니다. |

연결 stream은 tokio 작업에서 읽고, 크기를 제한한 채널로 화면 스레드에 넘깁니다. 화면 스레드는 6ms 단위로 처리하고 쉬므로 출력이 많아도 조작할 수 있습니다. 세션을 닫으면 연결에 Shutdown을 보내고 2초 뒤 읽기 작업을 중단합니다. 연결되기 전이면 바로 중단합니다.

파일 패널과 상태 패널은 terminal이 연 SSH 연결에 channel을 추가해 사용합니다. 전송 탭과 터널은 각각 SSH 연결을 새로 엽니다.

연결에 반영되지 않는 설정은 화면에 표시하지 않습니다. 설정 항목은 `options.rs`의 표 하나에서 정의하며 편집 창과 설정 탭이 함께 사용합니다.

## 모듈과 데이터 흐름

이 절의 그림과 첫 표는 이전 `iced` 앱입니다. `iced`의 상태·메시지·update·view 흐름을 사용합니다. 연결 모듈은 공통 이벤트를 발행하고 앱은 세션 ID로 해당 화면에 반영합니다.

```mermaid
flowchart LR
    M[main: 초기화] --> S[State / Session]
    S --> V[ui: 화면]
    V --> U[app/update: 메시지 처리]
    I[subscription / remote_keys] --> U
    U --> S
    U -->|topos_protocols::connect| C[프로토콜 worker / 로컬 PTY]
    C -->|ConnectionEvent| U
    U --> T[topos_core::Session / topos_terminal]
    U --> R[RemoteDisplayState]
    T --> V
    R --> G[wgpu renderer]
    G --> V
    U --> P[SettingsData 저장]
    P --> S
```

| 위치 | 역할 |
|---|---|
| [main.rs](../src/main.rs) | 초기화, 폰트·설정 로드, window와 RDP 해상도 preset입니다. |
| [model.rs](../src/app/model.rs), [state.rs](../src/app/state.rs), [message.rs](../src/app/message.rs) | 탭, 프로토콜·설정 종류, 전역 상태와 메시지입니다. |
| [update.rs](../src/app/update.rs) | 연결 시작, 세션 ID 라우팅, 입력 송신과 화면·설정·탭 상태 변경입니다. |
| [subscription.rs](../src/app/subscription.rs) | 화면별 keyboard·mouse·IME·window 이벤트 수집입니다. |
| [remote_keys.rs](../src/app/remote_keys.rs) | `iced` 키 이벤트를 scancode·Unicode 입력으로 바꿉니다. 새 앱은 Windows 메시지에서 scancode를 읽으므로 쓰지 않습니다. |
| [terminal_keys.rs](../src/app/terminal_keys.rs) | `iced` 키 이벤트를 `topos_terminal::input::Key`로 바꿉니다. |
| [view.rs](../src/ui/view.rs), [settings.rs](../src/ui/settings.rs) | Welcome·terminal·원격 화면·설정·탭·창 컨트롤입니다. |
| [terminal.rs](../src/terminal.rs) | terminal 화면을 Canvas로 그리고 마우스·IME를 연결하는 위젯입니다. |
| [remote_display/mod.rs](../src/remote_display/mod.rs), [remote_display.wgsl](../src/remote_display/remote_display.wgsl) | GPU texture 업로드, source·frame 변경 추적과 화면비 유지입니다. |

연결·설정·세션·terminal 상태는 UI 라이브러리에 의존하지 않는 세 crate에 있습니다. [check-backend-deps.ps1](../.github/check-backend-deps.ps1)이 CI에서 이를 검사합니다.

| `topos-core` | 역할 |
|---|---|
| [session.rs](../crates/topos-core/src/session.rs) | 실행 중인 `Session`입니다. 연결 이벤트를 화면 상태에 반영하고 키·글자·붙여넣기·마우스를 연결로 보냅니다. |
| [connection.rs](../crates/topos-core/src/connection.rs) | 연결 요청 `ConnectRequest`, 공통 이벤트·입력 타입입니다. |
| [display.rs](../crates/topos-core/src/display.rs) | Full/Rect, RGBA 상태와 dirty rectangle·full-upload 판단입니다. |
| [input.rs](../crates/topos-core/src/input.rs) | lock key 상태, secure attention, 글자를 Unicode 입력으로 바꾸는 함수입니다. |
| [settings.rs](../crates/topos-core/src/settings.rs) | `SettingsData`와 항목별 읽기·변경, JSON 저장·기본값 처리입니다. |
| [profile.rs](../crates/topos-core/src/profile.rs), [files.rs](../crates/topos-core/src/files.rs) | 저장 세션과 주소 해석, JSON 파일 읽기·쓰기입니다. 임시 파일에 쓴 뒤 교체하며, 세션 파일을 읽지 못하면 덮어쓰지 않습니다. |
| [moba_import.rs](../crates/topos-core/src/moba_import.rs) | MobaXterm 세션 파일을 저장 세션으로 바꿉니다. 개인키는 파일 경로만 가져오고 비밀번호는 읽지 않습니다. |
| [tunnel.rs](../crates/topos-core/src/tunnel.rs) | 저장한 터널과 입력 검사입니다. |
| [local_shell.rs](../crates/topos-core/src/local_shell.rs) | COMSPEC·PATH에서 셸을 탐지하고 선택 목록을 구성합니다. |
| [logging.rs](../crates/topos-core/src/logging.rs) | 로그 파일·콘솔 출력과 RDP 추적 설정입니다. |

| `topos-protocols` | 역할 |
|---|---|
| [lib.rs](../crates/topos-protocols/src/lib.rs) | `connect`가 요청과 설정, 서버 신뢰 확인과 로그인 질문(`Hooks`)을 받아 프로토콜별 연결을 시작합니다. tokio runtime 안에서 호출해야 하며, RDP는 화면 스레드에서 호출해야 합니다. |
| [task.rs](../crates/topos-protocols/src/task.rs) | 연결 작업의 공통 규칙입니다. 끝을 한 번만 알리고, 받는 쪽이 없으면 작업을 끝내며, 접속 시간을 제한합니다. |
| [trust.rs](../crates/topos-protocols/src/trust.rs) | SSH 서버 키와 RDP 인증서의 지문을 저장한 값과 비교하고, 필요하면 화면에 묻습니다. |
| [ssh_auth.rs](../crates/topos-protocols/src/ssh_auth.rs) | SSH 로그인입니다. 개인키 파일과 agent, 서버의 질문, 비밀번호를 차례로 쓰고 필요한 값을 화면에 묻습니다. |
| [sftp.rs](../crates/topos-protocols/src/sftp.rs), [tunnel.rs](../crates/topos-protocols/src/tunnel.rs), [monitor.rs](../crates/topos-protocols/src/monitor.rs) | `ssh::Client` 위에서 동작하는 파일 전송, 터널, Linux 상태 읽기입니다. |
| [ssh.rs](../crates/topos-protocols/src/ssh.rs), [telnet.rs](../crates/topos-protocols/src/telnet.rs), [serial.rs](../crates/topos-protocols/src/serial.rs), [rdp.rs](../crates/topos-protocols/src/rdp.rs), [vnc.rs](../crates/topos-protocols/src/vnc.rs) | 프로토콜별 연결입니다. |
| [local.rs](../crates/topos-protocols/src/local.rs), [clipboard.rs](../crates/topos-protocols/src/clipboard.rs) | 로컬 PTY와 Windows RDP clipboard backend입니다. |

| `topos-terminal` | 역할 |
|---|---|
| [lib.rs](../crates/topos-terminal/src/lib.rs) | `alacritty_terminal`을 감싼 `Terminal`입니다. 출력 해석, 화면·history·선택·크기 변경을 맡습니다. |
| [input.rs](../crates/topos-terminal/src/input.rs) | 키·마우스·붙여넣기를 terminal mode에 맞는 바이트로 바꿉니다. |
| [color.rs](../crates/topos-terminal/src/color.rs) | 색상표와 색상 계산입니다. |

### 세션과 연결 계약

`Session`은 ID, 이름, 화면(terminal 또는 원격 화면)과 입력 sender를 가지며, 없어질 때 연결에 Shutdown을 보냅니다. 새 앱은 저장 세션(`Profile`)과 연결 상태 `Link`(연결 중·연결됨·다시 연결 중·끝남)를 따로 둡니다. 이전 앱에는 둘 다 없습니다.

`ConnectionEvent`는 Connected·Data·Frames·Reconnecting·Disconnected·Error이고, `ConnectionInput`은 Data·Resize·RemoteInput·SyncKeyboardIndicators·ReleaseAllModifiers·Shutdown입니다. terminal은 바이트를, 원격 화면은 scancode·Unicode·mouse 입력을 주로 사용합니다. Resize의 cols/rows는 terminal에서 문자 수, 원격 화면에서 pixel 크기입니다.

연결 이벤트는 stream으로 앱에 전달됩니다. 새 앱은 stream이 끝날 때까지 읽습니다. SSH는 unfold 기반 상태를, Telnet·Serial·PTY는 `task::events`를, RDP/VNC는 worker와 채널을 사용합니다. VNC worker는 앱의 Tokio runtime에서, RDP worker는 세션별 전용 스레드에서 실행합니다.

모든 프로토콜은 다음 규칙을 지킵니다. [lifecycle_tests.rs](../crates/topos-protocols/src/lifecycle_tests.rs)가 확인합니다.

- 끝나면 Disconnected나 Error를 한 번 보내고 stream을 끝냅니다. 스스로 처음부터 다시 접속하지 않습니다.
- stream을 버리면 접속 중이거나 재연결을 기다리는 중이어도 연결을 끊습니다.
- 접속과 로그인에 제한 시간이 있습니다. 서버 지문을 묻는 동안은 세지 않습니다.
- 자동으로 다시 연결하는 프로토콜은 Reconnecting을 보내고, 성공하면 Connected를 새 입력 채널과 함께 다시 보냅니다.

### terminal 경로

1. 앱이 연결 이벤트를 세션 ID로 찾아 `Session::handle_event`에 넘깁니다.
2. `Session`이 바이트를 `Terminal::advance`에 넣고, 프로그램에 돌려줄 응답을 연결로 보냅니다.
3. 화면이 `Terminal::cells`와 `cursor`를 읽어 그립니다. 새 앱은 `session_panel.rs`와 `paint.rs`, 이전 앱은 `TerminalView`입니다.
4. 키·확정된 글자·붙여넣기·마우스·포커스는 `Session`을 거쳐 현재 terminal mode에 맞는 바이트로 나갑니다.

화면 상태와 제어 시퀀스 처리는 `alacritty_terminal 0.26.0`이 맡습니다. history 상한은 10,000줄이며 글꼴은 D2Coding입니다. 새 앱에서는 글자 크기를 바꿀 수 있습니다. 래퍼에서 더하거나 정한 동작은 다음과 같습니다.

- 폭이 두 칸인 글자의 한쪽만 지워지면 나머지 반쪽도 지웁니다. core는 반쪽을 남깁니다.
- 동기화 출력(`?2026`)이 끝나지 않으면 150ms 뒤에 앱이 `flush_expired_sync`를 호출해 화면에 표시합니다.
- 프로그램이 마우스를 받는 중에는 클릭과 휠을 프로그램에 보냅니다. Shift를 누르면 글을 선택할 수 있습니다.
- 프로그램이 로컬 clipboard를 바꾸는 OSC 52는 꺼 두었습니다. 허용 정책은 K14에서 정합니다.
- 탭 제목 변경과 bell은 처리하지 않습니다.
- 최소 크기는 1행 2열입니다.

알려진 제약은 두 가지입니다. 줄 길이가 화면 폭과 정확히 같아지도록 줄였다가 다시 넓히면 cursor 위치가 어긋날 수 있습니다. 글자는 보존됩니다. 기울임은 D2Coding에 기울임체가 없어 바로 선 글자로 표시됩니다.

### 원격 화면·입력 경로

RDP/VNC의 `FrameUpdate`를 `RemoteDisplayState::apply_batch`에 반영합니다. RGBA는 `Arc<Vec<u8>>` 기반이며 `source_id`는 세션 간 texture 혼합을 방지하고 `frame_seq`는 중복 업로드를 줄입니다. 첫 rect-only 배치와 큰 rect 배치는 full upload로 승격합니다.

새 앱은 바뀐 영역이 걸친 조각 이미지만 다시 올리고 화면비를 유지해 그립니다. 마우스 좌표는 패널이 실제로 그려진 위치에서 계산하며, 키는 포커스가 있는 패널의 세션에만 보냅니다. RDP는 FastPath 입력, VNC는 key/pointer 이벤트로 변환합니다.

이전 앱은 full 또는 dirty rectangle을 texture에 업로드하고 WGSL에서 화면비를 유지합니다. 마우스 좌표를 고정된 sidebar·header 크기로 계산합니다.

## 프로토콜별 구현

| 프로토콜 | 현재 구현 | 누락·검증 상태 |
|---|---|---|
| [SSH](../crates/topos-protocols/src/ssh.rs) | `russh` 기반의 개인키·agent·keyboard-interactive·password 인증, 서버 키 확인, PTY/shell, keepalive, window change, agent 전달입니다. `Client` 하나를 여러 channel이 함께 쓰며 SFTP·터널·상태 읽기가 이를 사용합니다. | gateway와 OpenSSH 인증서 지원이 없습니다. 실제 agent와 일회용 번호 서버에서 확인하지 않았습니다. |
| [Telnet](../crates/topos-protocols/src/telnet.rs) | TCP 송수신, 직접 만든 명령 해석, IAC escape, NAWS 전송입니다. | 옵션 협상에 답하지 않고 echo·line ending 설정이 없습니다. 평문 통신입니다. |
| [Serial](../crates/topos-protocols/src/serial.rs) | 비동기 read/write split, data bits·stop bits·parity·hardware flow control, 포트 목록입니다. | 실물 검증, break·신호 제어가 남아 있습니다. |
| 로컬 PTY | 탐지한 CMD·PowerShell·Bash 실행, 읽기·쓰기 스레드, 입력·resize, 종료 감지입니다. | WSL 배포판 선택과 자체 Unix runtime이 없습니다. |
| [RDP](../crates/topos-protocols/src/rdp.rs) | DNS/TCP → connect_begin → TLS → 인증서 지문 확인·공개키 추출 → connect_finalize → ActiveStage입니다. | domain 입력과 접속 중 크기 변경이 없습니다. |
| [VNC](../crates/topos-protocols/src/vnc.rs) | 접속 제한 시간, 인증, ZRLE·Tight·Raw·DesktopSizePseudo, 선택적 CopyRect·CursorPseudo, view-only·shared·재시도입니다. | JPEG·OS clipboard·SetDesktopSize와 서버별 검증이 남아 있습니다. |

### SSH 로그인

`ssh::Client::connect`가 서버 키를 확인한 뒤 `ssh_auth`가 로그인합니다. terminal, 파일 전송 탭, 터널이 모두 이 경로를 씁니다.

1. 인증 없이 요청해 서버가 허용하는 방식을 받습니다.
2. 개인키를 씁니다. 파일을 지정했으면 그 키만 쓰며, 같은 키가 agent에 있으면 agent로 서명합니다. 지정하지 않았으면 agent의 키를 4개까지 시도합니다.
3. 서버가 질문(keyboard-interactive)을 보내면 답합니다. 비밀번호만 묻는 질문에는 이미 아는 비밀번호를 먼저 씁니다.
4. 비밀번호를 씁니다. 틀리면 다시 묻습니다.

한 방식이 성공해도 서버가 다른 방식을 더 요구하면 계속합니다. 질문은 `Prompts` 채널로 화면에 보내며 한 번에 하나만 표시합니다. 답을 기다리는 동안은 접속 제한 시간을 세지 않습니다. 화면이 없으면(이전 앱) 이미 아는 값만 쓰고 실패를 알립니다.

agent는 `SSH_AUTH_SOCK`이 Windows named pipe이면 그것을, 아니면 `\\.\pipe\openssh-ssh-agent`를 열고 Pageant도 찾습니다. agent 전달을 켜지 않은 세션에서 서버가 agent를 요청하면 거절합니다.

### RDP 상세

- 새 앱은 세션에 저장한 해상도를 쓰고, 정하지 않았으면 패널 크기에 맞춥니다. 이전 앱은 Welcome preset에서 선택합니다.
- FastPath·slow-path bitmap fallback, RDP6 32bpp·RLE 16/24bpp·비압축 pixel 변환과 RemoteFX 경로가 있습니다. NSCodec은 현재 협상하지 않습니다.
- GFX PDU는 ironrdp-egfx에서 가져옵니다. Drdynvc의 `GfxProcessor`에 ZGFX 처리·surface 생성/삭제/매핑·frame acknowledge와 Uncompressed WireToSurface1 경로가 있습니다. 다른 codec과 일부 명령은 처리하지 않습니다.
- NLA 옵션을 `enable_credssp`에 전달합니다. domain과 Kerberos config는 `None`이며 TLS 신뢰는 별개입니다.
- Windows `WinClipboard`와 `CliprdrClient`가 연결됩니다. **기존 기록:** Windows 텍스트 양방향 복사·붙여넣기를 확인했습니다. 파일 복사는 양방향으로 켰습니다. xrdp가 파일 목록을 받는 것까지 확인했으며, 시험한 Ubuntu의 xrdp가 파일 내용 읽기를 지원하지 않아 실제 붙여넣기는 확인하지 못했습니다. Linux/macOS backend는 구현 대상입니다.
- rdpsnd와 native audio backend 코드가 있으나 실제 재생 테스트 완료 기록은 없습니다.
- Unicode commit·scancode·mouse·수직/수평 휠·Ctrl+Alt+End alias가 있습니다. NumPad/Navigation 충돌 키 직전에 lock state를 sync합니다.
- **기존 기록:** XRDP/LXQt desktop 전환에서 lock-state PDU가 관측되지 않아 선행 sync를 적용했습니다. 이를 모든 서버의 동작으로 확대 해석하지 않습니다.

### VNC 상세

원본 framebuffer에 RawImage·CopyRect를 반영하고 cursor overlay를 합성합니다. 주기 Refresh와 healing FullRefresh, rect 배치 병합·full-upload 승격, 성능 계측 경로가 있습니다. 튜닝값 일부는 전역 설정으로 변경할 수 있습니다.

`vnc-rs`는 풀어 낸 조각을 두 개까지만 쌓아 두므로 도착하는 대로 받아야 합니다. 받은 조각은 16ms마다 한 번에 화면으로 넘기고, 그 사이에 정한 개수나 처리 시간을 넘으면 다음 갱신까지 받지 않습니다.

자동 재시도는 설정(기본값 꺼짐)이 켜지고 한 번 연결된 뒤에만 합니다. 지수 backoff로 최대 5번 시도하며, 60초 넘게 유지한 연결이 끊기면 횟수를 처음부터 셉니다. 비밀번호 오류는 다시 시도하지 않습니다. 서버 크기 변경 수신과 클라이언트 SetDesktopSize 요청은 다른 기능입니다. 현재 Resize는 FullRefresh만 요청합니다.

## 설정과 저장

파일은 실행 파일 옆 또는 `--data-dir`로 정한 폴더에 둡니다. 비밀번호와 개인키 암호는 어느 파일에도 저장하지 않습니다. 개인키는 파일의 경로만 저장합니다.

| 파일 | 내용 | 읽지 못했을 때 |
|---|---|---|
| `topos_weaver_settings.json` | 연결 설정의 전역 값입니다. 기본값과 다른 항목만 저장합니다. 두 앱이 함께 씁니다. | 내용이 손상됐으면 `이름.damaged-날짜_시각.json`으로 옮기고 기본값으로 시작합니다. 열거나 옮기지 못했으면 다시 시작할 때까지 저장을 막습니다. |
| `topos_weaver_ui.json` | 새 앱의 화면 설정입니다. | 위와 같습니다. |
| `topos_weaver_sessions.json` | 저장 세션입니다. 형식 버전이 있습니다. | 저장을 막아 원래 파일을 보존합니다. |
| `topos_weaver_tunnels.json`, `topos_weaver_trusted.json` | 터널과 승인한 서버의 지문입니다. | 오류를 표시하고 파일을 보존합니다. |

새 앱은 임시 파일에 쓴 뒤 이름을 바꾸고, 저장에 실패하면 화면에 알립니다. 이전 앱은 실패를 로그에만 남깁니다. 진단 로그는 자료 폴더의 `logs`에 두고, 쓸 수 없으면 `%TEMP%\ToposWeaver\logs`에 둡니다.

연결 설정이 실제로 반영되는 범위입니다. 새 앱은 반영되는 항목만 화면에 표시합니다.

| 상태 | 설정 |
|---|---|
| 연결에 반영됩니다. | SSH 개인키 파일·agent 사용·agent 전달·keepalive·terminal type, Serial data/stop bits·parity·flow control, RDP NLA·audio·color depth·font smoothing·composition, VNC cursor·CopyRect·shared·view-only·접속 제한 시간·튜닝값입니다. |
| VNC에만 반영됩니다. | 전역 AutoReconnect입니다. |
| 이전 앱에만 있고 실행에 반영되지 않습니다. | CommonTimeout, Telnet LineEnding·EchoLocally, Local DefaultShell·StartupArgs·LoginMode, CompactTabStyle입니다. |
| 이전 앱의 동작하지 않는 화면입니다. | Theme 폰트·색상, View/Help 더미 항목입니다. |

## 확인된 문제

사실과 예상 영향을 기록합니다. 수정 순서와 완료 조건은 [작업 목록](development-plan.md#작업-목록)에서 관리합니다.

### 남은 문제

| ID | 확인한 사실 | 영향 | 작업 |
|---|---|---|---|
| RDP-01 | `encode_resize` 호출은 있으나 DisplayControlClient를 등록하지 않아 요청이 만들어지지 않습니다. | 접속 중에 창 크기를 바꿔도 원격 해상도가 그대로입니다. | K15 |
| RDP-02 | GFX에서 비압축 영역만 처리하고 다른 codec은 로그만 남기고 버립니다. | GFX를 쓰는 서버에서 화면 일부가 빠질 수 있습니다. | K06 |
| VNC-01 | Tight 협상 뒤 받은 JPEG 영역을 버립니다. | 서버가 JPEG를 보내면 그 영역이 갱신되지 않습니다. | K06 |
| PERF-01 | RDP·VNC 작업이 화면 갱신을 넘기는 채널에는 크기 제한이 없습니다. Telnet·Serial·로컬 셸은 16개, 새 앱의 화면으로 넘기는 채널은 64개로 제한합니다. 설정은 바꿀 때마다 바로 씁니다. | 화면보다 빠르게 쏟아지는 갱신에서 메모리가 늘 수 있습니다. 측정하지 않았습니다. | K17 |

위 항목은 소스에서 확인했습니다.

이전 `iced` 앱에만 있는 문제는 두 가지입니다. 일부 설정이 저장만 되고 반영되지 않으며(CFG-01), 원격 화면의 마우스 좌표를 고정 크기로 계산합니다(INPUT-01). 새 앱에서는 해결했으므로 이전 앱은 고치지 않습니다.

### 해결한 문제

| ID | 해결한 내용 |
|---|---|
| SEC-01 | SSH 서버 키를 무조건 허용하던 문제입니다. 새 앱은 처음 보는 키를 묻고 바뀐 키를 경고합니다. 이전 앱은 묻는 창이 없어 처음 보는 키를 허용하고, 저장한 지문이나 `known_hosts`와 다른 키만 거절합니다. |
| SEC-02 | RDP의 모든 인증서를 허용하던 문제입니다. 비밀번호를 보내기 전에 SHA-256 지문을 같은 방식으로 확인합니다. 발급 기관은 검사하지 않습니다. 이유는 [결정 사항](decisions.md#서버-신뢰와-비밀번호)에 있습니다. |
| SEC-03 | VNC clipboard 본문이 로그에 남던 문제입니다. byte 길이만 debug 로그에 남깁니다. |
| TERM-01~04 | 이전 terminal의 오류 네 건입니다. terminal을 교체한 뒤 회귀 시험이 모두 통과합니다. [K05 기록](development-log.md#k05-terminal-교체-기록)에 있습니다. |
| LIFE-01 | RDP가 Shutdown을 받고도 끝나지 않던 문제입니다. 세션이 입력 채널을 함께 닫으므로 연결된 RDP는 끝납니다. xrdp에 연속 5회 접속하는 시험도 통과합니다. 접속 중에 닫는 경우는 LIFE-02입니다. |
| LIFE-02 | 접속 중에 닫은 RDP·VNC와 키 교환 중에 닫은 SSH의 연결이 남던 문제입니다. 닫으면 바로 끊습니다. |
| LIFE-03 | Telnet·Serial이 끝난 뒤 계속 다시 접속하고, 로컬 셸의 종료를 알리지 않던 문제입니다. 모두 한 번만 알리고 끝냅니다. |
| LIFE-04 | VNC의 TCP 접속을 빼면 제한 시간이 없던 문제입니다. 모든 프로토콜의 접속과 로그인을 제한합니다. |
| TELNET-01 | 출력의 줄바꿈과 255 바이트가 사라지고, 협상 메시지가 나뉘어 오면 panic하던 문제입니다. 해석기를 직접 만들었습니다. |
| CFG-02 | 읽지 못한 설정 파일을 다음 저장 때 기본값으로 덮어쓰던 문제입니다. 손상된 파일은 다른 이름으로 남기고, 열지 못한 파일에는 저장하지 않습니다. |
| CFG-03 | 진단 로그가 실행한 위치마다 흩어지던 문제입니다. 자료 폴더에 모읍니다. |
| VNC-02 | 첫 화면이 조각조각 천천히 나타나던 문제입니다. [측정값](development-log.md#2026-12-24-vnc-화면-속도-수정)이 있습니다. |

### terminal 재현 결과

2026-10-06 분석에서 원본 terminal.rs를 포함한 임시 Rust 실행 파일로 재현했습니다. 기존 iced·vte·unicode-width 빌드 라이브러리를 사용했으며 제품 소스·GUI·네트워크는 변경하거나 실행하지 않았습니다. `_`는 NUL continuation cell입니다.

| ID | 입력·조건 | 기대 | 관측 |
|---|---|---|---|
| TERM-01 | 1행 8열, `ABCDE\r\x1b[2C\x1b[1X` | `AB DE   ` | `ABDE    ` |
| TERM-02 | 1행 4열, `ABCD\x1b[K` | 정상 처리 | `terminal.rs:237`, index 4 / length 4 panic입니다. |
| TERM-03 | 1행 8열, `BASE\x1b[?1049h\rALT\x1b[?1049l` | `BASE    ` | `ALTE    ` |
| TERM-04 | 1행 6열 `가A` 출력 후 8열 resize | `가_A     ` | 변경 전 `가_A   `, 변경 후 `가 _A    ` |

위 표는 K05에서 제거한 이전 terminal의 수정 전 관측입니다. 당시 ECH는 DCH처럼 뒤 셀을 당기고 행을 채운 cursor는 cols에 도달했으며 reflow는 continuation cell을 중복 계산했습니다. K02에서 이 세 경로를 수정했고, TERM-03은 K05의 교체로 해결했습니다. ECH/EL과 cursor 동작은 [XTerm Control Sequences](https://invisible-island.net/xterm/ctlseqs/ctlseqs.html)를 기준으로 확인했습니다.

이전 terminal의 ConPTY용 CUP/ECH 보정은 새 terminal로 옮기지 않았습니다. 같은 PowerShell 출력을 두 terminal에 넣어 비교한 결과, 보정이 글자 사이를 벌리는 오류를 만들었고 새 terminal에는 보정 없이도 PowerShell 7의 잔상이 없었습니다.

Windows PowerShell 5.1에서는 한글 명령을 history로 바꿀 때 글자가 남을 수 있습니다. 함께 설치된 PSReadLine 2.0.0이 콘솔 화면 자체에 글자를 남기기 때문이며, 이전 terminal에서도 같았습니다.

### 유지할 설계와 과거 수정

세션 ID 라우팅, 공통 입력·이벤트, RDP/VNC renderer, source_id/frame_seq, clipboard factory, 설정 roundtrip 테스트는 유지할 자산입니다.

기존 drag 종료, cache 무효화, 초기 rect-only frame의 full-upload 승격은 관련 코드가 있습니다. 과거 “무제한 history”, “모든 버그 해결”, “실사용 완료” 표현은 현재 보장으로 사용하지 않습니다. 원본은 [버그 수정 기록](archived/docs/kterm_bug_resolution_report.md)에 있습니다.

## 의존성과 라이선스

### 직접 의존성

다음 명령의 resolve graph로 2026-12-24 Windows x64 직접 의존성을 확인했습니다. 요구 범위가 아니라 lockfile에서 선택한 버전입니다.

```powershell
cargo metadata --locked --offline --format-version 1 --filter-platform x86_64-pc-windows-msvc
```

| Crate | 버전 | 메타데이터의 license |
|---|---|---|
| alacritty_terminal | 0.26.0 | Apache-2.0 |
| anyhow | 1.0.104 | MIT OR Apache-2.0 |
| bytemuck | 1.25.2 | Zlib OR Apache-2.0 OR MIT |
| chrono | 0.4.45 | MIT OR Apache-2.0 |
| encoding_rs | 0.8.44 | (Apache-2.0 OR MIT) AND BSD-3-Clause |
| env_logger | 0.11.11 | MIT OR Apache-2.0 |
| futures | 0.3.34 | MIT OR Apache-2.0 |
| gpui | 0.3.0 | Apache-2.0 |
| gpui-component | 1.1.0 | Apache-2.0 |
| gpui-kit-assets | 1.1.0 | Apache-2.0 |
| gpui_platform | 0.3.0 | Apache-2.0 |
| iced | 0.14.0 | MIT |
| image | 0.25.10 | MIT OR Apache-2.0 |
| ironrdp | 0.19.0 | MIT OR Apache-2.0 |
| ironrdp-cliprdr | 0.10.0 | MIT OR Apache-2.0 |
| ironrdp-cliprdr-native | 0.10.0 | MIT OR Apache-2.0 |
| ironrdp-core | 0.3.1 | MIT OR Apache-2.0 |
| ironrdp-dvc | 0.11.0 | MIT OR Apache-2.0 |
| ironrdp-egfx | 0.6.0 | MIT OR Apache-2.0 |
| ironrdp-input | 0.10.0 | MIT OR Apache-2.0 |
| ironrdp-rdpsnd | 0.12.0 | MIT OR Apache-2.0 |
| ironrdp-rdpsnd-native | 0.10.0 | MIT OR Apache-2.0 |
| ironrdp-tls | 0.3.2 | MIT OR Apache-2.0 |
| ironrdp-tokio | 0.14.0 | MIT OR Apache-2.0 |
| log | 0.4.35 | MIT OR Apache-2.0 |
| portable-pty | 0.9.0 | MIT |
| raw-window-handle | 0.6.2 | MIT OR Apache-2.0 OR Zlib |
| russh | 0.66.2 | Apache-2.0 |
| russh-sftp | 4.0.0 | Apache-2.0 |
| serde | 1.0.229 | MIT OR Apache-2.0 |
| serde_json | 1.0.157 | MIT OR Apache-2.0 |
| sha2 | 0.11.0 | MIT OR Apache-2.0 |
| tokio | 1.55.0 | MIT |
| tokio-serial | 5.5.0 | MIT |
| tokio-util | 0.7.20 | MIT |
| vnc-rs | 0.6.1 | MIT OR Apache-2.0 |
| windows-sys | 0.61.2 | MIT OR Apache-2.0 |
| x509-cert | 0.3.2 | Apache-2.0 OR MIT |

역할은 위 모듈·프로토콜 설명에 연결되어 있습니다. 미사용 russh-keys와 직접 async-trait 선언은 제거했습니다. ironrdp-egfx는 이동된 GFX PDU 타입을 사용하기 위해 추가했으며 OpenH264 feature는 켜지 않았습니다. picky-krb의 직접 버전 제약은 2026-12-23에 제거했습니다. 이 표는 전체 간접 의존성 고지 목록은 아니며 릴리즈마다 metadata·lockfile·license 스캔을 확인하셔야 합니다. 변경 내용은 [업그레이드 기록](development-log.md#의존성-업그레이드-기록)에 있습니다.

### MPL-2.0과 간접 의존성

**확인:** serialport 4.10.1은 MPL-2.0이며 tokio-serial의 간접 의존성입니다. tokio-serial로 바꿔 제거되었다는 과거 기록은 현재와 다릅니다. self_cell 1.3.0는 `Apache-2.0 OR GPL-2.0-only`입니다. license 선택과 배포 구성은 스캔·원문으로 확인하셔야 합니다.

MPL 코드를 변경하지 않고 직접 컴파일하여 외부 배포하는 경우에도 해당 MPL source를 얻을 위치를 안내해야 합니다. 수정했다면 MPL 대상 변경·고지·source 제공을 함께 점검하셔야 합니다. MPL 코드가 포함되지 않는 새 파일까지 자동으로 MPL이 적용되는 것은 아닙니다. [Mozilla MPL FAQ Q8·Q9·Q10·Q11](https://www.mozilla.org/en-US/MPL/2.0/FAQ/)과 [MPL 원문](license/LICENSE-MPL-2.0)을 기준으로 확인하셔야 합니다.

### 프로젝트·폰트 고지와 스캔 상태

- 프로젝트: [MIT](license/LICENSE-MIT), [Apache-2.0](license/LICENSE-APACHE), [안내](license/LICENSE)입니다.
- MPL 원문: [LICENSE-MPL-2.0](license/LICENSE-MPL-2.0)입니다.
- D2Coding: 2026-10-08에 공식 [1.4.0 릴리즈](https://github.com/naver/d2-coding-font/releases/tag/VER1.4.0)의 일반 Regular 파일로 갱신했습니다. `assets/fonts/D2Coding.ttf`로 포함하며 family는 기존과 같은 `D2Coding`입니다. [OFL 원문](../assets/fonts/OFL-1.1.txt)과 [출처·SHA-256·폰트 고지](../assets/fonts/D2Coding-LICENSE-NOTICE.txt)를 함께 배포합니다.
- [deny.toml](../deny.toml)은 allowlist·exception을 선언합니다. 고지·source 제공 완료를 의미하지는 않습니다.
- 2026-12-23에 `cargo deny check licenses bans sources`가 통과했습니다. 과거 기록은 [원본](archived/THIRD_PARTY_LICENSES.md)에 보관합니다.

## 갱신 원칙

기능을 바꾸면 이 문서의 구현과 제약, [개발·검증 계획](development-plan.md)의 상태를 함께 고칩니다. 코드 작성만으로 실서버 확인까지 끝난 것으로 적지 않습니다. 의존성을 올리면 위의 표와 라이선스 검사를 다시 확인합니다.
