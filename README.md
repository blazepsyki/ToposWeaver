# ToposWeaver

ToposWeaver는 Windows에서 MobaXterm을 대체하는 것을 목표로 하는 Rust 데스크톱 클라이언트입니다. SSH·Telnet·Serial·로컬 셸의 terminal과 RDP·VNC의 원격 화면을 하나의 앱에서 다룹니다. 이전 프로젝트 이름은 kterm입니다. GPUI로 만든 새 앱은 `topos-weaver-gpui`, 이전 `iced` 앱은 `topos-weaver`입니다.

현재 버전은 **0.1.2**입니다. 연결, 저장 세션, 파일 전송, SSH 터널, 서버 상태 화면이 있습니다. SSH 개인키 인증·gateway·X11 등은 없으며, 운영 사용 전에 해결할 연결 종료 문제가 남아 있습니다.

## 문서 안내

현재 설명과 계획, 기술 검토는 다음 문서에서 관리합니다.

| 문서 | 내용 |
|---|---|
| [README.md](README.md) | 프로젝트 목표, 실행 방법, 기능과 주요 제약입니다. |
| [구조와 구현 현황](docs/architecture.md) | 모듈·데이터 흐름, 프로토콜·설정 구현, 확인된 문제, 의존성·라이선스입니다. |
| [개발·검증 계획](docs/development-plan.md) | MobaXterm 기능 격차, 개발 우선순위·완료 조건, 서버 검증, 릴리즈 체크리스트입니다. |
| [결정 사항](docs/decisions.md) | 새 앱을 만들면서 정한 동작과 이유, 다른 선택지, 바꿀 위치입니다. |
| [Alacritty 구성요소 재사용 검토](docs/alacritty-integration-review.md) | Rust terminal 후보, 재사용 가능한 API·주변 crate, 교체 경계와 도입 검증 조건입니다. 2026-12-23에 적용했습니다. |
| [오픈소스 재사용과 UI 구조 검토](docs/ui-and-oss-review.md) | 재사용 후보·라이선스, UI 라이브러리 비교, 프론트엔드·백엔드 분리, 스킨·배치 설계안과 GPUI 시제품 결과입니다. 확정한 화면 구성과 참고한 프로젝트도 있습니다. |

2026-10-06 통합 이전 문서는 [docs/archived](docs/archived)에 원본 그대로 보관했습니다. 과거 기록은 백업에서, 현재 지원 여부는 위 문서에서 확인하시면 됩니다. 라이선스 원문은 [docs/license](docs/license)에 유지합니다.

## 실행과 빌드

Windows x64를 현재 배포 대상으로 사용합니다. Rust·Cargo와 MSVC 빌드 도구가 필요합니다. 2026-10-06 분석에서 확인한 도구는 rustc/cargo 1.94.0이며, 최소 지원 버전은 별도로 확정하지 않았습니다.

저장소 루트에서 실행하시면 됩니다. 새 앱이 실행됩니다.

```powershell
cargo run --locked
```

이전 앱은 다음과 같이 실행합니다. 태그 릴리즈는 아직 이전 앱을 배포합니다.

```powershell
cargo run --locked -p topos-weaver
```

새 앱의 인자는 두 개입니다. `--data-dir 폴더`는 설정과 세션 목록의 위치를 정하고, `--background`는 창을 띄울 때 다른 프로그램의 포커스를 가져오지 않습니다.

릴리즈 실행 파일을 빌드하시면 됩니다.

```powershell
cargo build --release --locked
```

실행 파일은 `target/release/topos-weaver-gpui.exe`에 생성됩니다. 시작 화면에 주소를 입력하거나 새 세션을 저장해 접속합니다. 주소에는 `rdp://`, `vnc://`처럼 프로토콜을 붙일 수 있습니다. 로컬 셸은 시스템에서 탐지한 CMD·PowerShell·Bash 중 하나를 선택합니다. Bash와 Unix 도구는 ToposWeaver에 포함되어 있지 않습니다.

## 현재 기능

아래 표는 코드 구현 상태입니다. 서버·장비별 동작 검증 완료를 의미하지는 않습니다.

