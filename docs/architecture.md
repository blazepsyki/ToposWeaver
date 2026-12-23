# 구조와 구현 현황

현재 구현은 이 문서에서, 추가 기능·검증 계획은 [개발·검증 계획](development-plan.md), 실행 방법은 [README](../README.md)에서 관리합니다.

- 정리일: 2026-10-06, 한국 시간 기준입니다.
- 현재 버전: ToposWeaver 0.1.2입니다(이전 이름: kterm). 분석 출발점은 commit `6f4ec55d3d084746febf14ae2e0815875107c0b0`이며 이후 의존성·API 변경을 반영했습니다.
- **확인**은 소스·의존성·실행 결과, **기존 기록**은 과거 문서의 검증 기록, **추론**은 예상 영향입니다. 문서 통합 후 의존성을 업그레이드하고 RDP API 호환 코드를 수정했습니다. 현재 검증·예외는 개발 계획에 기록합니다.

## 새 화면(GPUI)

실행 파일은 `topos-weaver-gpui`이며 연결·terminal·저장은 아래의 공통 crate를 사용합니다. 이전 `iced` 앱은 새 앱이 대신할 수 있을 때까지 유지합니다.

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

연결 stream은 tokio 작업에서 읽고, 크기를 제한한 채널로 화면 스레드에 넘깁니다. 화면 스레드는 6ms 단위로 처리하고 쉬므로 출력이 많아도 조작할 수 있습니다. 세션을 닫으면 연결에 Shutdown을 보냅니다.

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
| [remote_keys.rs](../src/app/remote_keys.rs) | `iced` 키 이벤트를 scancode·Unicode 입력으로 바꿉니다. GPUI는 scancode를 직접 받으므로 전환할 때 제거합니다. |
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
| [moba_import.rs](../crates/topos-core/src/moba_import.rs) | MobaXterm 세션 파일을 저장 세션으로 바꿉니다. 비밀번호는 읽지 않습니다. |
| [tunnel.rs](../crates/topos-core/src/tunnel.rs) | 저장한 터널과 입력 검사입니다. |
| [local_shell.rs](../crates/topos-core/src/local_shell.rs) | COMSPEC·PATH에서 셸을 탐지하고 선택 목록을 구성합니다. |
| [logging.rs](../crates/topos-core/src/logging.rs) | 로그 파일·콘솔 출력과 RDP 추적 설정입니다. |

| `topos-protocols` | 역할 |
|---|---|
| [lib.rs](../crates/topos-protocols/src/lib.rs) | `connect`가 요청과 설정, 서버 신뢰 확인(`Hooks`)을 받아 프로토콜별 연결을 시작합니다. tokio runtime 안에서 호출해야 하며, RDP는 화면 스레드에서 호출해야 합니다. |
| [trust.rs](../crates/topos-protocols/src/trust.rs) | SSH 서버 키와 RDP 인증서의 지문을 저장한 값과 비교하고, 필요하면 화면에 묻습니다. |
| [sftp.rs](../crates/topos-protocols/src/sftp.rs), [tunnel.rs](../crates/topos-protocols/src/tunnel.rs), [monitor.rs](../crates/topos-protocols/src/monitor.rs) | `ssh::Client` 위에서 동작하는 파일 전송, 터널, Linux 상태 읽기입니다. |
| [ssh.rs](../crates/topos-protocols/src/ssh.rs), [telnet.rs](../crates/topos-protocols/src/telnet.rs), [serial.rs](../crates/topos-protocols/src/serial.rs), [rdp.rs](../crates/topos-protocols/src/rdp.rs), [vnc.rs](../crates/topos-protocols/src/vnc.rs) | 프로토콜별 연결입니다. |
| [local.rs](../crates/topos-protocols/src/local.rs), [clipboard.rs](../crates/topos-protocols/src/clipboard.rs) | 로컬 PTY와 Windows RDP clipboard backend입니다. |

| `topos-terminal` | 역할 |
|---|---|
| [lib.rs](../crates/topos-terminal/src/lib.rs) | `alacritty_terminal`을 감싼 `Terminal`입니다. 출력 해석, 화면·history·선택·크기 변경을 맡습니다. |
| [input.rs](../crates/topos-terminal/src/input.rs) | 키·마우스·붙여넣기를 terminal mode에 맞는 바이트로 바꿉니다. |
| [color.rs](../crates/topos-terminal/src/color.rs) | 색상표와 색상 계산입니다. |

### 세션과 연결 계약

