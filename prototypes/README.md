# UI 시제품

[오픈소스 재사용과 UI 구조 검토](../docs/ui-and-oss-review.md#시제품-결과)의 측정에 사용한 코드입니다. 제품이 아니며 제품 빌드에 포함되지 않습니다. 서버 인증서를 확인하지 않으므로 신뢰하는 서버에만 연결합니다.

| 폴더 | 내용 |
|---|---|
| [gpui-shell/core](gpui-shell/core) | RDP·VNC·terminal 세션입니다. UI에 의존하지 않습니다. |
| [gpui-shell/ui](gpui-shell/ui) | GPUI 화면, 배치, 테마, 원격 키 입력입니다. |
| [gpui-shell/testserver](gpui-shell/testserver) | 127.0.0.1에서만 접속을 받는 RDP·VNC 시험 서버입니다. |
| [gpui-shell/skins](gpui-shell/skins) | 테마와 배치 예시입니다. |
| [wsl-server](wsl-server) | 시험 전용 WSL 배포판에 SSH, Telnet, xrdp, TigerVNC, x11vnc를 구성합니다. H.264를 쓰는 RDP 서버와 RD Gateway는 따로 추가합니다. |

이전 `iced` 앱의 렌더러를 재던 `iced-bench`는 이전 앱과 함께 지웠습니다. 소스는 git 이력에 있습니다.

## 빌드

`gpui-shell`에서 실행합니다.

```powershell
cargo build --release
```

`CARGO_TARGET_DIR`를 지정하지 않으면 실행 파일은 `target\release`에 생깁니다.

## 직접 확인하기

아래 스크립트는 시험 서버와 시제품을 실행하고, 서버가 받은 키를 원격 화면 왼쪽 아래와 콘솔에 표시합니다. 시제품 창을 닫으면 시험 서버도 종료됩니다.

```powershell
pwsh -File manual-check.ps1 -Bin target\release
```

1. RDP와 VNC 화면을 각각 클릭하고 한/영, 한자, 일반 키를 누릅니다. 화면 왼쪽 아래의 누름과 뗌 횟수가 같아야 합니다. 키를 길게 누르면 누름이 더 많이 표시됩니다.
2. terminal에서 한글을 입력합니다. 조합 중인 글자가 캐럿 위치에 보이고, 확정한 글자가 빠지거나 중복되지 않아야 합니다.
3. 탭과 분할선을 끌어 배치를 바꿉니다. 원격 화면이 끊기지 않아야 합니다.

### xrdp와 TigerVNC

`wsl-server`에서 실행합니다. 시험 전용 배포판 `topos-rdp-test`가 없으면 새로 만들고, 시제품으로 두 서버에 연결합니다. 다른 배포판은 변경하지 않습니다. 서버는 127.0.0.1에만 열리며 시제품을 닫으면 배포판도 종료됩니다.

```powershell
pwsh -File check.ps1 -Bin ..\gpui-shell\target\release
wsl --unregister topos-rdp-test   # 시험이 끝난 뒤 배포판 삭제
```

원격 입력 창에서 한/영 전환과 한자 변환을 확인합니다.

### 제품 연결 코드 시험

위 배포판과 시험 서버에 제품의 연결 코드로 접속하는 자동 시험입니다. 창을 띄우지 않습니다. `wsl-server`에서 실행합니다.

```powershell
pwsh -File live-tests.ps1 -Bin ..\gpui-shell\target\release
```

SSH 대량 출력·붙여넣기·로그인 실패, 개인키 다섯 종류와 추가 질문, agent 전달, RDP·VNC의 화면과 입력, RDP 반복 접속, NLA 로그인과 실패를 확인합니다. SSH의 vim·less·top·tmux와 로컬 PowerShell 7·CMD의 한글 편집도 확인합니다. Telnet 서버 두 종류의 협상과 한글 편집, WSL 배포판을 골라 여는 것도 확인합니다. SFTP와 SCP의 파일 전송, 원격 파일 편집, 세 종류의 터널, 서버 상태 읽기, 처음 보는 서버 키 확인, 실제 프록시와 SSH 서버를 거친 접속도 포함합니다. RDP의 소리·크기 변경·자동 재접속, VNC의 클립보드와 크기 변경도 확인합니다. 소리 시험은 이 PC의 스피커로 작은 소리를 몇 초 냅니다. Windows RDP 서버와 실제 SSH agent는 확인하지 않습니다. 2026-12-28보다 먼저 만든 배포판에는 개인키 시험용 계정, 프록시, 소리 모듈, Telnet 서버, SFTP를 끈 SSH 서버가 없을 수 있으므로 `wsl -d topos-rdp-test -u root -- bash ./setup.sh`를 한 번 실행합니다. 컴퓨터에 부하가 크면 RDP 시험이 실패할 수 있으므로 빌드와 동시에 실행하지 않습니다.

H.264 시험에는 서버가 더 필요합니다. 배포판에서 [h264.sh](wsl-server/h264.sh)를 한 번 실행하면 Debian(sid)의 FreeRDP와 xrdp를 `/srv/sid`에 따로 설치합니다. 만들지 않았으면 이 시험은 건너뜁니다. 속도는 이름을 지정했을 때만 잽니다.

```powershell
wsl -d topos-rdp-test -u root -- bash ./h264.sh
pwsh -File live-tests.ps1 -Bin ..\gpui-shell\target\release -Filter rdp_speed
```

RD Gateway 시험에는 배포판에서 [rdgw.sh](wsl-server/rdgw.sh)를 한 번 실행합니다. [rdpgw](https://github.com/bolkedebruin/rdpgw)(Apache-2.0)와 시험용 OIDC 서버를 `/opt/rdpgw`에 설치하고 127.0.0.1에만 엽니다. rdpgw는 실행 파일을 따로 배포하지 않으므로 공식 컨테이너 이미지에서 꺼내고 SHA-256을 확인합니다. 만들지 않았으면 이 시험은 건너뜁니다. Windows에서 `https://localhost:33443/connect?host=127.0.0.1:33890`을 브라우저로 열면 로그인한 뒤의 `.rdp` 파일을 받을 수 있습니다.

```powershell
wsl -d topos-rdp-test -u root -- bash ./rdgw.sh
pwsh -File live-tests.ps1 -Bin ..\gpui-shell\target\release -Filter rdgw_
```

시험 코드는 [live_tests.rs](../crates/topos-protocols/src/live_tests.rs), [terminal_live_tests.rs](../crates/topos-protocols/src/terminal_live_tests.rs), [service_live_tests.rs](../crates/topos-protocols/src/service_live_tests.rs)에 있습니다.

### 다른 서버

실제 서버에는 다음과 같이 연결합니다. 비밀번호는 환경 변수로만 받습니다.

```powershell
$env:TOPOS_RDP_PASSWORD = Read-Host -MaskInput
target\release\topos-proto-ui.exe --rdp 주소:3389:사용자

$env:TOPOS_VNC_PASSWORD = Read-Host -MaskInput
target\release\topos-proto-ui.exe --vnc 주소:5900
```

원격 Windows의 메모장에서 한/영 전환과 한자 변환을 확인합니다. `--layout`으로 지정한 파일에는 바뀐 배치가 저장되므로 예시 파일은 복사해서 사용합니다.