| 영역 | 구현된 기본 경로 | 남은 제약 |
|---|---|---|
| terminal | `alacritty_terminal` 기반의 화면·색상·마우스·전체 화면 프로그램 지원, 최대 10,000줄 history, 선택·복사·붙여넣기, IME입니다. | 탭 제목·bell·OSC 52를 처리하지 않습니다. 실제 키보드로 IME를 확인하는 일이 남아 있습니다. |
| SSH | 비밀번호 인증, 서버 키 확인, PTY, keepalive, 창 크기 전달, SFTP 파일 전송, 로컬·원격·SOCKS5 터널, Linux 서버 상태 읽기입니다. | 개인키·agent·MFA와 gateway가 없습니다. |
| Telnet | 바이트 송수신, codec, NAWS 전송입니다. | 협상 처리가 제한적이며 line ending·local echo 설정이 적용되지 않습니다. 평문 통신입니다. |
| Serial | 비동기 송수신과 data bits·stop bits·parity·hardware flow control입니다. | 실물 검증과 장치 탐색·break·신호 제어가 필요합니다. |
| 로컬 셸 | 실행 파일 탐지, 셸·인자 저장, PTY 입출력·resize입니다. | 사용자 셸 설정 적용과 프로세스 종료 관리가 부족합니다. |
| RDP | TLS/CredSSP, 인증서 지문 확인, bitmap·RemoteFX, 기본 GFX, 화면·입력, Windows clipboard(글·파일)·오디오 채널입니다. | 제한된 GFX, DisplayControl 미등록, 종료 처리 문제입니다. 오디오와 파일 붙여넣기는 Windows 서버에서 확인하지 않았습니다. |
| VNC | ZRLE·Tight·Raw 협상, CopyRect·커서·view-only, TCP timeout·자동 재시도입니다. | JPEG를 버리며 OS clipboard·SetDesktopSize가 없습니다. 서버별 검증이 필요합니다. |
| 화면(새 앱) | 저장 세션(폴더·태그·즐겨찾기·검색), 탭·분할·별도 창, 열린 세션 전체 보기, 동시 입력, 빠른 실행, 원격 파일 패널과 두 칸 전송 탭, 터널 관리, 서버 상태, MobaXterm 세션 가져오기, 테마·배경 이미지, 설정 검색, 닫기 확인입니다. | 배치는 저장하지 않습니다. 정한 내용과 다른 선택지는 [결정 사항](docs/decisions.md)에 있습니다. |

