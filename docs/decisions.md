# 결정 사항

새 앱(GPUI)을 1차 완성하면서 개발 중에 정한 내용입니다. 화면 구성 자체는 [확정한 화면 구성](ui-and-oss-review.md#확정한-화면-구성)에 따로 있습니다. 여기의 항목은 추천안으로 먼저 구현했으므로, 바꾸고 싶은 항목의 번호와 원하는 안을 알려 주시면 됩니다.

- 정리일: 2026-12-28, 한국 시간 기준입니다.
- **수정 규모**는 바꿀 때 필요한 작업입니다. 작음은 값이나 문구 수준, 중간은 한두 파일, 큼은 새 기능 수준입니다.

## 먼저 검토할 항목

쓰는 방식에 영향이 크거나 데이터에 관련된 항목입니다.

| 번호 | 확인할 점 |
|---|---|
| [S2](#서버-신뢰와-비밀번호) | 비밀번호는 접속 창에서 저장을 고른 것만 Windows 자격 증명 관리자에 보관합니다. 기본은 저장하지 않음입니다. |
| [S7](#서버-신뢰와-비밀번호) | 개인키를 지정하지 않으면 agent의 키를 4개까지만 시도합니다. |
| [F4](#파일) | 서버에서 지운 파일은 되돌릴 수 없습니다. |
| [F6, F9](#파일) | 전송을 취소하면 서버에는 일부만 보낸 파일이, 이 컴퓨터에는 임시 파일이 남습니다. 임시 파일은 전송 목록에서 빼면 지웁니다. |
| [R1](#rdpvnc의-파일-보내기) | RDP로 파일을 보내면 이 컴퓨터의 클립보드 내용이 바뀝니다. |
| [T2, T5](#터널) | 켠 터널은 끊기면 스스로 다시 연결합니다. 앱을 시작할 때 켜는 터널은 비밀번호를 묻지 않습니다. |
| [E3](#터미널) | 출력 기록에는 화면에 나온 비밀번호나 개인 정보도 그대로 남습니다. 기본은 기록하지 않음입니다. |
| [E6](#터미널) | 서버의 프로그램이 이 PC의 클립보드에 글을 넣는 것은 기본으로 막습니다. tmux·vim의 복사를 쓰려면 켜야 합니다. |
| [U2, U6](#화면과-조작) | 지난번 배치는 기억하지만 앱을 시작할 때 바로 열지는 않습니다. 배치를 열 때 비밀번호를 묻지 않습니다. |
| [L2](#연결과-종료) | SSH terminal은 끊겨도 자동으로 다시 연결하지 않습니다. RDP와 VNC는 설정을 켜야 다시 연결합니다. |
| [V3](#원격-화면) | VNC를 쓰는 동안 이 PC에서 복사한 글이 서버로 가고, 서버에서 복사한 글이 이 PC로 옵니다. 기본은 켬입니다. |
| [V4](#원격-화면) | Windows 키와 Alt+Tab은 전체 화면에서만 원격으로 갑니다. 탭과 별도 창에서는 이 PC에서 동작합니다. |
| [C4](#telnetserial로컬-셸) | Serial에 연결하면 DTR과 RTS를 켭니다. 이때 다시 시작하는 장비(Arduino 보드 등)가 있습니다. |
| [A7](#앱-전체) | VNC 라이브러리를 저장소에 넣어 직접 고칩니다. 원본의 새 버전은 라이선스가 바뀌어 쓰지 않습니다. |

## 서버 신뢰와 비밀번호

| 번호 | 정한 내용 | 이유 | 다른 선택지 | 수정 규모·위치 |
|---|---|---|---|---|
| S1 | 처음 보는 SSH 서버 키와 RDP 인증서는 지문을 보여 주고 묻습니다. 저장한 지문과 다르면 붉은 경고를 띄웁니다. 비밀번호는 승인한 뒤에 보냅니다. | 서버를 확인하지 않고 비밀번호를 보내는 문제를 막습니다. | 처음에는 묻지 않고 저장, 바뀐 서버는 항상 거절 | 작음, [trust.rs](../crates/topos-protocols/src/trust.rs) |
| S2 | 비밀번호와 개인키 암호는 접속 창에서 저장을 골랐고 로그인에 성공했을 때만 Windows 자격 증명 관리자에 보관합니다. 기본은 저장하지 않음입니다. 저장하지 않아도 연결된 세션이나 터널이 있으면 메모리에 있는 값을 다시 씁니다. | 같은 Windows 사용자만 읽을 수 있고, 틀린 비밀번호를 보관하지 않습니다. | 기본값을 저장으로 변경, 마스터 비밀번호로 잠근 파일에 저장 | 기본값은 작음, 파일 저장은 큼, [vault.rs](../crates/topos-core/src/vault.rs) |
| S3 | 지문은 자료 폴더의 `topos_weaver_trusted.json`에 저장합니다. `~/.ssh/known_hosts`에 있는 서버는 묻지 않으며, 그 파일을 고치지는 않습니다. | 다른 프로그램의 파일을 바꾸지 않습니다. | `known_hosts`에도 기록 | 작음, [ssh.rs](../crates/topos-protocols/src/ssh.rs) |
| S4 | RDP 인증서는 발급 기관을 검사하지 않고 지문만 비교합니다. | 사내 Windows PC는 대부분 자체 서명 인증서를 씁니다. | 공인 인증서면 묻지 않기 | 중간, [rdp.rs](../crates/topos-protocols/src/rdp.rs) |
| S5 | 묻는 화면을 연결하지 않은 코드에서는 처음 보는 서버는 허용하고 바뀐 서버만 거절합니다. 앱은 묻거나, 물을 수 없을 때(터널 재연결, 배치 열기)는 처음 보는 서버도 거절합니다. | 이전 `iced` 앱을 위한 동작이었고, 지금은 자동 시험만 씁니다. | 처음 보는 서버도 거절 | 작음, [trust.rs](../crates/topos-protocols/src/trust.rs) |
| S6 | SSH는 접속한 뒤 서버가 요구하는 값만 묻습니다. 개인키, 서버의 질문(MFA), 비밀번호 순서로 시도합니다. | 개인키로 로그인하는 서버에서 비밀번호를 묻지 않습니다. 비밀번호와 일회용 번호를 함께 묻는 서버도 처리합니다. | 세션마다 로그인 방식 지정 | 중간, [ssh_auth.rs](../crates/topos-protocols/src/ssh_auth.rs) |
| S7 | 개인키 파일을 지정하면 그 키만 씁니다. 지정하지 않으면 agent의 키를 4개까지 시도합니다. `~/.ssh`의 키 파일은 자동으로 쓰지 않습니다. | 서버는 보통 6번 실패하면 연결을 끊으므로 비밀번호를 입력할 기회를 남깁니다. | 개수 변경, `~/.ssh/id_ed25519` 등 자동 시도 | 개수는 작음, 자동 시도는 중간, [ssh_auth.rs](../crates/topos-protocols/src/ssh_auth.rs)의 `AGENT_KEYS` |
| S8 | agent 전달은 기본으로 끄고, 켠 세션의 terminal에만 적용합니다. | 전달을 켜면 그 서버의 관리자가 접속 중에 사용자의 키로 로그인할 수 있습니다. | 기본값을 켬으로 변경 | 작음, [settings.rs](../crates/topos-core/src/settings.rs) |
| S9 | OpenSSH 인증서는 쓰지 않습니다. 암호화된 PEM은 AES-128-CBC로 잠근 RSA 키만 읽고, 나머지는 변환 방법을 안내합니다. | 사용하는 라이브러리의 지원 범위입니다. `ssh-keygen -p`로 바꿀 수 있습니다. | 인증서 지원 추가 | 중간, [ssh_auth.rs](../crates/topos-protocols/src/ssh_auth.rs) |
| S10 | 보관한 비밀번호는 세션이 아니라 계정(방식·사용자·주소·포트)마다 하나입니다. 세션을 지우면 같은 계정을 쓰는 다른 세션이 없을 때만 함께 지웁니다. | 같은 서버를 가리키는 세션이 여럿이어도 한 번만 바꾸면 됩니다. | 세션마다 따로 보관 | 중간, [vault.rs](../crates/topos-core/src/vault.rs) |
| S11 | 일회용 번호처럼 서버가 묻는 다른 값은 저장할 수 없습니다. | 다음에 쓸 수 없는 값입니다. | 없음 | 작음, [ssh_auth.rs](../crates/topos-protocols/src/ssh_auth.rs) |
| S12 | 세션 내보내기 파일에는 비밀번호, 개인키 파일의 내용, 최근 접속 시각을 넣지 않습니다. 개인키 파일의 경로는 들어 있습니다. | 파일을 다른 사람에게 주어도 로그인할 수 없습니다. | 암호로 잠근 파일에 비밀번호 포함, 고른 폴더만 내보내기 | 각각 중간, [profile.rs](../crates/topos-core/src/profile.rs)의 `export` |

NLA를 쓰지 않는 RDP 서버는 비밀번호가 틀려도 연결은 되므로(서버의 로그인 화면이 나옵니다) 틀린 비밀번호가 보관될 수 있습니다. 세션 메뉴나 설정에서 지울 수 있습니다.

Windows PC의 RDP 인증서는 유효 기간이 지나면 새로 만들어지므로 S1의 경고가 나올 수 있습니다.

## 연결 경로

| 번호 | 정한 내용 | 이유 | 다른 선택지 | 수정 규모·위치 |
|---|---|---|---|---|
| G1 | 경유 서버는 저장한 SSH 세션 중에서 고릅니다. 그 세션도 다른 세션이나 프록시를 거칠 수 있으며, 8곳까지 이어집니다. | 주소, 개인키, 비밀번호를 한 곳에서 관리합니다. | 세션 편집 창에 경유 서버의 주소를 직접 입력 | 중간, [profile.rs](../crates/topos-core/src/profile.rs)의 `Via`와 `steps` |
| G2 | 탭, 전송 탭, 터널마다 경유 서버에 따로 연결합니다. | 하나가 끊기거나 닫혀도 나머지는 유지됩니다. | 한 연결을 함께 사용. 경유 서버의 로그인 횟수가 줄어듭니다. | 큼, [route.rs](../crates/topos-protocols/src/route.rs) |
| G3 | 서버 지문과 비밀번호는 거치는 길마다 따로 기록합니다. | 경유 서버에서 보는 `10.0.0.5`나 `localhost`는 이 컴퓨터에서 보는 것과 다른 서버일 수 있습니다. | 주소만으로 구분 | 작음, [trust.rs](../crates/topos-protocols/src/trust.rs), [vault.rs](../crates/topos-core/src/vault.rs)의 `via` |
| G4 | 프록시는 SOCKS5와 HTTP CONNECT를 지원합니다. 로그인은 사용자 이름과 비밀번호만 쓰며, 이 값은 암호화하지 않고 프록시에 보낸다고 알립니다. | 두 방식이 가장 널리 쓰이며 이 로그인 방식에는 암호화가 없습니다. | SOCKS4, HTTPS 프록시, Windows 통합 인증(NTLM), Windows의 프록시 설정 사용 | 각각 중간, [route.rs](../crates/topos-protocols/src/route.rs) |
| G5 | 접속할 서버의 이름 찾기(DNS)는 마지막에 거친 곳이 합니다. | 안쪽 네트워크의 이름을 그대로 쓸 수 있습니다. | 이 컴퓨터에서 찾기 | 작음, [route.rs](../crates/topos-protocols/src/route.rs) |
| G6 | MobaXterm의 SSH gateway 설정은 가져오지 않습니다. | 가져온 뒤 세션 편집의 연결 경로에서 정할 수 있습니다. | 가져올 때 경유 세션을 함께 만들기 | 중간, [moba_import.rs](../crates/topos-core/src/moba_import.rs) |

## 터미널

| 번호 | 정한 내용 | 이유 | 다른 선택지 | 수정 규모·위치 |
|---|---|---|---|---|
| E1 | 찾기는 `Ctrl+Shift+F`로 열고 입력한 글자를 그대로 찾습니다. 대문자를 쓰면 대소문자를 구분합니다. `Enter`는 위쪽(이전 출력), `Shift+Enter`는 아래쪽으로 갑니다. | 터미널에서는 대부분 지난 출력을 거슬러 찾습니다. | 정규식 찾기, 대소문자 단추, `Enter`를 아래쪽으로 | 방향은 작음, 나머지는 중간, [search.rs](../crates/topos-terminal/src/search.rs), [find.rs](../crates/topos-ui-gpui/src/find.rs) |
| E2 | 주소는 `Ctrl`을 누르고 눌러야 열립니다. 가리키면 실제로 열 주소를 보여 줍니다. 화면의 글에서는 `http`와 `https`만, 프로그램이 글자에 붙인 링크(OSC 8)는 `mailto`까지 엽니다. | 글자를 고르다가 잘못 여는 것을 막습니다. 다른 형식은 이 PC의 파일이나 앱을 실행할 수 있습니다. | 그냥 눌러 열기, 허용할 형식 추가 | 작음, [link.rs](../crates/topos-terminal/src/link.rs) |
| E3 | 출력 기록은 기본으로 끄고, 세션 설정이나 터미널의 오른쪽 단추 메뉴에서 켭니다. 자료 폴더의 `recordings`에 연결할 때마다 새 파일을 만들며 자동으로 지우지 않습니다. | 비밀번호나 개인 정보가 남을 수 있습니다. | 폴더 지정, 날짜별로 이어 쓰기, 오래된 파일 자동 삭제 | 각각 작음~중간, [record.rs](../crates/topos-core/src/record.rs) |
| E4 | 기록은 색과 커서 이동을 처리한 결과만 글로 남깁니다. vim이나 top 같은 전체 화면 프로그램의 화면은 빠집니다. | 메모장에서 바로 읽을 수 있습니다. | 받은 데이터를 그대로 저장, 줄마다 시각 표시 | 중간, [transcript.rs](../crates/topos-terminal/src/transcript.rs) |
| E5 | 문자 인코딩은 세션마다 고릅니다. UTF-8, EUC-KR, Shift_JIS, EUC-JP, GB18030, Big5, windows-1252가 있고 기본은 UTF-8입니다. 그 인코딩에 없는 글자는 `?`로 보냅니다. | 자동으로 알아내면 틀릴 수 있고, 틀리면 입력도 깨집니다. | 다른 인코딩 추가, 연결한 채로 바꾸기 | 추가는 작음, [options.rs](../crates/topos-ui-gpui/src/options.rs)의 `ENCODINGS` |
| E6 | 프로그램이 클립보드에 글을 넣는 요청(OSC 52)은 기본으로 막고, 처음 막을 때 알립니다. 세션 설정에서 허용할 수 있습니다. 클립보드를 읽어 가는 요청은 항상 거부합니다. | 서버가 사용자 몰래 붙여넣을 내용을 바꾸거나 복사한 비밀번호를 가져갈 수 있습니다. | 넣는 요청을 기본으로 허용 | 작음, [settings.rs](../crates/topos-core/src/settings.rs)의 `terminal_copy` |
| E7 | 여러 줄 붙여넣기는 줄마다 바로 실행되는 셸에서만 내용을 보여 주고 묻습니다. 붙여넣기를 구분하는 셸(bash, zsh 등의 기본 상태)에서는 묻지 않습니다. 설정에서 끌 수 있습니다. | 실수로 여러 명령이 실행되는 것만 막습니다. | 항상 묻기, 묻지 않기 | 작음, [session_panel.rs](../crates/topos-ui-gpui/src/session_panel.rs)의 `paste` |
| E8 | 탭에는 저장한 세션 이름을 그대로 두고, 프로그램이 정한 제목은 탭의 도움말과 세션 정보에 보여 줍니다. | 서버가 정한 제목으로 다른 서버처럼 보이게 할 수 없습니다. | 탭 이름을 프로그램의 제목으로 바꾸기 | 작음, [session_panel.rs](../crates/topos-ui-gpui/src/session_panel.rs)의 `title` |
| E9 | 벨은 소리를 내지 않고, 보고 있지 않은 탭에 종을 표시합니다. 그 탭을 보면 사라집니다. | 셸에서 Tab을 누를 때마다 소리가 나는 것을 피합니다. | 소리 내기, 작업 표시줄 깜박임 | 소리는 작음, [live.rs](../crates/topos-ui-gpui/src/live.rs)의 `after_output` |
| E10 | 글꼴은 이 PC에 설치된 고정폭 글꼴 중에서 고르며 모든 터미널에 적용합니다. 기본은 앱에 들어 있는 D2Coding입니다. | 폭이 다른 글꼴은 줄이 맞지 않습니다. | 세션마다 다른 글꼴, 글꼴 파일 지정 | 중간, [settings_view.rs](../crates/topos-ui-gpui/src/settings_view.rs) |

## Telnet·Serial·로컬 셸

| 번호 | 정한 내용 | 이유 | 다른 선택지 | 수정 규모·위치 |
|---|---|---|---|---|
| C1 | Telnet은 서버가 협상을 시작한 뒤에만 이쪽의 기능(터미널 종류, 화면 크기 등)을 알립니다. 지원하지 않는 요청은 거절합니다. | 메일 서버처럼 Telnet이 아닌 서비스에 접속해도 알 수 없는 바이트를 보내지 않습니다. | 접속하자마자 알리기 | 작음, [telnet.rs](../crates/topos-protocols/src/telnet.rs)의 `negotiate` |
| C2 | Telnet 서버가 글자를 하나씩 받겠다고 하기 전에는 Enter를 누를 때까지 모았다가 한 줄씩 보냅니다. 그 전에는 Backspace와 Ctrl+U로 고칠 수 있고 화살표 키는 쓰지 않습니다. 입력한 글자는 서버가 표시하지 않을 때만 이 PC에서 표시합니다. 표시를 "끔"으로 하면 모으지 않고 바로 보냅니다. | 한 줄씩 받는 서비스에서는 잘못 입력한 글자를 고칠 방법이 이것뿐입니다. | 항상 바로 보내기 | 작음, [telnet.rs](../crates/topos-protocols/src/telnet.rs)의 `send` |
| C3 | Enter가 보내는 줄 끝은 자동이 기본입니다. Telnet은 CR+LF, Serial은 CR을 보냅니다. 세션마다 바꿀 수 있습니다. | Telnet 표준과 장비 콘솔의 일반적인 방식입니다. | 기본값 변경 | 작음, [telnet.rs](../crates/topos-protocols/src/telnet.rs), [serial.rs](../crates/topos-protocols/src/serial.rs) |
| C4 | Serial에 연결하면 DTR과 RTS를 켭니다. 연결한 뒤 터미널의 오른쪽 단추 메뉴에서 끌 수 있습니다. RTS/CTS 흐름 제어를 고르면 RTS는 장치가 맡습니다. | DTR이 꺼져 있으면 아무것도 보내지 않는 USB 콘솔이 많습니다. DTR이 켜질 때 다시 시작하는 장비도 있습니다. | 세션마다 처음 상태를 정하는 설정 추가 | 작음, [serial.rs](../crates/topos-protocols/src/serial.rs)의 `drive` |
| C5 | Serial은 장치가 분리되면 알리고 끝냅니다. 자동으로 다시 연결을 켜면 취소할 때까지 1초마다 확인해 장치가 돌아오면 이어서 씁니다. | 장비를 다시 켤 때마다 USB 장치가 사라졌다 나타나는 경우가 있어 횟수를 제한하지 않습니다. | 기본값을 켬으로 변경, 횟수 제한 | 작음, [serial.rs](../crates/topos-protocols/src/serial.rs)의 `run` |
| C6 | Break는 터미널의 오른쪽 단추 메뉴와 세션 정보 패널에서 보냅니다. Serial은 0.4초 동안 유지합니다. 단축키는 없습니다. | 장비가 복구 모드로 들어가거나 멈출 수 있어 잘못 누르지 않게 합니다. | 단축키 추가, 시간 설정 | 작음, [session_panel.rs](../crates/topos-ui-gpui/src/session_panel.rs), [serial.rs](../crates/topos-protocols/src/serial.rs)의 `BREAK` |
| C7 | WSL은 배포판마다 하나씩 보여 주고 배포판의 홈 폴더에서 시작합니다. Docker Desktop과 Rancher Desktop의 내부용 배포판은 뺍니다. 배포판의 이름은 Windows의 등록 정보에서 읽습니다. | `wsl --list`는 느리고 WSL을 깨울 수 있습니다. | 이 앱의 폴더에서 시작, 모두 보여 주기 | 작음, [local_shell.rs](../crates/topos-core/src/local_shell.rs) |

## 파일

| 번호 | 정한 내용 | 이유 | 다른 선택지 | 수정 규모·위치 |
|---|---|---|---|---|
| F1 | 오른쪽 파일 패널은 terminal의 연결을 함께 쓰고, 두 칸 전송 탭은 따로 연결합니다. | 큰 파일을 보내도 terminal이 느려지지 않고, terminal을 닫아도 전송이 이어집니다. | 모두 한 연결 사용 | 중간, [files_tab.rs](../crates/topos-ui-gpui/src/files_tab.rs) |
| F2 | 같은 이름이 있으면 덮어쓰기, 겹치는 것 빼고 보내기, 취소 중에서 고릅니다. 폴더는 내용을 합칩니다. | 파일마다 묻지 않고 한 번에 정합니다. | 파일마다 묻기, 새 파일만 보내기 | 중간, [transfer.rs](../crates/topos-ui-gpui/src/transfer.rs) |
| F3 | 여러 전송은 순서를 기다리지 않고 동시에 진행합니다. | 작은 파일이 큰 파일을 기다리지 않습니다. | 한 번에 몇 개씩 순서대로 | 중간, [transfer.rs](../crates/topos-ui-gpui/src/transfer.rs) |
| F4 | 이 컴퓨터의 파일은 휴지통으로 보내고, 서버의 파일은 확인한 뒤 완전히 지웁니다. 이동(F6)의 원본도 같습니다. | SFTP에는 휴지통이 없습니다. | 서버에 휴지통 폴더를 두고 옮기기 | 중간, [pane.rs](../crates/topos-ui-gpui/src/pane.rs) |
| F5 | 폴더를 가리키는 링크는 따라가지 않고 건너뛴 뒤 알립니다. | 끝없이 도는 링크와 뜻하지 않은 대량 전송을 막습니다. | 링크가 가리키는 폴더까지 보내기 | 중간, [sftp.rs](../crates/topos-protocols/src/sftp.rs) |
| F6 | 받는 파일은 임시 이름으로 받아 끝나면 이름을 바꿉니다. 보내는 파일은 원래 이름에 바로 씁니다. 중간에 멈춘 전송은 "이어서 전송"을 눌러야 이어 갑니다. | 서버 파일의 권한과 소유자를 유지합니다. 끊긴 이유를 모르는 채 전송이 되풀이되는 것을 막습니다. | 보낼 때도 임시 이름 사용, 자동으로 이어 가기 | 중간, [sftp.rs](../crates/topos-protocols/src/sftp.rs), [transfer.rs](../crates/topos-ui-gpui/src/transfer.rs) |
| F7 | 숨김 파일을 항상 보여 주고, 전송한 파일의 수정 시각은 옮기지 않습니다. | 서버 관리에서는 숨김 파일을 자주 다룹니다. | 숨김 파일 켜고 끄기, 수정 시각 유지 | 각각 작음, [pane.rs](../crates/topos-ui-gpui/src/pane.rs), [sftp.rs](../crates/topos-protocols/src/sftp.rs) |
| F8 | 두 번 누르면 폴더만 엽니다. 파일은 열지 않습니다. | 원격 편집(K20)이 아직 없습니다. | 내려받아 연결된 프로그램으로 열기 | 큼, [pane.rs](../crates/topos-ui-gpui/src/pane.rs) |
| F9 | 받다가 만 파일은 `이름.식별값.topos-part`로 남깁니다. 서버, 경로, 크기, 수정 시각이 모두 같을 때만 이어받으며, 앱을 다시 켠 뒤에도 이어받습니다. 전송 목록에서 빼면 지웁니다. | 다른 내용을 이어 붙이지 않습니다. | 취소하면 바로 지우기, 파일 전체의 해시 비교 | 작음, [sftp.rs](../crates/topos-protocols/src/sftp.rs) |
| F10 | 보내기는 앱을 켜 둔 동안 전송 목록에서만 이어 갑니다. 원본이 그대로이고 서버에 있는 끝부분이 같을 때 1 MB 앞에서 다시 보냅니다. | 원래 이름에 바로 쓰므로, 기록이 없으면 서버의 파일이 보내다가 만 것인지 알 수 없습니다. | 임시 이름으로 보내 앱을 다시 켠 뒤에도 이어 가기 | 중간, [sftp.rs](../crates/topos-protocols/src/sftp.rs) |
| F11 | 권한은 읽기·쓰기·실행만 바꿉니다. setuid 같은 특수 권한과 소유자는 그대로 둡니다. 폴더 안까지 바꿀 때 실행할 수 없던 파일에는 실행 권한을 주지 않고, 링크는 건너뜁니다. | 폴더에 755를 적용해도 문서가 실행 파일이 되지 않습니다. | 모두 같은 값으로 바꾸기, 특수 권한과 소유자 변경 | 작음, [sftp.rs](../crates/topos-protocols/src/sftp.rs), [dialogs.rs](../crates/topos-ui-gpui/src/dialogs.rs) |

## RDP·VNC의 파일 보내기

| 번호 | 정한 내용 | 이유 | 다른 선택지 | 수정 규모·위치 |
|---|---|---|---|---|
| R1 | RDP는 고른 파일을 이 컴퓨터의 클립보드에 넣습니다. 원격 화면에서 Ctrl+V로 붙여넣습니다. | 서버에 따로 설치할 것이 없습니다. 탐색기에서 복사해 붙여넣는 방법도 같은 경로를 씁니다. | 이 컴퓨터의 드라이브를 원격에 연결(K27) | 큼, [clipboard.rs](../crates/topos-protocols/src/clipboard.rs) |
| R2 | VNC는 같은 주소의 SSH 전송 탭을 엽니다. 저장한 SSH 세션이 있으면 그 설정을 씁니다. | VNC 표준에는 파일 전송이 없습니다. | 서버별 비표준 확장 | 큼, [files_tab.rs](../crates/topos-ui-gpui/src/files_tab.rs)의 `open_for_host` |

RDP의 파일 붙여넣기는 서버가 지원해야 합니다. Ubuntu의 xrdp는 파일 내용을 받지 못하는 상태로 배포되는 판이 있습니다.

## 터널

| 번호 | 정한 내용 | 이유 | 다른 선택지 | 수정 규모·위치 |
|---|---|---|---|---|
| T1 | 터널은 저장한 SSH 세션을 골라 만들고, 켜면 terminal과 별도로 연결합니다. | terminal을 닫아도 터널이 유지됩니다. | terminal의 연결을 함께 사용 | 중간, [tunnels.rs](../crates/topos-ui-gpui/src/tunnels.rs) |
| T2 | 켠 터널은 끊기면 1초, 2초, 5초, 10초, 30초, 60초 간격으로 계속 다시 연결합니다. 로그인을 거절당하면 3번 만에 그만두고 알립니다. | 노트북을 덮거나 네트워크가 바뀌어도 터널이 유지됩니다. 횟수를 제한해 계정이 잠기는 것을 막습니다. | 터널마다 재연결 끄기, 횟수와 간격 변경 | 작음, [tunnel.rs](../crates/topos-protocols/src/tunnel.rs)의 `keep` |
| T3 | 포트를 여는 주소의 기본값은 `127.0.0.1`입니다. 다른 주소를 넣으면 다른 컴퓨터도 접속할 수 있다고 알립니다. | 실수로 네트워크에 공개하지 않습니다. | 기본값을 전체 주소로 변경 | 작음, [tunnels.rs](../crates/topos-ui-gpui/src/tunnels.rs) |
| T4 | SOCKS는 SOCKS5의 TCP 연결만 지원하며 인증은 없습니다. | 브라우저와 대부분의 프로그램이 이 방식을 씁니다. | SOCKS4, UDP, 사용자 인증 | 중간, [tunnel.rs](../crates/topos-protocols/src/tunnel.rs) |
| T5 | 앱을 시작할 때 켜는 것은 터널마다 고르며 기본은 켜지 않음입니다. 시작할 때와 다시 연결할 때는 아무것도 묻지 않습니다. 개인키나 저장한 비밀번호로 로그인할 수 없거나 처음 보는 서버이면 켜지 않고 알립니다. | 앱을 열 때마다 여러 창이 뜨거나, 자리를 비운 사이 질문이 쌓이는 것을 막습니다. | 시작할 때 비밀번호 묻기 | 작음, [tunnels.rs](../crates/topos-ui-gpui/src/tunnels.rs)의 `start_saved` |
| T6 | 세션 설정에서 연결 확인 간격을 0으로 두어도 터널은 30초마다 확인합니다. | 확인하지 않으면 네트워크가 끊긴 것을 알 수 없어 다시 연결하지 못합니다. | 세션 설정을 그대로 따르기 | 작음, [tunnel.rs](../crates/topos-protocols/src/tunnel.rs)의 `keep` |

## 서버 상태 감시

| 번호 | 정한 내용 | 이유 | 다른 선택지 | 수정 규모·위치 |
|---|---|---|---|---|
| M1 | 상태 패널을 열어 둔 동안에만 3초마다 읽습니다. | 보지 않을 때 서버에 부담을 주지 않습니다. | 간격 변경, 항상 읽기 | 작음, [status.rs](../crates/topos-ui-gpui/src/status.rs)의 `PERIOD` |
| M2 | Linux 서버만 지원하며, 서버에 설치하는 것은 없습니다. | `/proc`와 `df`만 읽습니다. | macOS·BSD 지원 | 중간, [monitor.rs](../crates/topos-protocols/src/monitor.rs) |
| M3 | 막대와 숫자로만 보여 주고, 75%와 90%에서 색과 글을 바꿉니다. 네트워크로 연결한 디스크는 뺍니다. | 좁은 패널에서 읽기 쉽습니다. | 시간에 따른 그래프, 알림 | 그래프는 중간, [status.rs](../crates/topos-ui-gpui/src/status.rs) |

## 연결과 종료

| 번호 | 정한 내용 | 이유 | 다른 선택지 | 수정 규모·위치 |
|---|---|---|---|---|
| L1 | 접속과 로그인을 30초로 제한합니다. 서버 지문을 묻는 동안은 세지 않습니다. VNC는 세션 설정값(기본 10초)을 씁니다. | 응답이 없는 서버를 계속 기다리지 않습니다. | 시간 변경, 세션마다 설정 | 시간은 작음, 설정은 중간, [task.rs](../crates/topos-protocols/src/task.rs)의 `CONNECT_LIMIT` |
| L2 | SSH terminal과 Telnet은 끊기면 알리기만 하고, Enter나 단추로 다시 연결합니다. RDP와 VNC는 설정을 켜면 최대 5번 다시 연결합니다. 기본은 끔입니다. Serial은 [C5](#telnetserial로컬-셸)를 따릅니다. 서버가 세션을 끝냈거나(로그아웃, 다른 접속이 세션을 가져감) 로그인하지 못했으면 다시 연결하지 않습니다. 터널은 T2를 따릅니다. | SSH는 다시 연결해도 실행하던 프로그램이 이어지지 않으므로, 끊긴 것을 알고 마지막 출력을 본 뒤에 연결하는 편이 안전합니다. 두 컴퓨터가 같은 RDP 세션을 번갈아 빼앗는 일과 계정이 잠기는 것을 막습니다. | SSH에 자동 재연결 추가, RDP·VNC의 기본값을 켬으로 변경 | 추가는 중간, 기본값은 작음, [settings.rs](../crates/topos-core/src/settings.rs) |
| L3 | RDP와 VNC의 첫 접속이 실패하면 자동 재연결을 켰어도 바로 알립니다. | 주소나 비밀번호가 틀린 경우가 많습니다. | 첫 접속도 다시 시도 | 작음, [vnc.rs](../crates/topos-protocols/src/vnc.rs) |
| L4 | 로컬 셸 탭을 닫으면 콘솔을 닫고, 2초 뒤에도 남은 셸은 강제로 끝냅니다. | 보이지 않는 셸이 남지 않습니다. | 기다리는 시간 변경 | 작음, [local.rs](../crates/topos-protocols/src/local.rs)의 `GRACE` |
| L5 | RDP는 그래픽 파이프라인(GFX)과 H.264를 기본으로 씁니다. 각각 설정에서 끌 수 있습니다. H.264는 Windows에 들어 있는 해독기로 풀고, 해독기가 없거나 화면이 4096×2304보다 크면 쓰지 않습니다. 6초쯤 계속 풀지 못하면 자동 재접속 설정과 상관없이 H.264 없이 다시 접속합니다. | 움직임이 많은 화면을 적은 데이터로 더 빠르게 받습니다([측정값](development-log.md#2026-12-25-k15-rdp와-vnc-보완)). Windows N처럼 해독기가 없는 컴퓨터에서도 앱이 켜집니다. | 기본값을 끔으로 변경, 그래픽 카드로 풀기(4K에서 더 빠를 수 있으나 재지 않았습니다) | 기본값은 작음, 그래픽 카드는 큼, [h264.rs](../crates/topos-protocols/src/h264.rs) |

## 원격 화면

| 번호 | 정한 내용 | 이유 | 다른 선택지 | 수정 규모·위치 |
|---|---|---|---|---|
| V1 | RDP의 도메인은 `도메인\사용자`로 저장합니다. 세션 편집에서는 칸을 나눠 보여 주고, 접속 창과 주소에는 이어서 씁니다. | 기존 세션 파일의 형식을 바꾸지 않습니다. | 도메인을 따로 저장 | 중간, [connection.rs](../crates/topos-core/src/connection.rs)의 `split_domain` |
| V2 | RDP는 화면 크기를 "탭 크기에 맞춤"으로 둔 세션만 접속 중에도 크기를 바꿉니다. VNC는 설정을 켜야 바꾸며 기본은 끔입니다. 창을 끄는 동안에는 요청하지 않고 멈춘 뒤 0.4초에 요청합니다. | VNC는 여러 사람이 같은 화면을 볼 수 있어 다른 사람의 화면까지 바뀝니다. | VNC의 기본값을 켬으로 변경 | 작음, [settings.rs](../crates/topos-core/src/settings.rs), [task.rs](../crates/topos-protocols/src/task.rs)의 `WantedSize` |
| V3 | VNC의 클립보드 공유는 기본으로 켭니다. 원격 화면에서 키나 마우스 단추를 누를 때 이 PC에서 새로 복사한 글을 보내고, 서버의 글은 그 세션을 보고 있을 때만 받습니다. 글만 주고받으며 1 MiB까지입니다. | 복사와 붙여넣기는 원격 작업의 기본 기능입니다. 다른 일을 하는 동안 복사한 비밀번호가 서버로 가거나, 뒤에 있는 서버가 이 PC의 클립보드를 바꾸는 일을 막습니다. | 기본값을 끔으로 변경, 한쪽 방향만 허용 | 기본값은 작음, 방향은 중간, [live.rs](../crates/topos-ui-gpui/src/live.rs)의 `share_clipboard` |
| V4 | Windows 키, Alt+Tab, Alt+Esc, Ctrl+Esc는 탭과 별도 창에서는 이 PC에서, 전체 화면에서는 원격에서 동작합니다(2026-12-28). 세션 설정을 켜면 탭과 별도 창에서도 원격에 보냅니다. Win+L과 Ctrl+Alt+Del은 항상 이 PC에서 동작합니다. | 사용자가 전체 화면에서 되기를 원하셨습니다. Windows의 원격 데스크톱도 기본으로 전체 화면에서만 보냅니다. 창에서도 보내면 키보드로 다른 창에 갈 수 없습니다. | 기본값을 창에서도 보내기로 변경 | 작음, [live.rs](../crates/topos-ui-gpui/src/live.rs)의 `wants_system_keys` |
| V5 | VNC의 화면 전체는 접속할 때 한 번만 받습니다. 크기가 바뀌거나 풀지 못한 영역이 있을 때만 다시 받습니다. | 2초마다 다시 받으면 글이 많은 화면에서 가만히 있어도 1초에 215 KB를 받았습니다. | 일정한 간격으로 다시 받기 | 작음, [vnc.rs](../crates/topos-protocols/src/vnc.rs)의 `VNC_HEAL_INTERVAL` |
| V6 | 전체 화면은 별도 창을 모니터에 채워 만듭니다. 탭에서 켜면 끝낼 때 탭으로, 별도 창에서 켜면 그 창으로 돌아갑니다. terminal도 전체 화면으로 쓸 수 있습니다(2026-12-28). | 켜기 전의 자리로 돌아가는 것이 자연스럽습니다. | 끝내면 항상 별도 창으로 두기, 여러 모니터에 채우기(K27) | 작음, [workspace.rs](../crates/topos-ui-gpui/src/workspace.rs)의 `toggle_full` |
| V7 | 전체 화면의 도구 띠는 켠 직후 3초 동안 보이고 숨습니다. 마우스를 화면 맨 위에 0.25초 대면 다시 나오고, 떠나면 숨습니다. 고정할 수 있으며 고정한 상태는 기억하지 않습니다. 마우스 단추를 누른 채로 맨 위에 가면 나오지 않습니다. | Windows의 원격 데스크톱과 비슷합니다. 원격 창을 위로 끌어 최대화하거나 맨 위의 탭을 누를 때 방해하지 않습니다. | 기다리는 시간 변경, 고정 상태 기억 | 작음, [session_panel.rs](../crates/topos-ui-gpui/src/session_panel.rs)의 `EDGE_WAIT`, `show_bar` |
| V8 | 전체 화면 단축키는 `Ctrl+Alt+Break`입니다. | Windows의 원격 데스크톱과 같고, 서버의 프로그램이 거의 쓰지 않습니다. Break 키가 없는 키보드에서는 단추나 메뉴를 씁니다. | F11이나 Alt+Enter 쓰기(원격 프로그램에 보낼 수 없게 됩니다) | 작음, [keyhook.rs](../crates/topos-ui-gpui/src/keyhook.rs)의 `hook` |

## 화면과 조작

| 번호 | 정한 내용 | 이유 | 다른 선택지 | 수정 규모·위치 |
|---|---|---|---|---|
| U1 | 오른쪽에는 정보, 파일, 터널, 상태 중 하나만 보여 줍니다. 마지막에 연 패널과 너비는 저장합니다. | 화면을 넓게 씁니다. | 여러 패널을 위아래로 함께 표시 | 중간, [workspace.rs](../crates/topos-ui-gpui/src/workspace.rs) |
| U2 | 열어 둔 세션과 분할 배치를 기억하지만, 앱을 다시 열면 시작 화면이 나오고 "지난번 배치"를 눌러야 엽니다. 바로 열기는 설정에서 켭니다. | 앱을 켤 때마다 여러 서버에 한꺼번에 접속하지 않습니다. | 기본값을 바로 열기로 변경 | 작음, [store.rs](../crates/topos-ui-gpui/src/store.rs)의 `restore_layout` |
| U3 | 연결된 탭을 닫거나 연결·터널·전송이 남은 채 종료하면 확인합니다. 설정에서 끌 수 있습니다. | 실행 중인 작업이 끊기는 것을 막습니다. | 기본값을 끔으로 변경 | 작음, [store.rs](../crates/topos-ui-gpui/src/store.rs)의 `confirm_close` |
| U4 | terminal에서는 Tab, Shift+Tab, Ctrl+C를 항상 서버로 보냅니다. 복사와 붙여넣기는 Ctrl+Shift+C와 Ctrl+Shift+V입니다. | 셸의 자동 완성과 중단이 우선입니다. | 글을 선택했을 때만 Ctrl+C로 복사 | 작음, [session_panel.rs](../crates/topos-ui-gpui/src/session_panel.rs), [workspace.rs](../crates/topos-ui-gpui/src/workspace.rs) |
| U5 | terminal의 이전 출력은 최대 10,000줄입니다. | 메모리 사용을 제한합니다. | 줄 수 변경 | 작음, [topos-terminal](../crates/topos-terminal/src/lib.rs)의 `HISTORY_LINES` |
| U6 | 배치를 열 때는 비밀번호나 지문을 묻지 않습니다. 묻지 않고 로그인할 수 없는 탭은 자리만 잡고 "로그인" 단추를 보여 줍니다. | 접속 창이 여러 개 겹쳐 뜨는 것을 막습니다. | 탭마다 차례로 묻기 | 중간, [live.rs](../crates/topos-ui-gpui/src/live.rs)의 `quiet` |
| U7 | 배치에는 세션 탭과 별도 창만 넣습니다. 시작 화면, 설정, 전송 탭은 넣지 않습니다. 지워진 세션은 빼고 열며 알림을 띄웁니다. | 다시 열 때 필요한 것은 세션입니다. | 전송 탭도 저장 | 중간, [layouts.rs](../crates/topos-ui-gpui/src/layouts.rs) |
| U8 | 배치를 열어도 지금 열린 세션은 끊지 않고 첫 탭 묶음으로 옮깁니다. | 배치를 잘못 골라도 작업이 끊기지 않습니다. | 지금 세션을 닫고 배치만 열기 | 중간, [layouts.rs](../crates/topos-ui-gpui/src/layouts.rs)의 `open` |
| U9 | 창의 위치와 크기도 기억합니다. 화면 밖이면 가운데에 엽니다. | 모니터를 떼어도 창을 찾을 수 있습니다. | 항상 같은 크기로 열기 | 작음, [layouts.rs](../crates/topos-ui-gpui/src/layouts.rs)의 `bounds` |
| U10 | 메뉴는 파일, 편집, 세션, 보기, 배치, 도움말입니다. 지금 쓸 수 없는 항목은 흐리게 보여 줍니다. 양쪽 아이콘 줄은 그대로 둡니다(2026-12-28). | 자주 쓰는 것은 아이콘으로, 나머지는 메뉴로 찾습니다. | 아이콘 줄에서 메뉴와 겹치는 단추 빼기 | 작음, [commands.rs](../crates/topos-ui-gpui/src/commands.rs), [workspace.rs](../crates/topos-ui-gpui/src/workspace.rs) |
| U11 | `Alt+F`, `Alt+E`, `Alt+S`, `Alt+V`, `Alt+L`, `Alt+H`로 메뉴를 엽니다. terminal이나 원격 화면을 쓰는 중에는 열지 않고 서버로 보냅니다. | 셸과 원격 프로그램이 `Alt` 조합을 씁니다. | 항상 메뉴 열기 | 작음, [menu_bar.rs](../crates/topos-ui-gpui/src/menu_bar.rs)의 `bind_keys` |
| U12 | `Ctrl+Shift+P`는 세션과 명령을 함께 찾습니다. `>`로 시작하면 명령만 찾습니다. | 세션을 찾는 일이 더 잦습니다. | VS Code처럼 `>`를 채워서 열기 | 작음, [workspace.rs](../crates/topos-ui-gpui/src/workspace.rs) |
| U13 | 빠른 실행에 저장하지 않은 주소를 넣으면 "새 연결"이 나오고 바로 접속합니다. 포트에 맞는 프로토콜을 앞에 두고, `rdp://`처럼 프로토콜을 쓰면 그것만 보여 줍니다. | 저장하지 않고도 한 번만 접속할 수 있습니다. | 저장한 세션만 찾기 | 작음, [quick_open.rs](../crates/topos-ui-gpui/src/quick_open.rs)의 `targets` |
| U14 | 창을 좁히면 찾기 칸을 먼저 줄이고, 그다음에 뒤쪽 메뉴부터 `…`로 모읍니다. 모두 모이면 ☰ 하나만 남습니다(2026-12-28). | VS Code와 같은 방식을 원하셨습니다. | 메뉴를 먼저 접고 찾기 칸 남기기 | 작음, [menu_bar.rs](../crates/topos-ui-gpui/src/menu_bar.rs)의 `FINDER` |
| U15 | 창은 너비 400까지 줄일 수 있습니다. 좁으면 옆 패널을 잠시 줄이고, 넓히면 저장한 너비로 돌아갑니다. | 저장한 너비를 잃지 않습니다. | 좁으면 옆 패널 숨기기 | 작음, [workspace.rs](../crates/topos-ui-gpui/src/workspace.rs)의 `CENTER_WIDTH` |

## 앱 전체

| 번호 | 정한 내용 | 이유 | 다른 선택지 | 수정 규모·위치 |
|---|---|---|---|---|
| A1 | 이전 `iced` 앱을 지우고, 태그 릴리즈가 새 앱을 빌드하게 했습니다(2026-12-24). 정식 버전 태그는 [남은 확인](development-plan.md#새-앱으로-전환)을 마친 뒤에 올립니다. | 이전 앱에서 가져올 기능이 없다고 결정하셨습니다. | git 이력에서 이전 앱 되살리기 | 중간, [release.yml](../.github/workflows/release.yml) |
| A2 | 설치한 앱의 설정, 세션, 로그는 `%LOCALAPPDATA%\ToposWeaver`에 둡니다. 설치하지 않고 실행한 앱은 실행 파일 옆에 둡니다. 쓸 수 없는 폴더이면 로그만 임시 폴더에 둡니다. | 새 버전을 설치하거나 앱을 지워도 자료가 남습니다. 로그와 출력 기록이 커질 수 있어, 회사 계정에서 PC끼리 복사되는 `%APPDATA%`는 쓰지 않습니다. | `%APPDATA%`에 저장, 설치 폴더에 저장 | 작음, [files.rs](../crates/topos-core/src/files.rs)의 `default_dir` |
| A3 | X11은 아직 넣지 않았습니다. | 선택하신 화면 구성에 없던 기능입니다. M5에서 만듭니다. | 순서 변경 | 큼, [작업 목록](development-plan.md#작업-목록)의 K21 |
| A4 | 손상된 설정 파일은 다른 이름으로 옮기고 기본값으로 시작합니다. 세션, 터널, 서버 지문 파일은 옮기지 않고 저장을 막습니다. | 설정은 기본값으로도 쓸 수 있지만, 세션과 지문은 사용자가 되살려야 할 자료입니다. | 세션도 옮기고 새로 시작, 자동 백업 | 작음, [files.rs](../crates/topos-core/src/files.rs)의 `load_config` |
| A5 | 진단 로그는 실행할 때마다 새로 만들고 자동으로 지우지 않습니다. | 문제가 생긴 뒤 원인을 찾을 수 있습니다. | 개수나 기간을 정해 오래된 로그 삭제 | 작음, [logging.rs](../crates/topos-core/src/logging.rs) |
| A6 | 더 이상 관리되지 않는다는 권고 4건(`atomic-polyfill`, `paste`, `pin-utils`, `ttf-parser`)은 이유를 적고 의존성 검사에서 제외합니다. 새 권고가 나오면 검사가 실패합니다. | 알려진 취약점은 아니며, GPUI와 IronRDP 안에서 쓰여 이 프로젝트에서 바꿀 수 없습니다. | 제외하지 않고 검사 실패로 두기, 해당 라이브러리를 고쳐 직접 관리 | 제외 취소는 작음, 직접 관리는 큼, [deny.toml](../deny.toml) |
| A7 | VNC 라이브러리 `vnc-rs` 0.6.1을 [vendor/vnc-rs](../vendor/vnc-rs/TOPOS-CHANGES.md)에 넣고 클립보드를 추가했습니다. | 원본 저장소가 2026-12-24에 라이선스를 MIT/Apache-2.0에서 MITNC-1.1로 바꿨습니다. 0.6.1까지는 이전 라이선스로 배포됐으므로 계속 쓸 수 있습니다. 그 뒤의 코드는 가져오지 않습니다. | 다른 VNC 라이브러리로 교체, 직접 구현 | 큼, [vnc.rs](../crates/topos-protocols/src/vnc.rs) |
| A8 | M2는 개발을 마친 것을 달성으로 봅니다(2026-12-25). 배율이 다른 모니터 사이로 창 옮기기와 0.3 릴리즈는 미룹니다. | 사용자가 정했습니다. 두 번째 모니터와 릴리즈 승인이 있어야 할 수 있는 일입니다. | 두 항목까지 마친 뒤 달성으로 보기 | 없음, [직접 확인할 항목](development-plan.md#직접-확인할-항목) |
| A9 | 실행 파일 하나 대신 설치 프로그램을 릴리즈합니다(2026-12-25). 서명은 나중에 추가합니다. | 사용자가 정했습니다. 다른 PC에서 시험하기 쉽습니다. 서명이 없는 동안은 Windows가 실행을 막는 창을 띄울 수 있습니다. | 압축 파일도 함께 올리기, 서명한 뒤 올리기 | 작음, [installer](../installer/build.ps1) |
| A10 | 관리자 권한 없이 지금 사용자에게만 설치합니다. 앱을 지울 때 설정과 세션은 지우지 않습니다. | 권한이 없는 PC에서도 설치할 수 있고, 실수로 세션을 잃지 않습니다. | 모든 사용자에게 설치하기, 지울 때 자료도 지울지 묻기 | 작음, [topos-weaver.iss](../installer/topos-weaver.iss) |
| A11 | 설치 프로그램은 Inno Setup으로 만듭니다. | 무료로 배포할 수 있고, 한국어를 지원하며, GitHub의 빌드 환경에 들어 있습니다. | NSIS, MSI(WiX) | 중간, [topos-weaver.iss](../installer/topos-weaver.iss) |
| A12 | 직접 확인이 끝나기 전에도 다른 PC에서 시험할 수 있게 시험판(`v0.2.0-beta.1`처럼 `-`가 있는 태그)은 올립니다. 정식 버전은 확인을 마친 뒤 올립니다. | 미룬 확인 항목은 다른 PC와 장비가 있어야 합니다. | 확인을 마칠 때까지 아무것도 올리지 않기 | 작음, [release.yml](../.github/workflows/release.yml) |
