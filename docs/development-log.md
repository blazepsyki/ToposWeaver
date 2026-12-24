# 개발 기록

날짜별 구현 내용과 당시의 검증 결과입니다. 각 기록은 그 시점의 사실이며 현재 상태와 다를 수 있습니다. 지금의 상태와 남은 작업은 [개발·검증 계획](development-plan.md), 현재 구조는 [구조와 구현 현황](architecture.md)에서 확인합니다.

- 새 기록은 위에 추가합니다.
- 구현, 자동 시험, 실서버 시험, 직접 확인을 구분하고 확인하지 못한 것도 적습니다.
- 비밀번호, 토큰, clipboard 본문은 적지 않습니다.

## 2026-12-25 K14 터미널 기능

- **찾기:** `Ctrl+Shift+F`로 이전 출력까지 찾습니다. 결과의 개수와 순서를 보여 주고, 화면에 보이는 결과를 모두 표시합니다.
- **주소 열기:** `Ctrl`을 누르고 주소를 가리키면 밑줄과 실제 주소가 나오고, 누르면 기본 브라우저로 엽니다. 자동 줄바꿈된 주소도 이어서 인식합니다.
- **출력 기록:** 세션 설정이나 터미널의 오른쪽 단추 메뉴로 출력을 글 파일로 남깁니다. 도중에 켜도 그때까지의 출력부터 들어갑니다. 기록 중인 탭에는 붉은 표시가 있습니다.
- **문자 인코딩:** SSH, Telnet, Serial 세션마다 EUC-KR 등을 고를 수 있습니다.
- **글꼴:** 설정에서 이 PC의 고정폭 글꼴을 고릅니다.
- **붙여넣기 확인:** 줄마다 바로 실행되는 셸에 여러 줄을 붙여넣으면 내용을 보여 주고 묻습니다.
- **프로그램의 요청:** 벨은 탭의 종으로 표시하고, 제목은 탭의 도움말과 세션 정보에 보여 줍니다. 클립보드에 넣는 요청(OSC 52)은 세션 설정에서 허용한 때만 받습니다. 정한 이유는 [결정 E1~E10](decisions.md#터미널)에 있습니다.

| 확인 | 결과 |
|---|---|
| 자동 시험 | 찾기의 순환과 스크롤, 줄바꿈된 주소, 열지 않을 주소, 5만 줄 출력을 빠짐없이 기록하는 것, 전체 화면 프로그램 제외, 글자 중간에서 끊긴 EUC-KR, 클립보드 읽기 거부를 시험합니다. |
| 앱 실행 | WSL의 SSH 세션에서 찾기, 주소 표시, 기록, 앱을 강제로 끈 뒤에 남은 기록, EUC-KR 입력과 출력, 글꼴 변경, 붙여넣기 확인, 벨과 클립보드 차단 안내를 확인했습니다. |

`Ctrl`을 누르고 눌러 브라우저가 열리는 것은 사용자의 화면을 가리지 않으려고 실행하지 않았습니다. Telnet과 Serial의 인코딩은 같은 코드를 쓰지만 실제 장비로는 확인하지 않았습니다.

## 2026-12-25 K11 이어받기와 권한 변경

- **이어서 전송:** 연결이 끊기거나 취소한 전송을 "이어서 전송"으로 이어 갑니다. 연결이 끊겼으면 새로 연결하고, 마친 파일은 다시 보내지 않습니다. 받기는 앱을 다시 켠 뒤에도 이어집니다.
- **안전 확인:** 원본의 크기와 수정 시각이 같고 이미 옮긴 끝부분이 같을 때만 이어 갑니다. 아니면 처음부터 옮깁니다.
- **권한 변경:** 서버 목록의 오른쪽 단추 메뉴에 "권한 변경"이 있습니다. 폴더 안까지 바꿀 수 있습니다. 항목 하나를 고르면 목록 아래에 권한을 보여 줍니다.
- **메뉴:** 파일 목록에 오른쪽 단추 메뉴를 추가했습니다.

| 확인 | 결과 |
|---|---|
| 자동 시험 | 시험 안에서 띄운 SFTP 서버와의 연결을 전송 도중에 끊고 이어 가는 시험을 추가했습니다. 원본이 바뀐 경우, 임시 파일이 손상된 경우, 다른 서버의 같은 파일, 서버에 순서대로 저장되지 않은 부분, 취소한 직후의 이어받기와 삭제도 시험합니다. |
| 실서버 시험 | WSL 서버와의 연결을 보내기와 받기 도중에 각각 끊고 이어서 옮긴 60 MB 파일의 내용이 같았습니다. |
| 앱 실행 | 2 GB 파일을 받는 도중에 서버의 연결을 끊고, 이어받다가 앱을 강제로 끄고, 다시 켜서 끝까지 받았습니다. SHA-256이 서버의 파일과 같았습니다. 폴더 안까지 권한을 바꾸는 것도 확인했습니다. |

탐색기에서 끌어다 놓는 것은 직접 확인하지 못해 뒤로 미뤘습니다. 네트워크가 신호 없이 끊긴 경우는 요청 시간 제한 30초에 의존하며 실제 회선으로는 시험하지 않았습니다.

## 2026-12-25 K13 터널 자동 시작과 재연결

- **재연결:** 켠 터널의 SSH 연결이 끊기면 간격을 늘려 가며 다시 연결합니다. 이때는 비밀번호나 지문을 묻지 않으며, 로그인을 3번 거절당하면 그만두고 알립니다.
- **자동 시작:** 터널 편집에 "앱을 시작할 때 켜기"가 있습니다. 묻지 않고 로그인할 수 있을 때만 켜고, 켜지 못하면 이유를 알립니다. 알림을 누르면 터널 패널이 열립니다.
- **SSH terminal:** 자동으로 다시 연결하지 않기로 정했습니다. 이유는 [결정 L2](decisions.md#연결과-종료)에 있습니다.

| 확인 | 결과 |
|---|---|
| 자동 시험 | 연결을 두 번 끊어 스스로 다시 켜지는 것, 비밀번호를 한 번만 묻는 것, 서버의 키가 바뀌면 3번 만에 그만두는 것, 처음 보는 서버에는 묻지 않고 접속하지 않는 것을 시험합니다. |
| 앱 실행 | WSL의 SSH를 경유한 터널을 켜고 서버의 연결을 끊어, 다시 연결된 뒤 같은 포트로 서버에 닿는 것을 확인했습니다. 저장한 비밀번호가 없는 자동 시작 터널은 이유를 알렸습니다. |

알림의 닫기 단추는 시험 도구의 마우스 메시지에 반응하지 않았습니다. 알림을 눌러 닫는 것은 됩니다. 실제 마우스로 확인해야 합니다.

## 2026-12-25 K12 경유 서버와 프록시

- **연결 경로:** 세션 편집에 "연결 경로"가 생겼습니다. 바로 접속, 저장한 SSH 세션 경유, 프록시(SOCKS5·HTTP) 경유 중에서 고릅니다. 경유할 세션도 다른 세션이나 프록시를 거칠 수 있습니다.
- **적용 범위:** SSH, 두 칸 전송 탭(SFTP), Telnet, RDP, VNC, 터널이 같은 코드([route.rs](../crates/topos-protocols/src/route.rs))로 접속합니다.
- **확인과 로그인:** 거치는 서버마다 지문을 확인하고 따로 로그인합니다. 지문과 비밀번호는 거치는 길까지 구분해 기록합니다. 탭을 닫으면 경유 서버와의 연결도 끊습니다.

| 확인 | 결과 |
|---|---|
| 자동 시험 | HTTP 프록시, SSH 서버, 대상 서버를 차례로 거치며 각각 확인하고 로그인하는 시험, 틀린 프록시 비밀번호를 다시 묻는 시험, 경유한 Telnet을 닫으면 경유 서버와의 연결이 끝나는 시험, 경유 순서와 서로를 가리키는 세션의 시험을 추가했습니다. 96 passed·0 failed입니다. |
| 실서버 시험 | WSL의 SSH 서버를 거쳐 RDP 화면과 입력, VNC 화면과 입력, SFTP 폴더 전송을 시험했습니다. 전체 23건이 통과했습니다. |
| 앱 실행 | WSL의 SSH를 거친 SSH와 RDP 접속, 경유 서버를 표시하는 지문 확인 창, 두 번째 접속에서 경유 서버의 비밀번호를 다시 묻지 않는 것을 확인했습니다. |

경유 서버와 대상이 모두 같은 WSL에 있으므로, 이 컴퓨터에서 바로 닿지 않는 서버는 시험하지 못했습니다. 실제 프록시 프로그램으로도 시험하지 않았습니다.

## 2026-12-25 K10 비밀번호 보관과 세션 이전

- **보관:** SSH, RDP, VNC의 비밀번호와 개인키 암호를 Windows 자격 증명 관리자에 넣습니다. 접속 창에서 저장을 골랐고 로그인에 성공했을 때만 넣으며, 기본은 저장하지 않음입니다. 일회용 번호는 저장할 수 없습니다.
- **다시 입력과 삭제:** 보관한 값이 틀리면 다시 묻고, 성공하면 새 값으로 바꿉니다. 접속하지 못한 RDP·VNC 탭에 "로그인 정보 다시 입력"이 있습니다. 세션의 오른쪽 단추 메뉴와 설정의 "저장한 비밀번호"에서 지웁니다.
- **세션 이전:** 세션 목록 위의 단추로 모든 세션을 JSON 파일로 내보냅니다. 가져오기 단추가 이 파일과 MobaXterm 파일을 구분해 읽습니다.

| 확인 | 결과 |
|---|---|
| 자동 시험 | 자격 증명 관리자에 넣고 바꾸고 지우는 시험, 로그인에 실패하면 보관하지 않고 바뀐 비밀번호를 다시 묻는 시험, 내보낸 파일을 다른 목록에 넣는 시험을 추가했습니다. 시험용 이름만 쓰고 끝나면 지웁니다. |
| 앱 실행 | WSL의 SSH와 RDP에서 저장, 앱을 다시 켠 뒤 묻지 않고 접속, 두 곳에서 삭제를 확인했습니다. |

내보내기와 가져오기의 파일 선택 창은 직접 조작해 확인하지 않았습니다.

## 2026-12-24 K06 원격 화면 누락 수정

RDP와 VNC에서 압축된 영역을 버려 화면 일부가 빠지던 문제를 고쳤습니다.

| 항목 | 수정 전 | 수정 후 |
|---|---|---|
| RDP GFX | 직접 만든 처리기가 비압축 영역만 그렸습니다. 서버에는 GFX를 쓰지 않는다고 알리면서 채널은 등록했습니다. | `ironrdp-egfx`의 `GraphicsPipelineClient`가 압축을 풀고 화면을 합칩니다. GFX를 쓴다고 알리고, H.264는 쓰지 않는다고 알립니다. |
| GFX 설정 | 없습니다. | 설정의 RDP에 "그래픽 파이프라인(GFX) 사용"이 있습니다. 기본은 켬입니다. |
| 풀지 못한 영역 | 기록만 남깁니다. | 최대 2초 뒤에 화면 전체를 다시 요청합니다. |
| 접속 중 서버가 정한 새 화면 크기 | GFX에서는 반영하지 않습니다. | 새 크기의 화면을 바로 넘깁니다. |
| VNC의 JPEG 영역 | 버립니다. | `zune-jpeg`로 풀어 그립니다. 풀지 못하면 2초마다 하는 전체 갱신에서 채웁니다. |
| Pageant가 꺼져 있을 때의 로그 | `early eof` 오류를 남겨 다른 agent의 문제로 보였습니다. | 남기지 않습니다. |

| 확인 | 결과 |
|---|---|
| `cargo test --locked` | 89 passed·0 failed·20 ignored입니다. 색·회색 JPEG와 크기가 맞지 않는 JPEG를 보내는 가짜 VNC 서버 시험, H.264를 뺀 GFX 기능 알림 시험을 넣고 이전 GFX 시험 2건을 뺐습니다. |
| 실서버 시험 | 20건 모두 통과했습니다. xrdp 0.10이 RemoteFX Progressive로 GFX 화면을 보낸 것을 서버 로그로 확인했습니다. GFX를 끈 접속도 시험합니다. |
| clippy·UI 의존성·license·릴리즈 빌드 | 통과했습니다. |

확인하지 못한 것은 다음과 같습니다.

- Windows RDP 서버의 GFX 화면입니다. Windows는 xrdp와 다른 압축 방식도 씁니다.
- 풀지 못한 영역의 재요청과 접속 중 화면 크기 변경입니다. 시험 서버에서는 일어나지 않았습니다.
- 실제 서버가 보내는 VNC JPEG입니다. `vnc-rs`가 JPEG 품질을 요청하지 않아 TigerVNC는 JPEG를 보내지 않습니다.
- Pageant 로그 수정입니다. 코드만 고쳤고 실행해 확인하지 않았습니다.

## 2026-12-24 이전 iced 앱 삭제

이전 앱에서 가져올 기능이 없다고 결정해, 릴리즈를 바꿀 때 지우려던 이전 앱을 먼저 지웠습니다. 소스는 `da3f1e1` 커밋까지의 git 이력과 `v0.1.0`·`v0.1.1` 태그에 있습니다.

- **지운 것:** `src`, 루트 패키지 `topos-weaver`, `iced`와 `bytemuck` 의존성, 이전 앱만 쓰던 설정 7개, 이전 앱의 렌더러를 재던 `prototypes/iced-bench`입니다. 남은 의존성의 버전은 바뀌지 않았습니다.
- **릴리즈:** 태그 릴리즈가 `topos-weaver-gpui.exe`를 `--locked`로 빌드합니다. GitHub에서 실행해 보지는 않았습니다.

지우기 전에 이전 앱을 실행해 다음을 확인했습니다. 고치지 않았습니다.

- 창 이동과 크기 조절이 되지 않는다는 사용자 보고가 있었습니다. 원인은 확정하지 못했습니다.
- 가만히 있어도 CPU 한 코어를 계속 썼습니다. 2026-11-28 빌드도 같았습니다. 새 앱은 0%였습니다.

| 확인 | 결과 |
|---|---|
| `cargo test --locked` | 89 passed·0 failed·19 ignored입니다. 이전 앱의 시험 4건이 빠졌습니다. |
| clippy·UI 의존성·license·릴리즈 빌드 | 통과했습니다. |
| 새 앱 실행 | 지운 설정 항목이 남아 있는 설정 파일로도 정상으로 시작했습니다. |

실서버 시험은 연결 동작을 바꾸지 않아 실행하지 않았습니다.

## 2026-12-24 K07 설정 파일 보호와 로그 위치

읽지 못한 설정 파일을 다음 저장 때 기본값으로 덮어쓰던 문제와, 로그가 실행한 위치에 흩어지던 문제를 고쳤습니다. 전역 설정과 로그는 두 앱이 함께 쓰는 코드이므로 이전 앱에도 적용됩니다.

| 경우 | 수정 전 | 수정 후 |
|---|---|---|
| 설정 파일의 내용이 손상됨 | 기본값으로 시작하고 다음에 저장할 때 덮어씁니다. | 원래 파일을 `이름.damaged-날짜_시각.json`으로 옮기고 기본값으로 시작합니다. 새 앱은 화면에 알립니다. |
| 파일을 열지 못하거나 옮기지 못함 | 위와 같습니다. | 앱을 다시 시작할 때까지 그 파일의 저장을 막습니다. |
| UTF-8 BOM이 있는 파일 | 읽지 못합니다. | 읽습니다. |
| 저장 실패 | 임시 파일이 남습니다. | 임시 파일을 지웁니다. |
| 이전 앱의 설정 저장 | 원래 파일에 바로 씁니다. | 새 앱처럼 임시 파일에 쓴 뒤 교체합니다. |
| 진단 로그 | 실행한 위치의 `logs`에 둡니다. | 자료 폴더의 `logs`에 둡니다. 쓸 수 없으면 `%TEMP%\ToposWeaver\logs`에 둡니다. |
| 자료 폴더에 쓸 수 없음 | 저장할 때마다 실패를 알립니다. | 시작할 때도 알립니다. |

| 확인 | 결과 |
|---|---|
| `cargo test --locked` | 93 passed·0 failed·19 ignored입니다. 잘린 파일, 빈 파일, UTF-8이 아닌 파일, 형식이 다른 파일, 다른 프로그램이 잠근 파일을 포함합니다. |
| clippy·UI 의존성·license·릴리즈 빌드 | 통과했습니다. |
| 새 앱 화면 | 손상된 설정과 화면 설정, 쓰기 권한이 없는 폴더의 안내를 확인했습니다. 손상된 원래 파일은 그대로 남았습니다. |
| 로그 위치 | 다른 폴더에서 실행해도 실행 파일 옆이나 `--data-dir` 폴더에만 생깁니다. |

이전 앱은 실행해 보지 않았습니다. 실서버 시험은 연결 코드를 바꾸지 않아 실행하지 않았습니다.

## 2026-12-24 K09 SSH 개인키·agent·MFA

SSH 로그인에 개인키 파일, agent, 서버의 추가 질문(MFA)을 추가했습니다. 전에는 접속하기 전에 비밀번호를 물었습니다. 이제 서버 지문을 확인하고 서버가 허용하는 방식을 알아낸 뒤, 필요한 값만 묻습니다. terminal, 파일 전송 탭, 터널이 같은 코드를 씁니다.

| 항목 | 구현 |
|---|---|
| 개인키 파일 | OpenSSH, PEM, PuTTY(.ppk) 형식입니다. 암호가 틀리면 다시 묻습니다. OpenSSH 형식은 서버가 받지 않을 키의 암호를 묻지 않습니다. |
| agent | Windows OpenSSH 방식의 agent(Bitwarden, 1Password 포함)와 Pageant를 찾습니다. |
| 서버의 질문 | 여러 단계와 여러 칸의 질문에 답합니다. |
| 취소와 실패 | 창을 닫으면 로그인을 취소합니다. 묻는 동안 서버가 끊으면 창을 닫고 이유를 알립니다. |
| 다시 묻지 않기 | 열려 있는 세션이나 터널이 쓴 비밀번호와 개인키 암호를 다시 씁니다. 메모리에만 있습니다. |
| agent 전달 | 기본값은 꺼짐이며 terminal에만 적용합니다. |
| MobaXterm 가져오기 | 전체 경로로 적힌 개인키 파일을 함께 가져옵니다. |

지원하지 않는 형식은 두 가지입니다. OpenSSH 인증서는 쓰지 않으며, 암호화된 PEM은 AES-128-CBC로 잠근 RSA 키만 읽습니다. 다른 PEM 키는 `ssh-keygen -p`로 바꾸는 방법을 안내합니다. 정한 동작은 [결정 사항](decisions.md#서버-신뢰와-비밀번호)의 S6~S9에 있습니다.

| 확인 | 결과 |
|---|---|
| `cargo test --locked` | 91 passed·0 failed·19 ignored입니다. 시험 안의 SSH 서버와 agent로 하는 로그인 시험 9건을 포함합니다. |
| 실서버 시험 | 19건 모두 통과했습니다. `ssh-keygen`과 `puttygen`으로 만든 키 5개, 개인키 뒤에 질문이 이어지는 서버, 셸까지의 agent 전달을 포함합니다. 이후에는 새 앱의 개인키 파일 입력란만 고쳤습니다. |
| clippy·UI 의존성·license·릴리즈 빌드 | 통과했습니다. |
| 앱 화면(WSL의 OpenSSH) | 키 암호의 틀림과 맞음, 추가 질문, 개인키만 받는 서버의 안내, 사용자 이름이 없는 세션, 묻는 중의 끊김, 전송 탭, 터널 켜기, 설정과 편집 창을 확인했습니다. |
| 저장 파일과 로그 | 시험에 쓴 비밀번호와 개인키 암호가 없습니다. |

처음에는 실서버 시험을 릴리즈 빌드와 동시에 실행했고 RDP 시험 2건이 실패했습니다. 빌드가 없을 때 다시 실행하니 모두 통과했습니다. 부하가 원인으로 보이지만 따로 조사하지 않았습니다.

확인하지 못한 것은 실제 Bitwarden·Windows OpenSSH·Pageant agent, 일회용 번호를 묻는 서버, 편집 창의 "찾기"로 여는 파일 선택 창입니다.

## 2026-12-24 VNC 화면 속도 수정

VNC에 접속하면 화면이 조각조각 천천히 나타난다는 지적을 받고 고쳤습니다. `vnc-rs`는 풀어 낸 조각을 두 개까지만 쌓아 두고 기다리는데, 앱은 16ms마다 그때 쌓인 것만 꺼냈습니다. 이제 조각이 도착하는 대로 받아 모으고 16ms마다 한 번에 화면으로 넘깁니다. 한 번에 처리할 양과 시간을 정하는 설정은 그대로 적용됩니다.

| WSL의 TigerVNC, 1280x720, debug 빌드 | 수정 전 | 수정 후 |
|---|---|---|
| 첫 화면이 모두 채워지는 시간 | 1.11초 | 0.10초 |
| 나눠서 표시한 횟수 | 66번 | 5번 |

각각 한 번 잰 값입니다. 0.5초를 넘으면 실패하는 실서버 시험 `vnc_first_screen_is_filled_quickly`를 추가했습니다. release 빌드의 앱에서도 접속 직후부터 화면이 온전하게 나왔습니다. 느린 네트워크와 고해상도에서는 재지 않았습니다.

## 2026-12-24 K04 연결 종료 수정

[같은 날 점검](#2026-12-24-연결-종료-점검)에서 재현한 문제를 고쳤습니다. 수정하면서 찾은 문제도 함께 고쳤습니다.

| 문제 | 수정 |
|---|---|
| Telnet·Serial이 끊기거나 실패한 뒤 계속 다시 접속 | 끝나면 한 번만 알리고 연결 stream을 끝냅니다. |
| 로컬 셸이 끝나도 알리지 않음 | 셸의 종료를 기다려 남은 출력까지 보여 준 뒤 알립니다. 탭을 닫으면 콘솔을 닫고, 2초 뒤에도 남은 셸은 강제로 끝냅니다. |
| 접속 중에 닫은 RDP·VNC 연결이 남음 | stream이 없어지면 연결 작업도 끝냅니다. VNC의 재연결 대기 중에도 같습니다. |
| 접속과 로그인에 제한 시간이 없음 | 30초로 제한합니다. 서버 지문을 묻는 동안은 세지 않습니다. VNC는 기존 설정값을 로그인까지 적용합니다. |
| 새로 찾음: SSH 키 교환 중에 닫으면 연결이 남음 | 닫으면 전송 계층을 끝내 `russh`의 내부 작업도 끝나게 합니다. |
| 새로 찾음: Telnet 출력의 줄바꿈이 사라지고, 협상 메시지가 나뉘어 오면 panic | `nectar` 대신 직접 만든 해석기를 씁니다. |
| 새로 찾음: VNC가 다시 연결하는 동안 연결된 것으로 표시 | "다시 연결 중"과 횟수를 표시하고 취소할 수 있습니다. |

| 확인 | 결과 |
|---|---|
| `cargo test --locked` | 81 passed·0 failed·17 ignored입니다. 가짜 서버로 하는 종료 시험 8건을 포함합니다. |
| 실서버 시험 | 17건 모두 통과했습니다. |
| clippy·UI 의존성·license·릴리즈 빌드 | 통과했습니다. |
| 앱 화면(가짜 서버) | Telnet 줄바꿈과 끊김, 없는 Serial 포트, 로컬 셸의 `exit`, 응답 없는 SSH·RDP의 30초 제한, 접속 중 SSH 탭 닫기를 확인했습니다. |
| 앱 화면(TigerVNC) | 끊김 안내, 다시 연결과 횟수 표시, 다시 연결하는 중의 취소를 확인했습니다. |

실제 Telnet 서버와 Serial 장비에서는 확인하지 않았습니다.

## 2026-12-24 연결 종료 점검

개발 계획을 현재 상태에 맞게 고치면서 K04의 남은 문제를 코드로 확인하고 재현했습니다. commit `00f0c7d`의 `topos_protocols::connect`를 새 앱과 같은 방식으로 끝까지 읽고, 127.0.0.1에 만든 가짜 서버를 상대로 시험했습니다. 앱 화면에서는 확인하지 않았으며 제품 코드는 고치지 않았습니다.

| 조건 | 결과 |
|---|---|
| Telnet 서버가 연결을 닫음 | 끊김을 알린 뒤 바로 다시 접속합니다. 서버가 닫을 때마다 반복합니다. |
| Telnet 서버가 접속을 거부 | 오류를 알린 뒤 계속 다시 시도합니다. 약 2초마다 반복했습니다. |
| 없는 Serial 포트 | 쉬지 않고 오류를 반복합니다. |
| 로컬 셸 종료(`cmd /c echo hi`) | 10초를 기다려도 끊김을 알리지 않습니다. |
| 응답이 없는 서버에 접속하는 중에 닫음 | SSH는 바로 끊습니다. RDP와 VNC는 20초 뒤에도 연결이 남아 있습니다. |
| 접속 중에 닫은 VNC에 서버가 뒤늦게 응답 | 로그인까지 마치고 15초 동안 화면 요청을 계속 보냈습니다. 닫힌 탭의 연결이 남습니다. |

같은 날 `cargo test --locked`는 69 passed·0 failed·16 ignored입니다. GitHub CI는 푸시한 마지막 commit `3606799`까지 성공했습니다. 이후 9개 commit은 푸시하지 않아 CI를 실행하지 않았습니다.

## GPUI 화면 구현 기록

2026-12-23에 [확정한 화면 구성](ui-and-oss-review.md#확정한-화면-구성)대로 새 앱을 `crates/topos-ui-gpui`에 만들었습니다. 저장 세션(K08), MobaXterm 가져오기(K10), 분할·창 분리(K19), 동시 입력(K23)의 일부를 포함합니다.

| 확인 | 결과 |
|---|---|
| `cargo test --locked` | 54 passed·0 failed·12 ignored입니다. |
| 선별 lint·릴리즈 빌드·license·UI 의존성 검사 | 통과했습니다. |
| 실서버 시험 | 12건 모두 통과했습니다. |
| 세션 | 저장, 편집 창, 가져오기 미리보기와 추가, 로그인 창, 끊김 안내, 다시 연결을 확인했습니다. |
| 접속 | 새 앱으로 WSL의 OpenSSH, xrdp, TigerVNC와 로컬 PowerShell·CMD에 접속했습니다. |
| 한글 | xrdp에서 한/영 전환과 한자 변환, TigerVNC에서 한/영 전환을 확인했습니다. |
| 화면 | 바둑판 배치, 별도 창과 되돌리기, 전체 보기, 동시 입력, 빠른 실행, 설정, 두 테마, 배경 이미지, 종료 확인을 확인했습니다. |
| 대량 출력 | release 빌드의 SSH에서 `seq 1 3000000`이 1.9초에 끝났고, 출력 중에 패널을 여닫을 수 있었습니다. |

창에 키와 마우스 메시지를 보내 자동으로 확인했습니다. 다음은 아직 확인하지 않았습니다.

- 실제 키보드를 사용한 IME, 단축키, 붙여넣기입니다.
- 탭을 끌어 옮기는 조작, 가져오기의 파일 선택 창, 서로 다른 배율의 모니터입니다.
- Windows RDP 서버, 소리, clipboard, Telnet·Serial 실서버입니다.
- 많은 세션을 오래 열어 둔 상태입니다.

### 파일·터널·상태 추가

같은 날 남아 있던 선택 항목을 만들었습니다. K03(서버 신뢰), K11(SSH service와 SFTP), K13(터널)의 주요 범위를 포함하며, 정한 내용은 [결정 사항](decisions.md)에 정리했습니다.

| 항목 | 확인한 내용 |
|---|---|
| 서버 신뢰 | SSH 키와 RDP 인증서의 첫 확인 창, 저장 후 재접속, 저장한 지문과 다를 때의 경고, 창을 닫으면 접속하지 않는 것을 확인했습니다. |
| 파일 | 폴더와 300MB 파일 보내기, 폴더 받기, 이동, 이름 바꾸기, 새 폴더, 서버 파일 삭제, 이 컴퓨터의 폴더를 휴지통으로 보내기, 겹치는 이름 확인, 두 목록 사이의 끌어놓기를 확인했습니다. 취소, 폴더 링크, UTF-8이 아닌 이름은 실서버 자동 시험으로 확인했습니다. |
| 터널 | 만들기, 편집 창, 켜기와 끄기, 연결 수 표시를 확인했습니다. 세 종류의 실제 통신은 실서버 자동 시험으로 확인했습니다. |
| 서버 상태 | WSL의 값을 3초마다 읽는 것을 확인했습니다. |
| VNC 파일 보내기 | 열린 SSH 세션의 비밀번호로 전송 탭이 열렸습니다. |
| RDP 파일 보내기 | 파일을 Windows clipboard에 넣는 것과 xrdp가 파일 목록을 받는 것을 확인했습니다. 시험한 Ubuntu의 xrdp는 파일 내용 읽기를 지원하지 않아 붙여넣기를 끝까지 확인하지 못했습니다. |
| 화면 | 두 테마와 좁은 창에서 새 화면을 확인했습니다. |
| `cargo test --locked` | 69 passed·0 failed·16 ignored입니다. |
| 실서버 시험 | 16건 모두 통과했습니다. |

확인 중에 발견한 문제도 고쳤습니다. terminal의 Tab이 셸로 전달되지 않고 포커스를 옮기던 문제가 있었고, 비활성 창에서 탭을 바꾸면 이전 원격 화면이 키를 계속 받을 수 있었습니다.

추가로 다음은 확인하지 않았습니다.

- Windows RDP 서버에 파일을 붙여넣는 것과 원격에서 복사한 파일을 받는 것입니다.
- 탐색기에서 끌어다 놓기와 파일 선택 창입니다.

## K05 terminal 교체 기록

2026-12-23에 직접 만든 terminal을 `alacritty_terminal 0.26.0`으로 바꾸고 실행 중인 `Session`을 `topos-core`로 옮겼습니다. 새 terminal의 동작과 제약은 [구조 문서](architecture.md#terminal-경로)에 있습니다. 실제 키보드를 사용한 IME 확인은 남았습니다.

함께 수정한 문제: 보고 있는 탭보다 앞에 있는 탭을 닫으면 다른 탭으로 바뀌던 오류입니다.

| 검증 | 결과 |
|---|---|
| `cargo test --locked` | 41 passed·0 failed·12 ignored입니다. |
| 선별 lint·릴리즈 빌드·license·UI 의존성 검사 | 통과했습니다. |
| 실서버 시험 | 기존 6건과 OpenSSH의 vim·less·top·tmux, 붙여넣기·긴 한글 줄 지우기 4건이 통과했습니다. |
| 로컬 셸 시험 | PowerShell 7의 한글 잔상과 CMD의 한글 편집 2건이 통과했습니다. |
| 앱 화면 | 창을 띄우지 않고 앱 화면을 이미지로 그려 한글·색·속성·emoji·선택·스크롤·조합 중인 글자를 확인했습니다. |
| 미확인 | 제품 창에서의 실제 키보드·IME 조작, 원격 Windows의 OpenSSH 서버, Telnet·Serial 실서버, 다중 세션 성능입니다. |

출력 처리 속도입니다. release 빌드, 50행 160열에서 화면 그리기를 빼고 측정했습니다. 단위는 MB/s입니다.

| 출력 | 이전 | 새 terminal |
|---|---|---|
| 영문 | 67 | 63 |
| 한글 | 113 | 94 |
| 색상 | 63 | 93 |
| 전체 화면 프로그램 | 157 | 101 |

일부 출력은 느려졌지만 시제품에서 잰 최대 출력 속도인 초당 약 16MB보다 빠릅니다.

## 의존성 업그레이드 기록

2026-10-06에 crates.io API의 최신 안정·비-yanked 버전과 실제 Cargo resolution을 확인했습니다. Rust 1.94.0에서 빌드 가능한 범위로 Cargo.toml과 Cargo.lock을 갱신했습니다. 직접 crate의 pre-release를 새로 선택하지 않았으나 IronRDP가 요구하는 간접 crypto pre-release는 남아 있습니다.

| 항목 | 적용 내용 |
|---|---|
| RDP | ironrdp 0.14.0 → 0.17.0, 관련 core·input·tokio·tls·dvc·clipboard·audio crate를 함께 갱신했습니다. |
| 비동기·VNC·Windows | tokio 1.50.0 → 1.53.2, tokio-serial 5.4.5 → 5.5.0, vnc-rs 0.5.3 → 0.6.0, windows-sys 0.59.0 → 0.61.2입니다. |
| 기타 | bytes·chrono·env_logger·log·futures·tokio-util·bytemuck·serde·serde_json과 호환되는 간접 의존성을 갱신했습니다. |
| 이미 최신 | iced 0.14.0, nectar 0.4.0, portable-pty 0.9.0, unicode-width 0.2.2, vte 0.15.0은 유지했습니다. |
| 사용하지 않는 선언 | russh-keys와 직접 async-trait를 제거했습니다. async-trait는 필요한 crate의 간접 의존성으로 남아 있습니다. |
| 새 직접 의존성 | ironrdp-egfx 0.3.0은 이동된 GFX PDU 타입을 사용하기 위해 추가했습니다. picky-krb는 아래 호환성 제약을 위해 직접 선언합니다. |

### 2026-12-23 russh·IronRDP 업데이트

두 버전 고정을 해제하고 관련 crate를 최신으로 올렸습니다. 의존성 충돌은 IronRDP 0.19가 암호화 crate의 안정 버전을 사용하면서 없어졌습니다. 전체 버전은 [직접 의존성](architecture.md#직접-의존성)에 있습니다.

| 항목 | 적용 내용 |
|---|---|
| russh | 0.55.0 → 0.66.2입니다. |
| IronRDP | 0.17.0 → 0.19.0과 관련 crate입니다. 새 설정 필드에는 이전 버전이 보내던 값을 넣어 접속 정보를 유지했습니다. |
| picky-krb | 직접 선언을 제거했습니다. |
| RDP worker | 새 `connect_finalize`를 `tokio::spawn`에 넘길 수 없어 세션별 전용 스레드에서 실행합니다. |
| RDP 서버 이동 요청 | 지원하지 않으므로 오류를 표시하고 연결을 끝냅니다. |
| SSH 멈춤 수정 | 이전 버전부터 있던 문제입니다. 출력을 읽지 않는 채널 버퍼가 차서 수신 메시지가 100개 정도 쌓이면 연결이 멈췄습니다. 채널에서 직접 읽고, 보내기는 별도 작업으로 나눴습니다. |

| 검증 | 결과 |
|---|---|
| `cargo test --locked` | 22 passed·0 failed입니다. ignored 7건은 terminal 1건과 실서버 시험 6건입니다. |
| 선별 lint·릴리즈 빌드·license | 통과했습니다. |
| `cargo deny check advisories` | 취약점이 26건에서 0건이 됐습니다. 마지막 7건은 rustls-webpki 0.103.17, libz-sys 1.1.33, url 2.5.9, serde_json 1.0.157로 올려 해결했습니다. chrono를 포함해 유지보수가 중단된 패키지 알림 8건은 남아 있습니다. |
| 실서버 시험 6건 | 통과했습니다. OpenSSH의 6MB 출력·3MB 붙여넣기·로그인 실패, xrdp·TigerVNC의 화면과 입력, xrdp 연속 5회 접속, NLA 시험 서버의 로그인·실패입니다. 갱신 전 버전은 SSH 대량 출력만 실패했습니다. |
| 미확인 | Windows RDP 서버, 소리, 클립보드, RDP 재활성화, 제품 창에서의 실행입니다. |

실서버 시험 방법은 [시제품 안내](../prototypes/README.md#제품-연결-코드-시험)에 있습니다.

### 2026-12-23 연결·설정 코드 분리

연결과 설정을 `topos-core`, `topos-protocols` crate로 옮겼습니다. 화면은 `iced`를 그대로 사용합니다. 모듈 구성은 [구조 문서](architecture.md#모듈과-데이터-흐름)에 있습니다.

- 프로토콜별로 흩어져 있던 연결 시작 코드를 `ConnectRequest`와 `topos_protocols::connect`로 모았습니다.
- 앱 상태에 따로 두던 설정 값을 `SettingsData` 하나로 합쳤습니다. 설정 파일의 이름·위치·형식은 같습니다.
- 로그에 표시되는 모듈 이름이 바뀌었습니다. 예: `topos_weaver::connection::rdp` → `topos_protocols::rdp`.
- 실행 중인 `Session`은 이때 앱에 남겼고, [K05](#k05-terminal-교체-기록)에서 옮겼습니다.

| 검증 | 결과 |
|---|---|
| `cargo test --locked` | 25 passed·0 failed·7 ignored입니다. 연결 시작 1건과 VNC 설정 변환 2건을 추가했습니다. |
| 선별 lint·릴리즈 빌드·license·UI 의존성 검사 | 통과했습니다. |
| 실서버 시험 6건 | 통과했습니다. |
| 실행 확인 | 릴리즈 실행 파일이 시작되고 기존 형식의 설정 파일을 읽었습니다. 화면 조작은 확인하지 않았습니다. |

### 최신 버전 적용 예외

**2026-12-23에 해제했습니다.** 아래는 2026-10-06 당시의 기록입니다.

**모든 crate를 무조건 최신으로 적용한 상태는 아닙니다.** 다음 두 제약은 실제 Cargo resolution·컴파일 실패로 확인했습니다. Cargo.toml에서 exact version으로 고정하여 이후 cargo update에서도 같은 실패 조합을 다시 선택하지 않게 했습니다.

| 예외 | 적용 버전 | 확인한 이유 |
|---|---|---|
| russh | 0.55.0 유지, 최신 확인값은 0.64.1입니다. | 최신 russh의 curve25519-dalek 5 안정 버전과 IronRDP connector의 picky 7.0.0-rc.25가 고정한 5.0.0-rc.1이 충돌합니다. 중간 버전도 ecdsa·rand_core 제약 또는 pkcs5/RSA API 컴파일 오류가 있어 현재 그래프에서는 기존 버전만 빌드가 확인되었습니다. |
| picky-krb | 0.12.4, 최신 확인값은 0.12.5입니다. | sspi 0.21.3이 0.12.5에 추가된 GssApiMessageError::InvalidMechanismOid를 처리하지 않아 non-exhaustive match 컴파일 오류가 발생했습니다. |

확인한 russh 실패 범위는 0.64/0.63/0.62 계열의 crypto constraint, 0.61/0.60.2~3의 pre-release 고정, 0.60.1의 pkcs5 함수 변경, 0.59~0.57의 rand_core 고정, 0.56.0의 내부 RSA RNG adapter입니다. upstream을 임의로 fork하거나 암호화 source를 수정하지 않았습니다. 향후 connector·sspi의 호환 버전이 게시되면 두 pin을 함께 재평가하셔야 합니다.

최신값의 근거는 [crates.io API](https://crates.io/api/v1/crates/russh), [IronRDP 0.17.0](https://docs.rs/crate/ironrdp/0.17.0), [EGFX 0.3.0](https://docs.rs/crate/ironrdp-egfx/0.3.0)와 다운로드한 해당 버전의 Cargo.toml·source입니다. 검색 페이지의 cached 버전보다 API와 Cargo의 실제 결과를 우선했습니다.

### API 호환 수정과 검증

수정은 src/connection/rdp.rs의 의존성 API 대응에 집중했습니다.

- GFX PDU를 ironrdp-egfx의 GfxPdu·RawCapabilitySet 변환 API로 옮겼습니다. 기존 custom GfxProcessor를 유지하며 새 codec feature는 켜지 않았습니다.
- ActiveStageBuilder에 협상한 channel·share ID를 전달하고 DeactivateAll에서 activation factory로 재활성화합니다. 새 share ID·pointer·framebuffer 상태를 반영합니다.
- 제거된 connector::legacy decode 경로를 pdu::mcs·rdp::headers로 옮기고 새 Config 필드는 기존 동작을 유지하는 기본값으로 설정했습니다.
- mutable clipboard API와 새 file contents/copy 메시지를 backend 채널로 전달합니다. 실제 파일·이미지 clipboard 동작은 미검증입니다.
- GFX capability의 wire version과 frame acknowledgement의 고정 byte fixture 테스트 2개를 추가했습니다.

| 검증 | 결과 |
|---|---|
| cargo check --locked --all-targets | API 호환 수정 후 통과했습니다. |
| cargo test --locked | 기존 6개와 새 GFX 2개, 총 8 passed·0 failed입니다. |
| cargo deny check licenses | 통과했습니다. OpenSSL allowlist가 graph에 없어 license-not-encountered 경고가 있습니다. |
| cargo build --release --locked | Windows x64 릴리즈 빌드가 통과했습니다. |
| cargo deny check advisories | GitHub RustSec DB fetch의 네트워크 오류로 검사하지 못했습니다. 취약점이 없다는 판정이 아닙니다. |
| 실서버·GUI | 이번 업그레이드에서는 실행하지 않았습니다. RDP 재활성화·clipboard·audio, VNC 입력·화면 회귀가 필요합니다. |

기존 FieldFocused·RemoteDisplayInputs dead_code 경고는 남아 있습니다. SSH/RDP trust, terminal 오류·종료 정책 등 기존 P0 문제가 의존성 갱신만으로 해결된 것은 아닙니다. 버전 표·license 구성은 [구조와 구현 현황](architecture.md#의존성과-라이선스)에서 확인하시면 됩니다.

### D2Coding 1.4.0 업데이트

2026-10-08에 포함 폰트를 1.3.2 Build 20180524에서 공식 최신 안정 [1.4.0 Build 20261003](https://github.com/naver/d2-coding-font/releases/tag/VER1.4.0)으로 갱신했습니다. 기존과 같은 일반 Regular 파일을 `assets/fonts/D2Coding.ttf`에 보관합니다. family가 `D2Coding`으로 유지되므로 로딩 코드와 셀 크기는 변경하지 않았습니다.

- GitHub releases/latest API에서 VER1.4.0의 안정 릴리즈 여부를 확인했습니다.
- 압축 파일 SHA-256이 공식 asset digest와 일치하며 포함한 폰트와 OFL 원문도 압축 파일의 원본 바이트와 일치합니다. 출처·hash는 [폰트 고지](../assets/fonts/D2Coding-LICENSE-NOTICE.txt)에 기록했습니다.
- TTF의 family·Regular·버전 metadata, ASCII·한글·Powerline·wave dash의 대표 glyph와 Latin/한글 advance 500/1000을 확인했습니다. 실제 GUI의 글자 표시 품질은 별도 검증 대상입니다.
- `cargo build --release --locked --offline`이 통과했고 생성한 `target/release/kterm.exe`에 새 폰트의 원본 바이트가 포함된 것을 확인했습니다. 기존 dead_code 경고는 남아 있습니다.

## K01·K02 첫 구현 기록

2026-10-06, Windows x64의 현재 작업 트리에서 구현·검증했습니다. commit·릴리즈·GitHub CI 실행 완료를 의미하지 않습니다.

| 작업 | 반영한 내용 | 현재 상태 |
|---|---|---|
| K01 | TERM-01~04를 자동 회귀로 옮기고 행 끝·wide cell·resize·cursor 보완 테스트를 추가했습니다. [.github/workflows/windows-ci.yml](../.github/workflows/windows-ci.yml)에 Windows PR check/test·선별 Clippy를 추가했습니다. | 로컬 검증은 통과했습니다. GitHub CI 실행은 미확인입니다. TERM-03은 K05 사유를 명시해 ignored로 유지합니다. |
| K02 terminal | `wrap_pending` 분리·ECH/EL 범위 삭제·wide continuation 소비·resize cursor 재배치·0 크기 보정·1열 wide glyph 대체를 구현했습니다. | TERM-01·02·04와 경계·resize 회귀가 통과했습니다. 전체 TUI·IME·ConPTY 실기는 미검증입니다. |
| K02 로그 | VNC clipboard 본문의 Data 전달과 CSI별 파일 쓰기를 제거했습니다. VNC 수신 로그는 byte 길이만 기록하며 본문·개행 제외를 테스트했습니다. | 로그 회귀는 통과했습니다. OS clipboard 기능 추가는 K15입니다. |
| ConPTY 범위 | 기존 보정은 Windows Local 생성 시에만 활성화하고 다른 terminal은 기본 비활성으로 둡니다. | 원격 CUP/ECH가 다른 wrapped 행을 지우지 않는 회귀가 통과했습니다. Local 보정 자체는 후속 실기 검증이 필요합니다. |

| 실행한 검증 | 결과 |
|---|---|
| 수정 전 기존 테스트 | `cargo test --locked --offline`: 8 passed였습니다. |
| 수정 전 신규 재현 | TERM-01·02·04 실패를 확인했습니다. TERM-03은 별도 구현 대상으로 표시했습니다. |
| 수정 후 테스트 | `cargo test --locked --offline`: 21 passed·0 failed·1 ignored입니다. |
| 전체 target 컴파일 | `cargo check --locked --offline --all-targets`: 통과했습니다. 기존 dead_code 경고는 남아 있습니다. |
| 선별 lint | `cargo clippy --locked --offline --all-targets -- -D clippy::correctness -D unused_imports -D unused_variables`: 통과했습니다. 기존 style·복잡도 등 Clippy 경고는 남아 있습니다. |
| 릴리즈 빌드 | `cargo build --release --locked --offline`: Windows x64 빌드가 통과했습니다. 실행 파일의 GUI·실서버 smoke는 수행하지 않았습니다. |
| 전체 formatting | `cargo fmt --all -- --check`: 실패했습니다. 기존 formatting 차이와 Telnet/PTY 파일의 trailing whitespace 오류가 있으며, 이번 변경에서 전체 소스를 일괄 재포맷하지 않았습니다. formatting을 새 CI의 완료 조건으로 추가하지 않았습니다. |

자동 테스트가 통과한 재현과 실서버·GUI 검증을 구분합니다. 다음 착수 대상은 K03의 SSH known_hosts·RDP TLS 정책이며, 연결 전 신뢰 확인을 취소할 수 있도록 K04와 입력·상태 계약을 맞추어야 합니다. K05의 alternate screen과 전체 terminal mode는 당시 구현하지 않았습니다.

## 최초 분석의 기준선

| 항목 | 결과·범위 |
|---|---|
| 2026-10-06 소스 분석 | 기존 `cargo test --locked --offline` 6 passed, 0 failed입니다. 설정 persistence 4건·State 2건입니다. |
| 컴파일 | rustc/cargo 1.94.0에서 test target이 컴파일되었습니다. release·GUI 실행·설치는 이번 분석에서 확인하지 않았습니다. |
| 경고 | FieldFocused·RemoteDisplayInputs 미사용 dead_code 경고가 있습니다. |
| terminal | headless 독립 실행으로 오류 4건을 재현했습니다. [결과](architecture.md#terminal-재현-결과)에 있습니다. |
| 의존성 추적 | TLS verifier 우회, resize의 DisplayControl 전제를 확인했습니다. 실제 서버 handshake·resize 테스트와는 구분합니다. |
| 문서 통합 | 원본 19개 파일을 SHA-256 검증하여 백업했습니다. Windows metadata로 31개 직접 의존성을 확인했습니다. |
| 최초 license 검사 | 문서 통합 시 offline cargo-deny는 미캐시 의존성 때문에 실패했습니다. 이후 업그레이드의 online 검사 통과는 위 기록에 있습니다. |

최초 문서 통합 자체는 테스트·실서버 통과 상태를 추가하지 않았습니다. 이후 의존성 업그레이드 검증은 위 기록에서 별도로 관리합니다. 과거 Windows clipboard·XRDP 기록은 기존 기록으로 유지하고 commit·환경이 명확한 새 결과로 갱신하셔야 합니다.

## 문서 통합과 백업

문서 통합 시 `docs/archived`에 기존 상대 디렉터리를 유지해 복사하고 19개 파일의 SHA-256 일치를 확인했습니다. 현재 백업에는 설명 문서 14개가 있으며 license 원문은 docs/license에, MPL 안내는 architecture의 license 절에 있습니다. 향후 기록은 새 날짜의 snapshot으로 보관하시면 됩니다.

| 이전 문서 | 현재 위치 |
|---|---|
| [README](archived/README.md) | 루트 README의 목표·실행·지원 범위입니다. |
| [THIRD_PARTY_LICENSES](archived/THIRD_PARTY_LICENSES.md), [MPL 안내의 통합 내용](architecture.md#mpl-20과-간접-의존성) | architecture의 의존성·license와 개발 계획의 배포 점검입니다. |
| [아키텍처](archived/docs/kterm_architecture_overview.md) | architecture의 모듈·흐름·설정·protocol 설명입니다. |
| [버그 해결 기록](archived/docs/kterm_bug_resolution_report.md), [walkthrough](archived/docs/kterm_walkthrough_final.md) | architecture의 현재 구현·과거 수정·재현 문제입니다. |
| [UI 계획](archived/docs/implementation_plan.md), [추가 UI 계획](archived/docs/new_implementation_plan.md) | 확장 설계와 profile·pane·설정·검색 backlog입니다. |
| [RDP 계획](archived/docs/rdp_integration_plan.md), [NLA 계획](archived/docs/nla_credssp_implementation_plan.md) | architecture의 RDP 현황, 개발 우선순위·RDP 후속 범위·서버 검증입니다. |
| [VNC 계획](archived/docs/vnc_integration_plan.md), [호환성 matrix](archived/docs/vnc_compatibility_matrix.md) | architecture의 VNC 현황, 개발 우선순위·원격 서버 결과 표입니다. |
| [작업 목록](archived/docs/task.md) | 단계별 목표와 통합 backlog입니다. |
| [기능 격차 분석](archived/docs/mobaxterm-gap-analysis.md) | architecture의 확인된 문제, 개발 계획의 비교표·작업 목록·검증입니다. |
| [릴리즈 체크리스트](archived/docs/RELEASE_CHECKLIST.md) | 개발 계획의 릴리즈 체크리스트입니다. |

라이선스 원문·폰트 고지는 실행 문서 수와 별개의 배포 자료로 유지합니다. 원본 백업에는 역사적인 경로·계획·검증 표현이 그대로 남아 있으며 현재 지원 범위는 통합 문서에서 관리합니다.