앱의 탭은 Welcome·Settings·Session 중 하나입니다. `Session`은 ID, 이름, 화면(terminal 또는 원격 화면)과 입력 sender를 가지며, 없어질 때 연결에 Shutdown을 보냅니다. 이전 앱에는 저장 연결 프로필이나 명시적인 연결 수명주기 상태가 없습니다. 새 앱은 저장 세션과 `Link`(연결 중·연결됨·끝남)를 사용합니다. Welcome 입력값과 protocol 선택은 전역 `State`에서 공유합니다.

`ConnectionEvent`는 Connected·Data·Frames·Disconnected·Error이고, `ConnectionInput`은 Data·Resize·RemoteInput·SyncKeyboardIndicators·ReleaseAllModifiers·Shutdown입니다. terminal은 바이트를, 원격 화면은 scancode·Unicode·mouse 입력을 주로 사용합니다. Resize의 cols/rows는 terminal에서 문자 수, 원격 화면에서 pixel 크기입니다.

연결 이벤트는 `Task::run`의 stream으로 앱에 전달됩니다. SSH·Telnet·Serial·PTY는 unfold 기반 상태를, RDP/VNC는 worker와 채널을 사용합니다. VNC worker는 앱의 Tokio runtime에서, RDP worker는 세션별 전용 스레드에서 실행합니다. 구조가 같다고 종료·재시도 정책도 같지는 않습니다.

### terminal 경로

1. 앱이 연결 이벤트를 세션 ID로 찾아 `Session::handle_event`에 넘깁니다.
2. `Session`이 바이트를 `Terminal::advance`에 넣고, 프로그램에 돌려줄 응답을 연결로 보냅니다.
3. `TerminalView`가 `Terminal::cells`와 `cursor`를 읽어 그립니다. `revision`이 바뀌었을 때만 다시 그립니다.
4. 키·확정된 글자·붙여넣기·마우스·포커스는 `Session`을 거쳐 현재 terminal mode에 맞는 바이트로 나갑니다.

화면 상태와 제어 시퀀스 처리는 `alacritty_terminal 0.26.0`이 맡습니다. history 상한은 10,000줄이며 폰트·셀 크기는 고정입니다. 래퍼에서 더하거나 정한 동작은 다음과 같습니다.

- 폭이 두 칸인 글자의 한쪽만 지워지면 나머지 반쪽도 지웁니다. core는 반쪽을 남깁니다.
- 동기화 출력(`?2026`)이 끝나지 않으면 150ms 뒤에 앱이 `flush_expired_sync`를 호출해 화면에 표시합니다.
- 프로그램이 마우스를 받는 중에는 클릭과 휠을 프로그램에 보냅니다. Shift를 누르면 글을 선택할 수 있습니다.
- 프로그램이 로컬 clipboard를 바꾸는 OSC 52는 꺼 두었습니다. 허용 정책은 K14에서 정합니다.
- 탭 제목 변경과 bell은 처리하지 않습니다.
- 최소 크기는 1행 2열입니다.

알려진 제약은 두 가지입니다. 줄 길이가 화면 폭과 정확히 같아지도록 줄였다가 다시 넓히면 cursor 위치가 어긋날 수 있습니다. 글자는 보존됩니다. 기울임은 D2Coding에 기울임체가 없어 바로 선 글자로 표시됩니다.

### 원격 화면·입력 경로

RDP/VNC의 `FrameUpdate`를 `RemoteDisplayState::apply_batch`에 반영합니다. RGBA는 `Arc<Vec<u8>>` 기반이며 `source_id`는 세션 간 texture 혼합을 방지하고 `frame_seq`는 중복 업로드를 줄입니다. 첫 rect-only 배치와 큰 rect 배치는 full upload로 승격합니다.

Renderer는 full 또는 dirty rectangle을 texture에 업로드하고 WGSL에서 화면비를 유지합니다. 공통 keyboard 정책 뒤 RDP는 FastPath 입력, VNC는 key/pointer 이벤트로 변환합니다. mouse 좌표는 현재 고정 sidebar·header offset으로 계산합니다. pane별 viewport·focus 정책은 없습니다.

## 프로토콜별 구현

