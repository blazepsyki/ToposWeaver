# 오픈소스 재사용과 UI 구조 검토

- 검토일: 2026-12-22, 한국 시간 기준입니다.
- ToposWeaver 기준: `360679977244116fbe4ff7ffb441b0c129cd0893`, 버전 0.1.2입니다.
- 상태: **UI는 2026-12-23에 GPUI로 전환하기로 결정했습니다.** 근거는 [UI 결정](#ui-결정)에 있습니다. 아래 본문은 검토 당시의 내용입니다. 지금의 상태와 남은 작업은 [개발·검증 계획](development-plan.md)에서 확인합니다.
- 확인 범위: 후보의 소스·manifest·문서·이슈, crates.io metadata와 최소 프로젝트의 `cargo check`입니다. 후보 앱의 실행과 실서버 연결은 하지 않았습니다. GPUI 시제품의 구현·측정 결과는 [시제품 결과](#시제품-결과)에 있습니다.
- **확인**은 조회한 소스·이슈·실행 결과, **판단**은 적용 제안, **미검증**은 추가 실행이 필요한 항목입니다.

## 요약

| 항목 | 현재 결론 | 상태 |
|---|---|---|
| 재사용 방식 | 앱 하나를 포크하지 않고 필요한 crate와 코드를 골라 이식합니다. | 제안 |
| UI 라이브러리 | GPUI + GPUI Kit으로 전환합니다. | 결정하고 새 앱을 구현했습니다(2026-12-23). Windows RDP 서버 확인이 남았습니다. |
| 구조 | 세션·프로토콜·테마를 UI 의존이 없는 crate로 분리합니다. | 연결·설정·세션·terminal은 적용(2026-12-23). 테마가 남아 있습니다. |
| 스킨 | 색상 테마와 화면 배치를 별도 JSON으로 나누고 묶음으로 배포합니다. | 제안 |
| `russh` 버전 고정 | 최신 IronRDP와 함께 사용할 수 있어 해제했습니다. | 제품에 적용(2026-12-23) |

논의에서 정한 요구사항은 다음과 같습니다.

- Rust 기반으로 완성합니다. `iced`는 필수가 아닙니다.
- 프론트엔드와 백엔드를 분리해 개발할 수 있어야 합니다.
- 스킨을 쉽게 적용·교체할 수 있어야 하며, 화면 배치도 자유롭게 바꿀 수 있어야 합니다.

작업 ID(K01~K29)는 [개발·검증 계획](development-plan.md#작업-목록)을 따릅니다.

## UI 결정

2026-12-23에 사용자가 `iced`에서 GPUI + GPUI Kit으로 전환하기로 결정했습니다.

- **자유 배치:** 패널 이동·분할·탭 묶음과 배치 저장·복원이 라이브러리에 있습니다. `iced`에서는 상당 부분을 직접 만들어야 합니다.
- **스킨:** JSON 테마를 실행 중에 바꿀 수 있고, 시제품의 모든 패널에 반영됐습니다.
- **성능:** 원격 화면을 그릴 때 `iced`보다 CPU와 메모리를 적게 썼습니다. 수치는 [원격 화면 성능](#원격-화면-성능)에 있습니다.
- **한글:** terminal 한글 입력과 원격 한/영·한자 키 전달을 실제 키보드로 확인했습니다.

감수하는 점은 GPUI가 1.0 이전이라 API가 바뀔 수 있다는 것과 기존 화면을 다시 만들어야 한다는 것입니다.

새 화면을 먼저 만들었고, Windows RDP 서버의 한/영 전환과 한자 변환은 새 앱으로 확인합니다. 문제가 나오면 RDP 연결 코드에서 먼저 고치고, UI 라이브러리 때문에 고칠 수 없을 때만 이 결정을 다시 검토합니다.

### 확정한 화면 구성

2026-12-23에 참고 프로젝트의 화면을 비교해 다음과 같이 정했습니다. 동작하지 않는 메뉴와 버튼은 만들지 않고, 기능을 완성할 때 화면에 추가합니다.

| 부분 | 정한 구성 | 참고한 프로젝트 |
|---|---|---|
| 큰 배치 | 양쪽 아이콘 줄과 자유 분할입니다. | OxideTerm(배치만) |
| 시작 화면 | 주소 입력, 연결 중인 화면 미리보기, 즐겨찾기입니다. | Remora, rdp-rs |
| 세션 목록 | 프로토콜 색 아이콘, 이름과 주소 두 줄, 태그입니다. | Termalith |
| 세션 편집 | 위쪽 프로토콜 탭과 고급 설정 탭이며, 저장과 저장 후 접속을 나눕니다. | MyXterm |
| 동시 입력 | 붉은 띠, 대상 표시, Esc로 중지입니다. | MobaRust |
| 파일 | 터미널 옆 원격 파일 패널과 두 칸 전송 탭입니다. | MyXterm |
| RDP·VNC 도구 | 위쪽 고정 띠이며 파일 보내기를 포함합니다. | MyXterm |
| 설정 | 왼쪽 분류, 검색, 미리보기입니다. | Termalith |
| 색 | 검정과 파랑이며 밝은 테마를 포함합니다. | MyXterm |
| 추가 | 빠른 실행, MobaXterm 가져오기, 닫기 확인, 전체 보기, 배경 이미지, 터널 관리, 서버 상태 감시입니다. | Submarine, RustConn(배치만), OxideTerm(배치만) |

화면 코드는 모두 새로 작성했습니다. GPL 프로젝트인 OxideTerm과 RustConn에서는 코드·아이콘·그림을 가져오지 않았습니다. 기본 테마의 색은 MyXterm, MobaXterm 북마크 필드의 의미는 MobaRust(둘 다 Apache-2.0)를 참고했습니다. 아이콘은 GPUI Kit에 포함된 Lucide(ISC)입니다. 구현 결과는 [개발 기록](development-log.md#gpui-화면-구현-기록)에 있습니다.

### 이전 전환 기록

첫 커밋 전에 `egui`에서 `iced`로 바꾼 기록이 [작업 목록](archived/docs/task.md)에 있습니다. 이유는 저장소에 남아 있지 않습니다. 첫 커밋(`fc0f5ad`)에 한글 조합 표시와 입력 창 위치 처리가 이미 있으므로 한글 입력이 이유였을 가능성이 크지만 추정입니다.

이전 terminal에는 한글 깨짐과 잔상을 고친 코드가 있었습니다. K05에서 terminal을 교체하면서 [버그 해결 보고서](archived/docs/kterm_bug_resolution_report.md)의 사례를 시험으로 옮겼습니다.

## 의존성 고정 해제 가능성

2026-12-23에 제품에 적용했습니다. 결과는 [업데이트 기록](development-log.md#2026-12-23-russhironrdp-업데이트)에 있으며, 아래는 적용 전 검토 내용입니다.

[개발 기록](development-log.md#최신-버전-적용-예외)에는 `russh`를 0.55.0으로 고정한 이유로 IronRDP와의 암호화 의존성 충돌이 기록되어 있습니다. 최신 버전에서는 이 충돌이 재현되지 않았습니다.

**확인:** 아래 두 조합이 Windows, rustc 1.100.0에서 `cargo check --locked`를 통과했습니다. 의존성만 선언한 빈 프로젝트의 결과입니다.

| 조합 | 포함한 주요 버전 |
|---|---|
| `iced` 유지 | `iced 0.14.0`, `russh 0.66.2`, `russh-sftp 4.0.0`, `ironrdp 0.19.0`, `alacritty_terminal 0.26.0`, `portable-pty 0.9.0`, `vnc-rs 0.6.1` |
| GPUI 전환 | `gpui 0.3.0`, `gpui-component 1.1.0`, `russh 0.66.2`, `russh-sftp 4.0.0`, `ironrdp 0.19.0`, `alacritty_terminal 0.26.0` |

- 두 조합 모두 `picky 7.0.0-rc.31`을 사용합니다. `iced` 조합에서는 `picky-krb 0.13.3`과 `sspi 0.24.0`이 선택된 것을 확인했습니다. 현재의 `picky-krb =0.12.4` 고정도 함께 해제해야 합니다.
- **미검증:** ToposWeaver 코드의 RDP API 변경 대응, release 빌드·링크, 테스트와 실서버 회귀입니다.
- **확인:** 이후 만든 시제품에서 `gpui_platform 0.3.0`, `ironrdp 0.19`, `alacritty_terminal 0.26`, `portable-pty 0.9`, `vnc-rs 0.6.1`을 함께 release 빌드하고 실행했습니다. 시제품에는 `russh`를 넣지 않았습니다.

## 재사용 후보

### 코드 이식이 가능한 후보

| 프로젝트 | 라이선스 | 핵심 장점 | 연결 작업 | 주의점 |
|---|---|---|---|---|
| [MyXterm](https://github.com/adramelech/MyXterm) | Apache-2.0 | SSH·SFTP·터널·세션·자격 증명·인증서 신뢰 crate가 GPUI에 직접 의존하지 않습니다. MobaXterm·PuTTY·SecureCRT 세션을 가져옵니다. | K03, K08~K13 | 2026-11-27에 생성된 사실상 1인 프로젝트입니다. 자체 기능표 257개 중 138개가 `planned`입니다. X 서버는 포함하지 않습니다. |
| [Termalith](https://github.com/mehaskari/Termalith) | MIT | `app-core`가 여러 UI에서 공유할 서비스 계층이며 Tauri·React에 의존하지 않습니다. 프로토콜 crate가 작고 FTP·HTTP·TFTP 내장 서버와 Windows X 서버 실행 관리가 있습니다. | K09~K13, K21, K29 | 사용자가 적은 1인 프로젝트입니다. |
| [DeskVNC](https://github.com/psmux/DeskVNC) | MIT 또는 Apache-2.0 | 자체 VNC 코어에 JPEG·SetDesktopSize·확장 클립보드 코드가 있습니다. `ProtocolDriver`로 프로토콜을 공통 명령·이벤트로 다룹니다. | K06, K15, 구조 분리 | 앱은 Tauri이지만 `vnc-core`는 Tauri에 의존하지 않습니다. |
| [yserver](https://github.com/joske/yserver) | MIT | Rust X11 서버입니다. X 창을 개별 Windows 창으로 표시하고 클립보드를 공유하며 `xauth.exe`를 제공합니다. XDMCP 코드도 있습니다. | K18, K21, K26 | Windows 11과 Vulkan 1.3이 필요하고 `ssh -X`를 지원하지 않습니다(`-Y`만 가능). Windows 배포본의 XDMCP 포함 여부와 한글 입력은 미검증입니다. |
| [rdp-rs](https://github.com/rennerdo30/rdp-rs) | MIT 또는 Apache-2.0 | RDP를 직접 구현했으며 H.264·드라이브·프린터·스마트카드·다중 모니터 지원을 명시합니다. | K15, K27 | 1인 프로젝트이고 검증 사례가 적습니다. IronRDP 대체보다 참고 구현으로 봅니다. |
| [MobaRust](https://github.com/OthmaneBlial/MobaRust) | Apache-2.0 | MobaXterm 세션 이전과 원격 파일 편집에 집중합니다. | K10, K20 | Tauri 앱입니다. RDP·VNC는 실험 단계이며 X 서버가 없습니다. |

기반 라이브러리는 `alacritty_terminal`, `russh`, `russh-sftp`, IronRDP를 우선합니다. MyXterm과 Remox도 `alacritty_terminal 0.26.0`을 사용하며, 이는 [기존 terminal 검토](alacritty-integration-review.md)의 방향과 같습니다.

### 참고만 하는 후보

아래 프로젝트는 GPL 또는 AGPL입니다. 코드를 가져오면 결과물을 현재의 `MIT OR Apache-2.0` 조건으로 배포할 수 없으므로 기능과 설계만 참고합니다.

| 프로젝트 | 라이선스 | 참고할 부분 |
|---|---|---|
| [Oryxis](https://github.com/wilsonglasser/oryxis) | AGPL-3.0 | `iced` 기반 terminal·분할·IME, UI와 terminal 테마의 JSON 분리입니다. |
| [OxideTerm](https://github.com/AnalyseDeCircuit/oxideterm) | GPL-3.0 | GPUI 기반 구성, GPUI에 의존하는 crate와 그렇지 않은 crate의 분리, 테마 편집기입니다. |
| [RustConn](https://github.com/totoshko88/RustConn) | GPL-3.0 | 세션 가져오기·점프 호스트·자동화입니다. Windows는 WSLg로 지원합니다. |
| [Remox](https://github.com/haritsandrean/remox) | GPL-3.0 | Slint 기반 구성과 Windows 배포입니다. |

### 제외한 후보

- [x11anywhere](https://github.com/KarpelesLab/x11anywhere): 라이선스 파일을 확인하지 못했습니다.
- [crystalx](https://github.com/jvanderberg/crystalx): README에서 Windows는 컴파일만 했고 실행한 적이 없다고 밝힙니다.
- `ColeEkaterina1986/mremoteng`, `Jiangtanvi1993/devolutions-remote-desktop-manager`: 유명 제품 이름을 사용하지만 2026-12-13에 함께 생성된 개인 저장소입니다. 사칭이 의심되므로 사용하지 않습니다. 코드를 분석해 확인한 결론은 아닙니다.

### 라이선스 처리

- MyXterm·MobaRust처럼 Apache-2.0만 제공하는 코드를 포함하면 해당 부분에는 MIT를 선택할 수 없습니다. 파일별 출처, 저작권 고지, 변경 사실과 NOTICE를 유지합니다.
- MIT 코드는 저작권 고지와 라이선스 원문을 유지합니다.
- yserver가 요구에 맞지 않으면 VcXsrv를 별도 프로그램으로 동봉하는 방법이 있습니다. [Cablebag](https://github.com/maferick/cablebag)이 이 방식을 사용합니다. VcXsrv는 GPL-3.0이므로 원문과 소스 제공 조건을 따로 충족해야 합니다.

## UI 라이브러리

### 프로젝트별 사용 현황

| 라이브러리 | 사용 프로젝트 |
|---|---|
| GPUI | MyXterm, OxideTerm, [OpenRemote](https://github.com/OkkyRoyDirgantara/open-remote) |
| Tauri + React | MobaRust, [Submarine](https://github.com/SinaXhpm/Submarine), Termalith, DeskVNC, [sortOfRemoteNG](https://github.com/supermarsx/sortOfRemoteNG) |
| Tauri + Svelte | Cablebag |
| `iced` | ToposWeaver, Oryxis(수정한 포크) |
| egui | [Quasar](https://github.com/qzartec/quasar)(수정본), [AdminCraft](https://github.com/Modding/AdminCraft) |
| Slint | Remox |
| GTK4 | RustConn |
| `winit` + `softbuffer` | crystalx, rdp-rs의 Remora |

### 비교

| 라이브러리 | 장점 | 문제점 | 판단 |
|---|---|---|---|
| GPUI + [GPUI Kit](https://github.com/longbridge/gpui-kit) | 도킹·분할·표·트리·가상 목록이 있고, JSON 테마를 실행 중 다시 읽습니다. 배치도 JSON으로 저장·복원합니다. Apache-2.0입니다. | GPUI는 1.0 이전이며 API가 바뀔 수 있습니다. 공개 API에서 커스텀 셰이더를 확인하지 못했습니다. | 1순위 |
| `iced` 0.14 | 기존 화면과 `wgpu` 원격 화면 렌더러를 유지합니다. `pane_grid`로 분할과 끌어 옮기기가 가능합니다. | 탭 묶음·도크·배치 저장을 직접 만들어야 합니다. 기본 팔레트는 6색이며 공식 문서에서 실험적이라고 밝힙니다. | 대안 |
| Tauri | HTML·CSS로 화면을 가장 자유롭게 구성합니다. 도킹 라이브러리도 있습니다. | WebView2와 xterm.js에 한글·CJK 입력 이슈가 열려 있습니다. 원격 화면을 웹뷰로 전달해야 합니다. | 시제품에서 제외 |
| Slint | 화면을 `.slint`로 분리하며 `slint-interpreter`로 실행 중 불러올 수 있습니다. | 도킹 위젯이 없고 terminal을 직접 그려야 합니다. GPL·상용·무료(출처 표시 의무) 중에서 선택해야 합니다. | 후순위 |
| egui | 개발이 빠르고 갱신이 활발합니다. | 세밀한 스킨 적용에 불리하다고 판단했습니다. | 제외 |
| GTK4 | Linux에서 성숙합니다. | 확인한 RustConn 사례에서 Windows는 WSLg로 실행합니다. | 제외 |

### GPUI의 확인 필요 사항

- **한글 입력:** Zed의 Windows 한/영 키 이슈([#39971](https://github.com/zed-industries/zed/issues/39971), [#40335](https://github.com/zed-industries/zed/issues/40335))는 닫혔고, 한자 키 이슈([#46319](https://github.com/zed-industries/zed/issues/46319))는 열려 있습니다. 시제품에서는 실제 키보드의 한/영·한자 키가 RDP·VNC 시험 서버에 전달됐고 terminal 한글 입력도 정상이었습니다. xrdp와 TigerVNC에서는 한자 변환까지 확인했습니다.
- **원격 화면:** 현재 [remote_display/mod.rs](../src/remote_display/mod.rs)는 `iced`의 `wgpu` 셰이더 위젯을 사용하므로 그대로 옮길 수 없습니다. MyXterm은 화면을 타일로 나누고 변경된 타일을 이미지로 다시 만들어 그립니다. 시제품도 같은 방식이며 결과는 [시제품 결과](#원격-화면-성능)에 있습니다.
- **분할선 조절:** 분할선을 끌 때 크기 조절이 마우스보다 늦다는 이슈([#2488](https://github.com/longbridge/gpui-kit/issues/2488))가 열려 있습니다. 시제품에서는 약 한 프레임 안에 따라왔습니다.

### Tauri를 제외한 근거

- WebView2에서 한글 조합을 지운 직후 클릭하거나 포커스를 옮기면 브라우저 프로세스가 종료된다는 이슈([#5808](https://github.com/MicrosoftEdge/WebView2Feedback/issues/5808))가 열려 있습니다.
- xterm.js에는 빠른 IME 입력 시 확정된 글자가 누락된다는 이슈([#6089](https://github.com/xtermjs/xterm.js/issues/6089))와 CJK IME에서 Ctrl 조합·Escape가 누락된다는 이슈([#6065](https://github.com/xtermjs/xterm.js/issues/6065))가 열려 있습니다.
- terminal의 한글 입력이 핵심 기능이므로 현재는 위험이 크다고 판단했습니다. 해당 이슈를 직접 재현하지는 않았습니다.

## 프론트엔드와 백엔드 분리

### 확인한 방식

| 방식 | 사례 | 적용 판단 |
|---|---|---|
| crate 분리 | Termalith `app-core`, DeskVNC `remote-core`, MyXterm의 프로토콜 crate | 기본 구조로 채택하는 방안을 제안합니다. |
| 프로세스 분리 | MyXterm은 RDP·VNC를 탭마다 보조 프로세스로 실행하고 파이프로 통신합니다. | 엔진 장애 격리가 필요할 때 RDP·VNC에 적용합니다. |
| 언어·플랫폼 분리 | Tauri의 Rust/웹 구성, [Crux](https://github.com/redbadger/crux)의 공용 코어와 플랫폼별 UI | Crux는 모바일·웹 공유가 주목적이므로 현재 범위에는 과합니다. |

### 분리 결과

2026-12-23에 연결·설정·세션과 terminal 상태를 [topos-core](../crates/topos-core/), [topos-protocols](../crates/topos-protocols/), [topos-terminal](../crates/topos-terminal/)로 옮겼습니다. 세 crate는 UI 라이브러리에 의존하지 않습니다.

- `iced` 키를 scancode로 바꾸는 [remote_keys.rs](../src/app/remote_keys.rs)는 앱에 남겼습니다. 시제품의 GPUI 화면은 scancode를 직접 받으므로 공용 키 타입이 필요하지 않습니다.
- 앱의 [terminal.rs](../src/terminal.rs)에는 `iced`로 그리는 위젯만 남겼습니다. GPUI로 이식할 때 이 파일을 바꿉니다.

### 제안 구조

```text
topos-core       세션·프로필·설정, 명령/이벤트 정의
topos-protocols  SSH·SFTP·RDP·VNC·Telnet·Serial
topos-terminal   alacritty_terminal 래퍼, 화면 스냅샷
topos-theme      스킨 형식·검증·기본값
topos-ui-*       화면·입력, 선택한 UI 라이브러리에 의존
```

- `topos-ui-*`만 UI 라이브러리에 의존합니다. 나머지 crate의 의존성 그래프에 UI 라이브러리가 없는지 CI에서 검사합니다.
- **연결과 세션 상태는 백엔드가 소유합니다.** GPUI Kit은 배치를 불러올 때 패널을 다시 만들므로, 패널이 연결을 소유하면 배치 변경 중 연결이 끊길 수 있습니다. 패널에는 세션 ID만 둡니다.

## 스킨과 화면 배치

### GPUI Kit의 지원 범위

| 동작 | 확인 결과 |
|---|---|
| 색상·글꼴·글자 크기·모서리 반경 | 테마 JSON 형식에 있습니다. 테마 폴더 변경을 감시해 다시 읽습니다. |
| 패널 이동·분할·탭 묶음 | 지원합니다. |
| 좌·우·하단 도크의 크기·접기, 배치 잠금 | 지원합니다. |
| 배치 저장·복원 | `DockArea::dump`·`load`와 직렬화 가능한 `DockAreaState`가 있습니다. |
| 알 수 없는 패널이 있는 배치 | 자리 표시로 바꾸고 원래 상태를 보존합니다. |
| 상단 도구 모음·메뉴 위치 | 상단 도크가 없으므로 직접 구현합니다. |
| 패널을 별도 창으로 분리 | 도킹 코드에서 지원을 확인하지 못했습니다. 시제품에서는 패널을 빼서 새 창에 넣는 방식으로 직접 구현했습니다. |
| 스킨이 화면 구성 요소 자체를 새로 정의 | JSON 스킨의 범위를 벗어납니다. |

GPUI Kit의 GPUI Shell은 화면을 JavaScript로 작성하고 다시 불러오는 기능입니다. 공식 문서에서 실험 단계이며 스크립트에서 도킹 패널을 사용할 수 없다고 밝히므로 현재 설계에는 포함하지 않습니다.

### 제안 형식

```text
skins/<이름>/
  skin.json      이름·버전·제작자·형식 버전
  theme.json     색상·글꼴·모서리
  layout.json    패널 위치·크기·탭 묶음
  options.json   메뉴·도구 모음 위치, 아이콘 크기, 표시 항목
```

- 세션 목록, terminal, SFTP, RDP/VNC, 터널, 로그를 독립된 패널로 만듭니다.
- 스킨의 기본 배치와 사용자가 바꾼 배치를 따로 저장합니다. 스킨을 업데이트해도 사용자 배치를 유지하고 기본값으로 되돌릴 수 있어야 합니다.
- 스킨을 바꿀 때 색상만 적용할지 배치까지 적용할지 선택하게 합니다.
- 화면 코드에는 색상값 대신 `배경`, `강조`, `위험` 같은 의미 이름을 사용합니다. 현재는 색상이 코드에 직접 적혀 있고 [테마 설정](../src/ui/settings.rs)은 표시만 됩니다.
- `layout.json`은 GPUI Kit 형식을 그대로 노출하지 않고 자체 형식에서 변환하는 방안을 우선 검토합니다. UI 라이브러리 교체나 버전 변경의 영향을 줄이기 위해서입니다.

## 진행 순서와 결정 기준

아래는 제안이며 완료 목록이 아닙니다.

1. **의존성을 올립니다.** 완료했습니다. `russh`와 IronRDP의 버전 고정을 해제했습니다.
2. **백엔드를 분리합니다.** 완료했습니다. 연결·설정·세션과 terminal 상태를 UI에서 분리했습니다.
3. **GPUI 시제품을 만듭니다.** 제품 코드와 분리된 폴더에서 아래 항목을 확인합니다.
4. **UI를 결정합니다.** GPUI로 결정했습니다. 근거는 [UI 결정](#ui-결정)에 있습니다.
5. **기능을 이식합니다.** terminal core(K05, 교체 완료), 신뢰 검증(K03), 세션(K08), SSH·SFTP(K09~K13), VNC(K15), X11(K18·K21) 순서로 진행합니다.

### 시제품 확인 항목

- [ ] 한글 조합, 한/영 전환, 한자 변환, 후보 창 위치가 정상입니다. **(필수)** terminal 한글과 xrdp·TigerVNC의 한/영 전환·한자 변환은 확인했습니다. Windows RDP 서버가 남아 있습니다. terminal의 한자 변환은 확인 대상에서 제외했습니다.
- [x] 1080p와 4K RDP 화면의 갱신 속도, CPU·메모리 사용량을 현재 `iced` 구현과 비교했습니다. **(필수)**
- [x] 세션을 연결한 채 배치를 바꿔도 연결과 화면이 유지됩니다. **(필수)**
- [x] 배치를 저장하고 재시작하면 복원됩니다.
- [x] 패널을 별도 창으로 떼었다가 다시 붙일 수 있습니다.
- [x] terminal에 대량 출력이 있을 때 입력이 지연되지 않습니다.
- [x] 분할선을 끌 때 지연이 사용에 지장을 주지 않습니다.
- [x] 실행 중 테마 교체가 모든 패널에 반영됩니다.

남은 필수 항목은 화면 이식 전에 확인합니다. 문제가 나왔을 때의 처리 기준은 [UI 결정](#ui-결정)에 있습니다.

## 시제품 결과

2026-12-22에 [prototypes](../prototypes/README.md)의 시제품으로 측정했습니다. 제품 코드는 변경하지 않았습니다.

**판단:** GPUI 채택을 막는 문제는 발견하지 못했습니다. Windows RDP 서버의 한/영 전환과 한자 변환은 아직 확인하지 않았습니다.

### 시험 조건

- Windows 11, Ryzen 7 9800X3D, RX 9070 XT, release 빌드입니다. PC를 원격 데스크톱(1920x1080, 66Hz)으로 사용하는 중에 측정했습니다.
- 성능과 동작 시험의 원격 서버는 이 PC의 Windows에서 실행한 시험 서버입니다. 화면을 보내고 키를 기록하기만 합니다. RDP는 `ironrdp-server`, VNC는 직접 만든 RFB 3.8 서버이며 60fps로 화면을 보냅니다.
- 자동 시험은 시제품 창에 Windows 메시지를 보내는 방식입니다. 한/영·한자 키와 terminal 한글은 사용자가 실제 키보드로도 확인했습니다.

### 원격 화면 성능

RDP·VNC 처리를 빼고 같은 합성 화면을 그리는 부분만 비교했습니다. CPU는 코어 하나를 100%로 표시하며 합성 화면을 만드는 비용을 포함합니다. 두 차례 측정한 범위입니다.

| 화면 | 갱신 영역 | GPUI fps | GPUI CPU | GPUI 메모리 | `iced` fps | `iced` CPU | `iced` 메모리 |
|---|---|---|---|---|---|---|---|
| 1080p | 일부 | 59.2~59.5 | 6~7% | 124~126MB | 60.0 | 54~62% | 413~415MB |
| 1080p | 전체 | 59.1~59.6 | 10~17% | 154~162MB | 60.0~60.1 | 61~68% | 402~409MB |
| 4K | 일부 | 59.6~59.8 | 4~6% | 292MB | 59.1~59.7 | 68~76% | 494~497MB |
| 4K | 전체 | 59.0~59.8 | 91~105% | 379MB | 59.2~59.7 | 134~144% | 585~586MB |

- GPUI의 1080p 전체 갱신은 첫 측정에서 한 번 32.6fps가 나왔습니다. 이후 네 번은 표의 범위였으며 원인은 확인하지 못했습니다.
- 화면 도착부터 그리기까지의 중앙값은 GPUI 8~17ms, `iced` 1~18ms입니다. 측정 지점이 서로 달라 우열 비교에는 쓰지 않습니다.
- 4K 전체 갱신을 22초 유지하는 동안 GPUI의 메모리는 늘지 않았습니다.

UI 없이 프로토콜만 처리한 결과는 다음과 같습니다.

| 화면 | 갱신 영역 | RDP fps | VNC fps |
|---|---|---|---|
| 1080p | 일부 | 59.6 | 58.4 |
| 1080p | 전체 | 59.4 | 59.8 |
| 4K | 일부 | 58.4 | 58.0 |
| 4K | 전체 | **15.6** | 40.4 |

**판단:** 4K 전체 갱신의 RDP는 UI가 아니라 RemoteFX 처리에서 막힙니다. 클라이언트가 코어 하나의 93%를 사용했습니다. UI 라이브러리를 바꿔도 해결되지 않으므로 타일 병렬 디코딩이나 H.264를 별도로 검토해야 합니다. 4K 전체 갱신에서 RDP와 VNC를 시제품에 동시에 표시하면 각각 10.7fps, 30fps였습니다.

### 동작 시험

| 항목 | 결과 |
|---|---|
| 배치 변경 | 60회 바꾸는 동안 RDP·VNC·terminal 연결이 유지되고 재접속이 없었습니다. 화면 갱신이 가장 오래 멈춘 시간은 137~170ms입니다. |
| 분할선 끌기 | 마우스를 따라오는 시간은 중앙값 15.3ms, 최대 16.8ms입니다. 4K 전체 갱신 중에는 중앙값 22ms, 최대 38ms입니다. |
| 배치 저장·복원 | 재시작 후 같은 배치로 열렸습니다. 배치 파일에 주소와 비밀번호가 없습니다. |
| 별도 창 | 분리와 재결합 모두 연결을 유지했습니다. |
| 테마 | 파일을 고치면 약 15ms 후 반영됩니다. 파일이 잘못되면 쓰던 테마를 유지합니다. |
| 대량 출력 중 입력 | 초당 약 16MB를 출력하는 동안 다른 terminal의 입력 표시는 중앙값 15.4ms로, 출력이 없을 때와 차이가 없었습니다. |
| 원격 키 | 한/영, 한자, 오른쪽 Alt·Ctrl, 일반 키, Enter, 방향키의 누름과 뗌이 RDP 서버에 도착했습니다. VNC에는 한/영과 한자가 각각 `0xff31`, `0xff34`로 도착했습니다. |
| 원격 키(실제 키보드) | 한/영과 한자 키의 누름과 뗌이 모두 짝이 맞게 도착했습니다. RDP는 누름 17회·뗌 17회, VNC는 누름 11회·뗌 11회입니다. 사용한 101키 A형 키보드에서는 한/영이 오른쪽 Alt(`E0 38`), 한자가 오른쪽 Ctrl(`E0 1D`)로 전달됩니다. |
| 로컬 IME | RDP·VNC 패널에서 꺼지고 terminal에서 켜집니다. |
| terminal 한글 | 조합 중인 글자와 조합 창 위치가 정상입니다. 사용자가 실제 키보드로 입력해 한글이 정상으로 표시되는 것을 확인했습니다. |

### xrdp·TigerVNC 시험

시험 전용 WSL 배포판(Ubuntu 26.04)에 xrdp 0.10.1, TigerVNC 1.15.0, ibus-hangul 1.5.5를 설치해 확인했습니다. 원격 입력 창에서 영문, 한/영 전환, `한`, 한자 변환, 한/영 전환, 영문을 차례로 입력해 `a한 韓b`가 되는지 비교했습니다. 키는 프로그램으로 보냈습니다.

| 서버 | 결과 |
|---|---|
| TigerVNC | 통과했습니다. 한자 후보 창도 정상으로 표시됩니다. |
| xrdp, 기본 설정 | **실패했습니다.** 연결과 화면, 영문 입력은 정상이지만 한/영과 한자 키가 오른쪽 Alt와 Ctrl로 처리됩니다. |
| xrdp, 한국어 키보드 설정 추가 | 통과했습니다. 새 세션으로 세 번 반복한 결과가 같습니다. |

- xrdp는 키보드 세부 종류 3을 Mac으로 봅니다. Windows에서는 3이 한국어 101키 A형입니다. 세부 종류 0·6이나 전용 키 신호(`0x72`, `0x71`)를 보내도 기본 설정에서는 동작하지 않았습니다. 서버의 `/etc/xrdp/xrdp_keyboard.ini`에 `keyboard_type=8`, `keyboard_subtype=3`, `variant=kr104` 항목이 필요합니다. 전체 내용은 [setup.sh](../prototypes/wsl-server/setup.sh)에 있습니다.
- 여러 계정이 동시에 로그인했을 때 일부 세션의 자판이 `us`로 잡힌 적이 있습니다. 원인은 확인하지 않았습니다.
- 시제품 창을 통한 VNC 시험에서 보내지 않은 왼쪽 Alt가 한 번 기록됐습니다. 이후 창을 통한 6회와 창 없는 6회에서는 나타나지 않았습니다. 사용자의 키 입력이 섞였는지는 확인하지 못했습니다.

### 확인하지 못한 항목

- 다른 종류의 한국어 키보드입니다. 일부는 한/영·한자 키의 뗌 신호를 보내지 않을 가능성이 있습니다.
- Windows RDP 서버입니다. NLA 인증과 한/영 전환, 한자 변환을 확인해야 합니다. xrdp와 키 해석 방식이 달라 위 결과로 대신할 수 없습니다.
- xrdp·TigerVNC의 장시간 사용과 성능, 다른 VNC 서버입니다.
- 배율이 다른 다중 모니터, 원격 데스크톱을 거치지 않은 환경의 성능, macOS·Linux입니다.

확인 방법은 [시제품 안내](../prototypes/README.md#직접-확인하기)에 있습니다.

### 제품에 반영할 점

- 원격 키는 GPUI의 키 이벤트로 보낼 수 없습니다. 이벤트에 scancode가 없어 시제품은 자기 스레드의 메시지 훅에서 읽습니다. 이 부분은 Windows 전용입니다.
- RDP 접속 시 PC의 한국어 키보드 세부 종류를 서버에 보내야 합니다. 101키 A형은 한/영이 오른쪽 Alt로 전달되므로 서버가 이 값으로 구분합니다. 시제품은 값을 읽고, 알 수 없으면 A형으로 보냅니다. Windows 서버의 해석은 미검증입니다.
- 비밀번호를 저장한 RDP 연결은 자동 로그인 표시(`autologon`)를 함께 보내야 합니다. 보내지 않으면 xrdp가 로그인 창을 다시 띄웁니다.
- xrdp에 연결할 때 한/영이 동작하지 않으면 서버 설정을 안내해야 합니다.
- GPUI는 비활성 창을 약 30fps로 제한합니다. 원격 화면을 계속 갱신하려면 `inactive_frame_interval`을 `None`으로 설정해야 합니다.
- 시제품은 서버 인증서를 확인하지 않습니다. 제품에는 K03의 신뢰 검증이 필요합니다.
- Alt+Tab과 Windows 키의 원격 전달, 로컬 단축키 예외는 시제품에 없습니다.

### 아직 결정하지 않은 사항

- 4K RDP 성능 개선 방식(RemoteFX 병렬 디코딩 또는 H.264)
- (정함) SSH·SFTP는 다른 프로젝트에서 옮기지 않고 `russh`와 `russh-sftp`로 새로 작성했습니다.
- VNC에서 `vnc-rs`를 유지할지 DeskVNC의 `vnc-core`로 교체할지
- X 서버로 yserver를 동봉할지, VcXsrv를 사용할지, 사용자가 설치한 서버만 사용할지
- H.264 디코더의 라이선스·특허와 배포 방식

## 출처와 확인 시점

버전과 이슈 상태는 2026-12-22 조회값입니다. 활발히 바뀌는 프로젝트가 많으므로 도입 시점에 다시 확인합니다. 소스 확인에 사용한 commit은 다음과 같습니다.

| 저장소 | commit |
|---|---|
| adramelech/MyXterm | `13d0cd1d1a302d24fa6ba72275dfe78893b2ebaa` |
| mehaskari/Termalith | `ea7d0f38cfc095bf143482da4b56341917a96a14` |
| psmux/DeskVNC | `10f194dcaf9948fa09ba364ebfdc46af7133a29b` |
| joske/yserver | `0159053dce393de59defb36045ad26549c41b96a` |
| rennerdo30/rdp-rs | `68ae7943a39303144bb10a54b2059d5a796f5c86` |
| OthmaneBlial/MobaRust | `d90e0646f8fbe044f784ba2c9b457924de286e64` |
| wilsonglasser/oryxis | `aa89530578a046f88c119ff39e8b8ad70c6265b0` |
| AnalyseDeCircuit/oxideterm | `0f23fe45a1ed0d14f3f76b553d2f63c21878dab2` |
| totoshko88/RustConn | `31372b8d509e19b34662663bf4c878aa6a8b7ac5` |
| haritsandrean/remox | `af6743f8f1b8b6c5b1f0d32579ff64e29f32ee0c` |
| maferick/cablebag | `c3ebfac99bb2a68fa268c49d3e778184bc2a0fe4` |
| SinaXhpm/Submarine | `bd7f7c3309e1fc82e943f7789028fca0f7d7c731` |
| supermarsx/sortOfRemoteNG | `77cbab527859423b8097b72fdcd4df73e3000baf` |
| qzartec/quasar | `c18166c970c501e824fe6c9cdca3f2ed67b72f12` |
| Modding/AdminCraft | `aacfa7cc5868226638a88a813186324ea352c968` |
| OkkyRoyDirgantara/open-remote | `b606b105081770be2d7fa186f5418b4f6ddb0b10` |
| KarpelesLab/x11anywhere | `b4695048422423b48ea524e716dfe59952012088` |
| jvanderberg/crystalx | `33dc7a4bc9bd200354db7c1602750b217a8915b0` |
| longbridge/gpui-kit | `d3147dbc67e3e910a6e5fff12b1ced7a7b2cd604` |
| slint-ui/slint | `e2d79cf72bb954d76a202c8427e481a32e966432` |
| iced-rs/iced | `1778a675d3183f40c2e7cc2ab3234fe03cdba734` |
| redbadger/crux | `692b4b1aed929adb9a3bf47894f224abef23c566` |

`gpui 0.3.0`과 `iced 0.14.0`의 API는 crates.io 배포본의 소스에서 확인했습니다.
