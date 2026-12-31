<img src="assets/icons/ToposWeaver.svg" alt="" width="96" height="96">

# ToposWeaver

ToposWeaver는 Windows에서 MobaXterm을 대체하는 것을 목표로 하는 Rust 데스크톱 클라이언트입니다. SSH·Telnet·Serial·로컬 셸의 terminal과 RDP·VNC의 원격 화면을 하나의 앱에서 다룹니다. 이전 프로젝트 이름은 kterm입니다. 화면은 GPUI로 만들며 실행 파일은 `topos-weaver-gpui`입니다. 이전 `iced` 앱은 2026-12-24에 지웠고, 소스는 git 이력과 `v0.1.1` 태그에 있습니다.

현재 버전은 **0.2.0-beta.7**(시험판)입니다. 연결, 저장 세션, 파일 전송, 원격 파일 편집, SSH 터널, 서버 상태 화면이 있습니다. SSH는 비밀번호, 개인키, agent, 추가 질문(MFA)으로 로그인하고, 모든 원격 접속은 SSH 서버나 프록시를 거칠 수 있습니다. RDP는 RD Gateway도 거칠 수 있습니다. X11과 Unix 도구 등은 없으며, 실제 키보드와 Serial 장비, Windows RDP 서버의 세부 기능은 아직 [확인하지 않았습니다](docs/development-plan.md#직접-확인할-항목).

## 문서 안내

현재 설명과 계획, 기술 검토는 다음 문서에서 관리합니다.

| 문서 | 내용 |
|---|---|
| [README.md](README.md) | 프로젝트 목표, 실행 방법, 기능과 주요 제약입니다. |
| [구조와 구현 현황](docs/architecture.md) | 모듈·데이터 흐름, 프로토콜·설정 구현, 확인된 문제, 의존성·라이선스입니다. |
| [개발·검증 계획](docs/development-plan.md) | 현재 상태와 진척도, 마일스톤, 작업 목록과 완료 조건, 검증, 릴리즈 체크리스트, MobaXterm 기능 비교입니다. |
| [개발 기록](docs/development-log.md) | 날짜별 구현 내용과 시험 결과, 의존성 변경 기록입니다. |
| [결정 사항](docs/decisions.md) | 새 앱을 만들면서 정한 동작과 이유, 다른 선택지, 바꿀 위치입니다. |
| [RD Gateway 지원](docs/rd-gateway-plan.md) | RD Gateway의 조사 결과와 동작, OIDC 로그인의 조건, 확인한 것과 남은 것입니다. |
| [Alacritty 구성요소 재사용 검토](docs/alacritty-integration-review.md) | Rust terminal 후보, 재사용 가능한 API·주변 crate, 교체 경계와 도입 검증 조건입니다. 2026-12-23에 적용했습니다. |
| [오픈소스 재사용과 UI 구조 검토](docs/ui-and-oss-review.md) | 재사용 후보·라이선스, UI 라이브러리 비교, 프론트엔드·백엔드 분리, 스킨·배치 설계안과 GPUI 시제품 결과입니다. 확정한 화면 구성과 참고한 프로젝트도 있습니다. |

2026-10-06 통합 이전 문서는 [docs/archived](docs/archived)에 원본 그대로 보관했습니다. 과거 기록은 백업에서, 현재 지원 여부는 위 문서에서 확인하시면 됩니다. 라이선스는 [아래](#라이선스)에 있습니다.

## 설치

Windows 10 1809 이상, 64비트에서 씁니다. [릴리즈](https://github.com/blazepsyki/ToposWeaver/releases)에서 `ToposWeaver-버전-windows-x64-setup.exe`를 받아 실행합니다.

- 관리자 권한 없이 지금 사용자에게만 설치합니다. 시작 메뉴에 추가되며, Windows 설정의 "설치된 앱"에서 지웁니다.
- 설치 프로그램에 서명이 없어 "Windows의 PC 보호" 창이 뜰 수 있습니다. 받은 파일의 SHA-256을 릴리즈의 `SHA256SUMS.txt`와 비교한 뒤 "추가 정보" → "실행"을 누릅니다.
- 새 버전은 그대로 설치하면 됩니다. 앱이 켜져 있으면 설치 프로그램이 닫을지 묻고, 닫으면 열린 연결도 끊깁니다. 설정과 세션은 유지됩니다.
- 설정, 세션 목록, 로그는 `%LOCALAPPDATA%\ToposWeaver`에 있습니다. 앱의 설정 → 정보에서 열 수 있습니다. 앱을 지워도 이 폴더와 Windows 자격 증명 관리자에 보관한 비밀번호는 남습니다.

v0.1.1까지의 릴리즈는 지금과 다른 이전 앱(`kterm.exe`)입니다.

## 실행과 빌드

Windows x64를 현재 배포 대상으로 사용합니다. Rust·Cargo와 MSVC 빌드 도구가 필요합니다. 2026-12-24에 확인한 도구는 rustc 1.100.0이며, 최소 지원 버전은 정하지 않았습니다.

저장소 루트에서 실행하시면 됩니다.

```powershell
cargo run --locked
```

옵션은 두 개입니다. `--data-dir 폴더`는 설정과 세션 목록의 위치를 정하고, `--background`는 창을 띄울 때 다른 프로그램의 포커스를 가져오지 않습니다. `.rdp` 파일의 경로를 인자로 주면 그 파일로 접속하며, 같은 자료 폴더를 쓰는 앱이 실행 중이면 그 앱에서 엽니다.

릴리즈 실행 파일을 빌드하시면 됩니다.

```powershell
cargo build --release --locked
```

실행 파일은 `target/release/topos-weaver-gpui.exe`에 생성됩니다. 시작 화면에 주소를 입력하거나 새 세션을 저장해 접속합니다. 주소에는 `rdp://`, `vnc://`처럼 프로토콜을 붙일 수 있습니다. 로컬 셸은 시스템에서 탐지한 CMD·PowerShell·Git Bash·WSL 배포판 중 하나를 선택합니다. Bash와 Unix 도구는 ToposWeaver에 포함되어 있지 않습니다.

## 현재 기능

아래 표는 코드 구현 상태입니다. 서버·장비별 동작 검증 완료를 의미하지는 않습니다.

| 영역 | 구현된 기본 경로 | 남은 제약 |
|---|---|---|
| terminal | `alacritty_terminal` 기반의 화면·색상·마우스·전체 화면 프로그램 지원, 최대 10,000줄 history, 선택·복사·붙여넣기, IME, 출력 찾기, 주소 열기, 출력 기록, 글꼴 선택, 세션별 문자 인코딩, 여러 줄 붙여넣기 확인입니다. | 실제 키보드로 IME를 확인하는 일이 남아 있습니다. 프로그램이 clipboard를 바꾸는 것(OSC 52)은 기본으로 막습니다. |
| SSH | 비밀번호·개인키(OpenSSH, PEM, PuTTY)·agent·MFA 로그인, agent 전달, 서버 키 확인, PTY, keepalive, 창 크기 전달, SFTP·SCP 파일 전송, SFTP 이어받기, 권한 변경, 원격 파일 편집(20 MB까지), 자동으로 켜고 다시 연결하는 로컬·원격·SOCKS5 터널, Linux 서버 상태 읽기입니다. | OpenSSH 인증서를 지원하지 않습니다. SCP는 서버에 `sh`와 `scp`가 있어야 합니다. 원격 파일 편집은 시험용 편집기로만 확인했습니다. 실제 agent는 Bitwarden만 확인했고, 일회용 번호 서버에서는 확인하지 않았습니다. |
| Telnet | 협상(터미널 종류, 화면 크기, echo), 줄 끝과 echo 설정, 한 줄 편집, Break입니다. | 평문 통신입니다. 네트워크 장비에서 확인하지 않았습니다. |
| Serial | 송수신과 data bits·stop bits·parity·흐름 제어, 포트 목록, 줄 끝과 echo 설정, Break, DTR·RTS 제어와 신호 표시, 장치 분리 안내와 선택적 다시 연결입니다. | 실제 장비에서 확인하지 않았습니다. |
| 로컬 셸 | CMD·PowerShell·Git Bash·WSL 배포판 탐지, 셸·인자 저장, PTY 입출력·resize입니다. | Unix 도구는 들어 있지 않습니다. |
| RDP | TLS/CredSSP, 인증서 지문 확인, bitmap·RemoteFX·GFX(H.264 포함), 도메인 로그인, 화면·입력, 접속 중 크기 변경, 클립보드(글·파일), 소리, 선택적 자동 재접속, RD Gateway(웹 로그인, 비밀번호), `.rdp` 파일 열기입니다. | Windows 서버는 접속만 확인했습니다. RD Gateway는 오픈소스 rdpgw에서만 확인했습니다. 여러 모니터와 드라이브·프린터 연결은 지원하지 않습니다. |
| VNC | ZRLE·Tight(JPEG 포함)·Raw 협상, CopyRect·커서·view-only, 접속 제한 시간·자동 재시도, 글 클립보드, 크기 변경입니다. | TigerVNC와 x11vnc에서만 확인했습니다. |
| 연결 경로 | 저장한 SSH 세션이나 SOCKS5·HTTP 프록시를 거쳐 SSH, SFTP, Telnet, RDP, VNC에 접속합니다. 거치는 서버마다 확인하고 로그인합니다. | SOCKS4, HTTPS 프록시, Windows 통합 인증은 지원하지 않습니다. |
| 비밀번호 | 접속 창에서 저장을 고른 값만 Windows 자격 증명 관리자에 보관합니다. | 다른 PC로 옮길 수 없습니다. |
| 화면 | 저장 세션(폴더·태그·즐겨찾기·검색), 탭·분할·별도 창·전체 화면, 배치 저장과 복원, 열린 세션 전체 보기, 동시 입력, 메뉴바와 빠른 실행, 원격 파일 패널과 두 칸 전송 탭, 터널 관리, 서버 상태, MobaXterm 세션 가져오기와 세션 내보내기, 테마·배경 이미지, 설정 검색, 닫기 확인입니다. | 배율이 다른 모니터는 확인하지 않았습니다. 정한 내용과 다른 선택지는 [결정 사항](docs/decisions.md)에 있습니다. |

확인 근거와 재현 결과는 [구조와 구현 현황](docs/architecture.md#확인된-문제)에 정리했습니다. 남은 기능은 [작업 목록](docs/development-plan.md#작업-목록)에서 확인하시면 됩니다.

## 마일스톤

MobaXterm의 공개 공통 기능과 Professional의 프로그램 기능을 대체하는 것이 최종 목표입니다. 마일스톤이 끝날 때마다 릴리즈하며, 우선 목표는 M3까지입니다. M1과 M2는 개발을 마쳤고 실제 환경에서의 확인과 릴리즈를 뒤로 미뤘습니다. 지금은 M3를 개발하고 있습니다.

| 마일스톤 | 버전 | 주요 내용 |
|---|---|---|
| M1 새 앱으로 교체 | 0.2 | SSH 개인키 로그인(완료), 설정 파일 보호(완료), 원격 화면 누락 수정(완료), 새 앱 릴리즈 |
| M2 서버 관리 | 0.3 | 비밀번호 보관, 경유 서버, 이어받기, 터널 재연결, 출력 검색·저장, 배치 복원(모두 개발 완료, 릴리즈 전) |
| M3 일상 업무 대체 | 0.4 | RDP·VNC 보완(개발 완료), Telnet·Serial·로컬 셸 보완(개발 완료), 원격 파일 편집(개발 완료), RD Gateway(개발 완료) |
| M4 자동화 | 0.5 | 매크로, 단축키 설정, 명령줄로 세션 열기 |
| M5 X11·Unix | 0.6 | X11 서버, Unix 도구 |
| M6 전체 범위 | 1.0 | 추가 프로토콜, RDP 장치 연결, 기업 배포, 내장 도구 |

진척도와 완료 조건은 [마일스톤](docs/development-plan.md#마일스톤), K01~K30의 상태는 [작업 목록](docs/development-plan.md#작업-목록)에 있습니다.

## RD Gateway로 접속하기

세션 편집의 "연결 경로"에서 "RD Gateway 사용"을 켜고 게이트웨이의 주소와 로그인 방식을 고릅니다. [rdpgw](https://github.com/bolkedebruin/rdpgw)처럼 OIDC로 로그인하는 게이트웨이는 "웹 브라우저에서 로그인"을 고릅니다.

1. 세션을 열면 기본 브라우저에 로그인 화면이 열립니다.
2. 로그인하면 브라우저가 연결 파일(`.rdp`)을 내려받습니다.
3. 그 파일을 앱의 기다리는 창에 끌어다 놓거나 "파일 고르기"로 고르면 접속합니다. RDP 서버의 비밀번호는 따로 묻습니다.

세션을 만들지 않고 파일만 열어도 접속할 수 있습니다. 파일 메뉴의 "원격 데스크톱 파일(.rdp) 열기"나 탐색기의 "연결 프로그램"을 씁니다. "연결 프로그램" 목록에는 앱을 설치해야 나옵니다. 게이트웨이에 필요한 설정은 [RD Gateway 지원](docs/rd-gateway-plan.md#oidc-로그인)에 있습니다.

## 설정과 로그

- 전역 설정은 실행 파일 옆 `topos_weaver_settings.json`에 저장합니다. 새 파일이 없으면 같은 폴더의 이전 `kterm_settings.json`을 읽으며, 이후 설정 저장은 새 파일에만 기록합니다. 두 파일이 모두 있으면 새 파일을 우선하고 이전 파일은 보존합니다. 기본값과 다른 값만 기록합니다.
- 같은 폴더의 `topos_weaver_sessions.json`에 저장 세션을, `topos_weaver_tunnels.json`에 터널을, `topos_weaver_trusted.json`에 승인한 서버의 지문을, `topos_weaver_ui.json`에 화면 설정을, `topos_weaver_layouts.json`에 배치를 둡니다. 비밀번호와 개인키 암호는 이 파일들에 저장하지 않으며, 개인키는 파일의 경로만 저장합니다. 접속 창에서 저장을 고른 비밀번호는 Windows 자격 증명 관리자에 보관하고, 설정의 "저장한 비밀번호"에서 지울 수 있습니다. `themes` 폴더에 GPUI Kit 형식의 테마 JSON을 넣으면 설정에서 고를 수 있습니다.
- 설정 파일이 없으면 기본값을 사용합니다. 내용이 손상된 설정 파일은 `이름.damaged-날짜_시각.json`으로 남기고 기본값으로 시작합니다. 손상된 세션 파일은 그대로 두며, 고치거나 옮길 때까지 세션을 저장하지 않습니다. 저장하지 못하면 화면에 알립니다. 자료 폴더에 쓰기 권한이 필요합니다.
- 앱 진단 로그는 실행 파일 옆(`--data-dir`을 정했으면 그 폴더)의 `logs/topos_weaver_YYYYMMDD_HHMMSS.log`에 기록됩니다. 그 폴더에 쓸 수 없으면 `%TEMP%\ToposWeaver\logs`에 기록합니다. 세션별 출력 기록과는 다른 기능입니다.
- 출력 기록을 켠 세션은 같은 폴더의 `recordings`에 글 파일을 남깁니다. 화면에 나온 비밀번호나 개인 정보도 들어갈 수 있으며 자동으로 지우지 않습니다.
- 편집하려고 받은 원격 파일은 같은 폴더의 `edit`에 두고, 편집이나 앱을 끝내면 지웁니다. 서버에 올리지 못한 파일은 남기고 다음에 시작할 때 알립니다.
- 상세 RDP 추적은 다음과 같이 켤 수 있습니다.

```powershell
$env:TOPOS_WEAVER_RDP_TRACE = '1'
cargo run --locked
```

`TOPOS_WEAVER_RDP_TRACE`가 없으면 이전 `KTERM_RDP_TRACE`도 읽습니다. 두 변수가 모두 있으면 새 변수를 우선합니다.

## 개발과 검증

```powershell
cargo test --locked
```

코드는 네 부분입니다. `crates/topos-ui-gpui`는 화면, `crates/topos-protocols`는 연결, `crates/topos-terminal`은 terminal 상태, `crates/topos-core`는 세션·저장·공통 타입·설정·로그입니다. 위 명령은 모두 시험합니다.

2026-12-31 기준 결과는 **167 passed·0 failed·44 ignored**입니다. ignored는 [실서버·로컬 셸 시험](prototypes/README.md#제품-연결-코드-시험)이며 따로 실행합니다. 다른 검사 명령과 최근 결과, 직접 확인할 항목은 [검증](docs/development-plan.md#검증)에 있습니다.

## 개인정보

ToposWeaver는 사용자가 접속하도록 지정한 서버와 프록시에만 연결합니다. 사용 기록, 오류, 설정을 개발자나 다른 곳에 보내지 않으며, 광고와 자동 업데이트도 없습니다. 세션, 설정, 로그는 이 PC에만 저장합니다. 저장 위치와 내용은 [설정과 로그](#설정과-로그)에 있습니다.

접속한 서버에는 로그인 정보, 입력한 내용, 주고받는 파일과 클립보드가 전달됩니다. RDP에 접속해 있는 동안에는 클립보드를 공유합니다. VNC의 클립보드 공유는 설정에서 끌 수 있습니다.

This program will not transfer any information to other networked systems unless specifically requested by the user or the person installing or operating it.

## 코드 서명 정책 (Code signing policy)

지금 배포하는 파일에는 서명이 없습니다. 서명을 시작하면 이 절에 서명하는 곳과 인증서의 게시자를 적습니다.

- **만드는 곳:** 릴리즈의 설치 프로그램은 이 저장소의 태그에서 [GitHub Actions](.github/workflows/release.yml)로만 만듭니다. 개인 PC에서 만든 파일은 올리지 않습니다.
- **확인하는 법:** 릴리즈마다 SHA-256 목록(`SHA256SUMS.txt`)을 함께 올립니다.
- **서명할 파일:** 이 프로젝트의 소스로 만든 실행 파일과 설치 프로그램에만 서명합니다.
- **역할:** 작성(Author), 검토(Reviewer), 릴리즈 승인(Approver)은 모두 [blazepsyki](https://github.com/blazepsyki)가 맡습니다.

## 라이선스

ToposWeaver 자체는 `MIT OR Apache-2.0`입니다. [MIT](LICENSE-MIT)와 [Apache-2.0](LICENSE-APACHE) 중 하나를 골라 적용할 수 있습니다. 따로 밝히지 않고 이 저장소에 보낸 기여에도 같은 두 라이선스를 적용합니다.

앱에 들어 있는 라이브러리의 저작권 표시와 라이선스 원문은 설치한 폴더의 `licenses\THIRD-PARTY-NOTICES.txt`에 있습니다. 앱의 설정 → 정보 → "오픈소스 라이선스"에서 열 수 있습니다. 이 파일은 설치 프로그램을 만들 때 [notices.ps1](installer/notices.ps1)이 모으므로 저장소에는 없습니다.

의존성·MPL-2.0 배포 점검과 폰트 고지는 [구조와 구현 현황의 라이선스 절](docs/architecture.md#의존성과-라이선스)에 통합했습니다. 포함된 폰트는 D2Coding 1.4.0 일반 Regular이며 [OFL 원문](assets/fonts/OFL-1.1.txt)과 [출처·폰트 고지](assets/fonts/D2Coding-LICENSE-NOTICE.txt)를 함께 제공합니다.