확인 근거와 재현 결과는 [구조와 구현 현황](docs/architecture.md#확인된-문제)에 정리했습니다. 추가 기능과 순서는 [개발·검증 계획](docs/development-plan.md#개발-우선순위)에서 확인하시면 됩니다.

## 개발 순서

MobaXterm의 공개 공통 기능과 Professional의 프로그램 기능을 최종 대체 범위로 두고, 다음 순서로 진행하는 계획입니다. 아래 항목은 구현 완료를 의미하지 않습니다.

1. **P0 — 기존 기능 수정:** terminal 회귀·PR CI부터 시작해 panic/ECH/reflow·로그 노출, SSH/RDP 신뢰 검증, 연결 취소·종료, terminal mode, 원격 화면·입력, 설정 적용·저장을 보완합니다.
2. **P1 — 서버 관리:** 저장 profile → SSH key/agent/MFA → 자격 증명 보관·세션 이전 → SFTP → gateway·터널을 추가합니다. 검색·출력 저장과 RDP/VNC·Telnet/Serial/Local의 기본 작업도 완성합니다.
3. **P2 — 통합 환경:** 분할·원격 편집, X11·Unix 도구, 자동화·추가 프로토콜·RDP 확장을 구현합니다. X server와 Unix runtime의 배포 가능성 조사는 P1부터 시작합니다.
4. **P3 — 남은 동등성:** 기업 배포·사용자화, 내장 서버·도구·plugin을 완성합니다. 후순위 기능도 최종 대체 범위에 포함합니다.

작업별 위치·선행 조건·완료 조건은 [K01~K29 우선순위 표](docs/development-plan.md#개발-우선순위), 첫 수정 범위는 [바로 착수할 수정 범위](docs/development-plan.md#바로-착수할-수정-범위)에 있습니다. X11·Unix 환경과 후속 기능을 검증하기 전까지는 전체 기능 동등성이 완료된 것으로 판단하지 않습니다.

## 설정과 로그

- 전역 설정은 실행 파일 옆 `topos_weaver_settings.json`에 저장합니다. 새 파일이 없으면 같은 폴더의 이전 `kterm_settings.json`을 읽으며, 이후 설정 저장은 새 파일에만 기록합니다. 두 파일이 모두 있으면 새 파일을 우선하고 이전 파일은 보존합니다. 기본값과 다른 값만 기록합니다.
- 새 앱은 같은 폴더의 `topos_weaver_sessions.json`에 저장 세션을, `topos_weaver_tunnels.json`에 터널을, `topos_weaver_trusted.json`에 승인한 서버의 지문을, `topos_weaver_ui.json`에 화면 설정을 둡니다. 비밀번호는 저장하지 않습니다. `themes` 폴더에 GPUI Kit 형식의 테마 JSON을 넣으면 설정에서 고를 수 있습니다.
- 파일이 없거나 읽기·파싱에 실패하면 기본값을 사용합니다. 쓰기 실패는 로그에 기록됩니다. 실행 파일 폴더에 쓰기 권한이 필요합니다.
- 앱 진단 로그는 현재 작업 폴더의 `logs/topos_weaver_YYYYMMDD_HHMMSS.log`에 기록됩니다. 세션별 terminal 출력 저장과는 다른 기능입니다.
- 상세 RDP 추적은 다음과 같이 켤 수 있습니다.

```powershell
$env:TOPOS_WEAVER_RDP_TRACE = '1'
cargo run --locked
```

`TOPOS_WEAVER_RDP_TRACE`가 없으면 이전 `KTERM_RDP_TRACE`도 읽습니다. 두 변수가 모두 있으면 새 변수를 우선합니다.

VNC clipboard 본문을 진단 로그로 전달하던 경로와 terminal CSI별 debug 파일 쓰기를 제거했습니다. VNC는 clipboard 수신 byte 길이만 debug 로그에 기록하며 OS clipboard 연동은 후속 작업입니다.

## 개발과 검증

```powershell
cargo test --locked
```

코드는 다섯 부분입니다. `crates/topos-ui-gpui`는 새 화면, `src`는 이전 `iced` 화면, `crates/topos-protocols`는 연결, `crates/topos-terminal`은 terminal 상태, `crates/topos-core`는 세션·저장·공통 타입·설정·로그입니다. 위 명령은 모두 시험합니다.

2026-12-23 기준 테스트는 **69 passed·0 failed·16 ignored**입니다. ignored는 [실서버·로컬 셸 시험](prototypes/README.md#제품-연결-코드-시험)이며 따로 실행합니다. GitHub CI의 실행 결과와 실제 키보드 조작은 아직 확인하지 않았습니다. 새 앱의 확인 범위는 [화면 구현 기록](docs/development-plan.md#gpui-화면-구현-기록)에 있습니다. [첫 구현 기록](docs/development-plan.md#k01k02-첫-구현-기록), [업그레이드 기록](docs/development-plan.md#의존성-업그레이드-기록)과 [전체 검증 계획](docs/development-plan.md#검증-계획)에서 범위를 확인하시면 됩니다.

## 라이선스

ToposWeaver 자체는 `MIT OR Apache-2.0`입니다. [MIT](docs/license/LICENSE-MIT) 또는 [Apache-2.0](docs/license/LICENSE-APACHE)을 선택하여 적용할 수 있으며 [안내 원문](docs/license/LICENSE)을 함께 제공합니다.

의존성·MPL-2.0 배포 점검과 폰트 고지는 [구조와 구현 현황의 라이선스 절](docs/architecture.md#의존성과-라이선스)에 통합했습니다. 포함된 폰트는 D2Coding 1.4.0 일반 Regular이며 [OFL 원문](assets/fonts/OFL-1.1.txt)과 [출처·폰트 고지](assets/fonts/D2Coding-LICENSE-NOTICE.txt)를 함께 제공합니다.