| 프로토콜 | 현재 구현 | 누락·검증 상태 |
|---|---|---|
| [SSH](../crates/topos-protocols/src/ssh.rs) | `russh` password 인증, 서버 키 확인, PTY/shell, keepalive, window change입니다. `Client` 하나를 여러 channel이 함께 쓰며 SFTP·터널·상태 읽기가 이를 사용합니다. | 개인키·agent·MFA·gateway가 없습니다. 채널이 닫히면 연결 종료로 처리합니다. |
| [Telnet](../crates/topos-protocols/src/telnet.rs) | `nectar` codec, TCP 송수신, IAC escape, NAWS 전송입니다. | 옵션 이벤트를 대부분 무시하고 echo·line ending 설정이 반영되지 않습니다. 평문 통신입니다. |
| [Serial](../crates/topos-protocols/src/serial.rs) | 비동기 read/write split, data bits·stop bits·parity·hardware flow control입니다. | 실물 검증, 포트 탐색·break·신호 제어가 남아 있습니다. |
| 로컬 PTY | 탐지한 CMD·PowerShell·Bash 실행, reader thread, 입력·resize입니다. | 셸 설정 적용·자식 종료 확인·EOF 전파가 부족하며 자체 Unix runtime은 없습니다. |
| [RDP](../crates/topos-protocols/src/rdp.rs) | DNS/TCP → connect_begin → TLS → 인증서 지문 확인·공개키 추출 → connect_finalize → ActiveStage입니다. | domain·오류 분류·취소·재접속·종료가 부족합니다. |
| [VNC](../crates/topos-protocols/src/vnc.rs) | TCP timeout, 인증, ZRLE·Tight·Raw·DesktopSizePseudo, 선택적 CopyRect·CursorPseudo, view-only·shared·재시도입니다. | JPEG·OS clipboard·SetDesktopSize와 서버별 검증이 남아 있습니다. |

### RDP 상세

- 초기 해상도는 Welcome preset에서 선택합니다. 1280×720 고정이라는 과거 기록은 현재와 다릅니다.
- FastPath·slow-path bitmap fallback, RDP6 32bpp·RLE 16/24bpp·비압축 pixel 변환과 RemoteFX 경로가 있습니다. NSCodec은 현재 협상하지 않습니다.
- GFX PDU는 ironrdp-egfx에서 가져옵니다. Drdynvc의 `GfxProcessor`에 ZGFX 처리·surface 생성/삭제/매핑·frame acknowledge와 Uncompressed WireToSurface1 경로가 있습니다. 다른 codec과 일부 명령은 처리하지 않습니다.
- NLA 옵션을 `enable_credssp`에 전달합니다. domain과 Kerberos config는 `None`이며 TLS 신뢰는 별개입니다.
- Windows `WinClipboard`와 `CliprdrClient`가 연결됩니다. **기존 기록:** Windows 텍스트 양방향 복사·붙여넣기를 확인했습니다. 파일 복사는 양방향으로 켰습니다. xrdp가 파일 목록을 받는 것까지 확인했으며, 시험한 Ubuntu의 xrdp가 파일 내용 읽기를 지원하지 않아 실제 붙여넣기는 확인하지 못했습니다. Linux/macOS backend는 구현 대상입니다.
- rdpsnd와 native audio backend 코드가 있으나 실제 재생 테스트 완료 기록은 없습니다.
- Unicode commit·scancode·mouse·수직/수평 휠·Ctrl+Alt+End alias가 있습니다. NumPad/Navigation 충돌 키 직전에 lock state를 sync합니다.
- **기존 기록:** XRDP/LXQt desktop 전환에서 lock-state PDU가 관측되지 않아 선행 sync를 적용했습니다. 이를 모든 서버의 동작으로 확대 해석하지 않습니다.

### VNC 상세

원본 framebuffer에 RawImage·CopyRect를 반영하고 cursor overlay를 합성합니다. 주기 Refresh와 healing FullRefresh, rect 배치 병합·full-upload 승격, 성능 계측 경로가 있습니다. 튜닝값 일부는 전역 설정으로 변경할 수 있습니다.

자동 재시도는 설정이 켜진 경우 오류 분류와 지수 backoff를 사용합니다. TCP connect만 timeout으로 감싸며 handshake·재시도 대기·연결 전 취소 정책은 부족합니다. 서버 크기 변경 수신과 클라이언트 SetDesktopSize 요청은 다른 기능입니다. 현재 Resize는 FullRefresh만 요청합니다.

## 설정과 저장

기본값과 다른 필드만 실행 파일 옆 JSON에 저장합니다. 파일 미존재·read/parse 실패 시 기본값으로 시작하고 write 실패는 로그만 남깁니다. text 변경마다 update에서 동기 write를 호출하며 atomic replace·debounce·schema version은 없습니다. 연결 profile과 비밀번호는 포함되지 않습니다.

| 상태 | 설정 |
|---|---|
| 연결에 반영됩니다. | SSH keepalive·terminal type, Serial data/stop bits·parity·flow control, RDP NLA·audio·color depth·font smoothing·composition, VNC cursor·CopyRect·shared·view-only·TCP timeout·튜닝값입니다. |
| VNC에만 반영됩니다. | 전역 AutoReconnect입니다. |
| 저장되지만 실행에 반영되지 않습니다. | CommonTimeout, SSH UseAgentForwarding, Telnet LineEnding·EchoLocally, Local DefaultShell·StartupArgs·LoginMode, CompactTabStyle입니다. |
| 화면 placeholder입니다. | Theme 폰트·색상, View/Help 더미 항목입니다. |

## 확인된 문제

이 절은 사실과 예상 영향을 기록합니다. 수정 순서·완료 조건은 [개발 우선순위](development-plan.md#개발-우선순위)에서 관리합니다.

| ID | 확인한 사실 | 영향·추론 |
|---|---|---|
| SEC-01 | 해결했습니다. 수정 전에는 SSH 서버 키를 무조건 허용했습니다. 새 앱은 처음 보는 키를 묻고 바뀐 키를 경고합니다. | 이전 앱은 묻는 창이 없어 처음 보는 키를 허용하고, 저장한 지문이나 `known_hosts`와 다른 키만 거절합니다. |
| SEC-02 | 해결했습니다. 수정 전에는 RDP의 모든 인증서를 허용했습니다. 지금은 비밀번호를 보내기 전에 인증서의 SHA-256 지문을 SEC-01과 같은 방식으로 확인합니다. | 발급 기관은 검사하지 않습니다. 이유와 다른 선택지는 [결정 사항](decisions.md#서버-신뢰와-비밀번호)에 있습니다. |
| SEC-03 | 수정 전 VNC Text 본문이 Data → update info 로그 → 파일로 전달되었습니다. K02에서 해당 경로를 제거하고 byte 길이만 debug 로그에 남깁니다. | 본문·개행을 포함한 clipboard 입력의 진단 로그 제외 회귀가 통과했습니다. OS clipboard 연동은 아직 없습니다. |
| TERM-01~04 | 아래 최초 분석에서 4건을 재현했습니다. K05에서 terminal을 교체한 뒤 네 건의 회귀 시험이 모두 통과합니다. | 확인한 프로그램은 [K05 기록](development-plan.md#k05-terminal-교체-기록)에 있습니다. |
| LIFE-01 | `rdp.rs`의 handle_rdp_input에서 Shutdown은 Ok(())만 반환하고 worker 루프를 종료하지 않습니다. | 종료가 지연될 수 있습니다. 실제 누수는 미측정입니다. |
| LIFE-02 | 연결 전 sender가 없고 VNC handshake·retry sleep은 취소·전체 timeout이 부족합니다. | 연결 중 탭 닫기·인증 대기에서 취소가 지연될 수 있습니다. |
| LIFE-03 | Telnet·Serial 오류 후 초기 상태로 돌아갑니다. SSH는 2026-12-23부터 채널이 닫히면 종료 상태로 바꿉니다. PTY kill/wait는 명시적으로 관리하지 않습니다. | 재시도·상태 불일치·프로세스 종료 문제의 빈도와 누수는 미측정입니다. |
| RDP-01 | encode_resize 호출은 있으나 DisplayControlClient 등록이 없습니다. | ironrdp-session 0.15.0은 채널이 없으면 None을 반환합니다. 동적 resize가 미완입니다. |
| RDP-02 | GFX capability 광고보다 codec·명령 처리가 좁습니다. | 서버별 화면 누락 가능성을 검증하고 협상·fallback을 보완해야 합니다. |
| VNC-01 | Tight 협상 후 `vnc.rs`의 JpegImage를 무시합니다. | JPEG 영역 갱신이 누락될 수 있습니다. 모든 Tight 접속 실패를 뜻하지는 않습니다. |
| CFG-01 | 일부 저장 설정을 연결·layout에서 읽지 않습니다. | UI와 실제 동작이 다릅니다. |
| PERF-01 | unbounded 채널·frame clone·설정 동기 write가 있습니다. CSI별 파일 쓰기는 K02에서 제거했습니다. | 대량 출력·고해상도에서 메모리·입력 지연 증가 가능성이 있습니다. 성능은 미측정입니다. |
| INPUT-01 | mouse 고정 offset, 원격 keyboard·CursorMoved의 viewport 제한 부재입니다. | 분할·sidebar·focus 변경에서 좌표·라우팅 오류가 예상됩니다. |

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

다음 명령의 resolve graph로 2026-12-23 Windows x64 직접 의존성을 확인했습니다. 요구 범위가 아니라 lockfile에서 선택한 버전입니다.

```powershell
cargo metadata --locked --offline --format-version 1 --filter-platform x86_64-pc-windows-msvc
```

| Crate | 버전 | 메타데이터의 license |
|---|---|---|
| alacritty_terminal | 0.26.0 | Apache-2.0 |
| anyhow | 1.0.104 | MIT OR Apache-2.0 |
| bytemuck | 1.25.2 | Zlib OR Apache-2.0 OR MIT |
| bytes | 1.12.1 | MIT |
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
| nectar | 0.4.0 | MIT OR Apache-2.0 |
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

역할은 위 모듈·프로토콜 설명에 연결되어 있습니다. 미사용 russh-keys와 직접 async-trait 선언은 제거했습니다. ironrdp-egfx는 이동된 GFX PDU 타입을 사용하기 위해 추가했으며 OpenH264 feature는 켜지 않았습니다. picky-krb의 직접 버전 제약은 2026-12-23에 제거했습니다. 이 표는 전체 간접 의존성 고지 목록은 아니며 릴리즈마다 metadata·lockfile·license 스캔을 확인하셔야 합니다. 적용 예외는 [업그레이드 기록](development-plan.md#의존성-업그레이드-기록)에 있습니다.

### MPL-2.0과 간접 의존성

**확인:** serialport 4.10.1은 MPL-2.0이며 tokio-serial의 간접 의존성입니다. tokio-serial로 바꿔 제거되었다는 과거 기록은 현재와 다릅니다. self_cell 1.3.0는 `Apache-2.0 OR GPL-2.0-only`입니다. license 선택과 배포 구성은 스캔·원문으로 확인하셔야 합니다.

MPL 코드를 변경하지 않고 직접 컴파일하여 외부 배포하는 경우에도 해당 MPL source를 얻을 위치를 안내해야 합니다. 수정했다면 MPL 대상 변경·고지·source 제공을 함께 점검하셔야 합니다. MPL 코드가 포함되지 않는 새 파일까지 자동으로 MPL이 적용되는 것은 아닙니다. [Mozilla MPL FAQ Q8·Q9·Q10·Q11](https://www.mozilla.org/en-US/MPL/2.0/FAQ/)과 [MPL 원문](license/LICENSE-MPL-2.0)을 기준으로 확인하셔야 합니다.

### 프로젝트·폰트 고지와 스캔 상태

- 프로젝트: [MIT](license/LICENSE-MIT), [Apache-2.0](license/LICENSE-APACHE), [안내](license/LICENSE)입니다.
- MPL 원문: [LICENSE-MPL-2.0](license/LICENSE-MPL-2.0)입니다.
- D2Coding: 2026-10-08에 공식 [1.4.0 릴리즈](https://github.com/naver/d2-coding-font/releases/tag/VER1.4.0)의 일반 Regular 파일로 갱신했습니다. `assets/fonts/D2Coding.ttf`로 포함하며 family는 기존과 같은 `D2Coding`입니다. [OFL 원문](../assets/fonts/OFL-1.1.txt)과 [출처·SHA-256·폰트 고지](../assets/fonts/D2Coding-LICENSE-NOTICE.txt)를 함께 배포합니다.
- [deny.toml](../deny.toml)은 allowlist·exception을 선언합니다. 고지·source 제공 완료를 의미하지는 않습니다.
- **업그레이드 검증:** `cargo deny check licenses`가 통과했습니다. allowlist의 OpenSSL이 현재 graph에 없어 license-not-encountered 경고가 있습니다. 최초 문서 통합의 offline 실패와 과거 unescaper 경고는 현재 결과와 구분합니다. 과거 기록은 [원본](archived/THIRD_PARTY_LICENSES.md)에 보관합니다.

## 근거와 갱신 원칙

source 행 번호는 기준 commit입니다. 업그레이드 후 TLS는 Cargo registry의 `ironrdp-tls-0.3.2/src/rustls.rs`, resize는 `ironrdp-session-0.15.0/src/active_stage.rs`, Serial 간접 의존성은 metadata에서 재확인했습니다. 최초 분석의 source 행 번호는 API 변경으로 달라질 수 있습니다.

기능 변경 시 이 문서의 구현·제약과 개발 계획의 검증 결과를 함께 갱신하셔야 합니다. 코드 구현만으로 실서버 검증까지 완료 처리하지 않으셔야 합니다. 이번 업그레이드에서 ironrdp-egfx 0.3.0 게시와 PDU 이동을 확인했습니다. codec 추가 기능은 활성화하지 않았으며 과거 “게시 대기” 기록을 현재 사실로 사용하지 않습니다.
