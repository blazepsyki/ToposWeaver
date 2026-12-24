# 결정 사항

새 앱(GPUI)을 1차 완성하면서 개발 중에 정한 내용입니다. 화면 구성 자체는 [확정한 화면 구성](ui-and-oss-review.md#확정한-화면-구성)에 따로 있습니다. 여기의 항목은 추천안으로 먼저 구현했으므로, 바꾸고 싶은 항목의 번호와 원하는 안을 알려 주시면 됩니다.

- 정리일: 2026-12-25, 한국 시간 기준입니다.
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
| [L2](#연결과-종료) | SSH terminal은 끊겨도 자동으로 다시 연결하지 않습니다. |

## 서버 신뢰와 비밀번호

| 번호 | 정한 내용 | 이유 | 다른 선택지 | 수정 규모·위치 |
|---|---|---|---|---|
| S1 | 처음 보는 SSH 서버 키와 RDP 인증서는 지문을 보여 주고 묻습니다. 저장한 지문과 다르면 붉은 경고를 띄웁니다. 비밀번호는 승인한 뒤에 보냅니다. | 서버를 확인하지 않고 비밀번호를 보내는 문제를 막습니다. | 처음에는 묻지 않고 저장, 바뀐 서버는 항상 거절 | 작음, [trust.rs](../crates/topos-protocols/src/trust.rs) |
| S2 | 비밀번호와 개인키 암호는 접속 창에서 저장을 골랐고 로그인에 성공했을 때만 Windows 자격 증명 관리자에 보관합니다. 기본은 저장하지 않음입니다. 저장하지 않아도 연결된 세션이나 터널이 있으면 메모리에 있는 값을 다시 씁니다. | 같은 Windows 사용자만 읽을 수 있고, 틀린 비밀번호를 보관하지 않습니다. | 기본값을 저장으로 변경, 마스터 비밀번호로 잠근 파일에 저장 | 기본값은 작음, 파일 저장은 큼, [vault.rs](../crates/topos-core/src/vault.rs) |
| S3 | 지문은 자료 폴더의 `topos_weaver_trusted.json`에 저장합니다. `~/.ssh/known_hosts`에 있는 서버는 묻지 않으며, 그 파일을 고치지는 않습니다. | 다른 프로그램의 파일을 바꾸지 않습니다. | `known_hosts`에도 기록 | 작음, [ssh.rs](../crates/topos-protocols/src/ssh.rs) |
| S4 | RDP 인증서는 발급 기관을 검사하지 않고 지문만 비교합니다. | 사내 Windows PC는 대부분 자체 서명 인증서를 씁니다. | 공인 인증서면 묻지 않기 | 중간, [rdp.rs](../crates/topos-protocols/src/rdp.rs) |
| S5 | 묻는 화면을 연결하지 않은 코드에서는 처음 보는 서버는 허용하고 바뀐 서버만 거절합니다. 앱은 항상 묻습니다. | 이전 `iced` 앱을 위한 동작이었고, 지금은 자동 시험만 씁니다. | 처음 보는 서버도 거절 | 작음, [trust.rs](../crates/topos-protocols/src/trust.rs) |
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
| L2 | SSH terminal, Telnet, RDP는 끊기면 알리기만 하고, Enter나 단추로 다시 연결합니다. VNC는 설정을 켜면 최대 5번 다시 연결합니다. 터널은 T2를 따릅니다. | SSH는 다시 연결해도 실행하던 프로그램이 이어지지 않으므로, 끊긴 것을 알고 마지막 출력을 본 뒤에 연결하는 편이 안전합니다. | 세션 설정으로 자동 재연결 추가, VNC의 기본값을 켬으로 변경 | 추가는 중간, 기본값은 작음, [settings.rs](../crates/topos-core/src/settings.rs) |
| L3 | VNC의 첫 접속이 실패하면 자동 재연결을 켰어도 바로 알립니다. | 주소나 비밀번호가 틀린 경우가 많습니다. | 첫 접속도 다시 시도 | 작음, [vnc.rs](../crates/topos-protocols/src/vnc.rs) |
| L4 | 로컬 셸 탭을 닫으면 콘솔을 닫고, 2초 뒤에도 남은 셸은 강제로 끝냅니다. | 보이지 않는 셸이 남지 않습니다. | 기다리는 시간 변경 | 작음, [local.rs](../crates/topos-protocols/src/local.rs)의 `GRACE` |
| L5 | RDP는 그래픽 파이프라인(GFX)을 기본으로 쓰고, H.264는 쓰지 않는다고 알립니다. GFX는 설정에서 끌 수 있습니다. | 압축 효율이 높은 방식을 쓰면서 풀 수 없는 화면을 받지 않습니다. H.264는 K15에서 Windows 내장 해독기로 추가합니다. | 기본값을 끔으로 변경, H.264에 OpenH264 사용(Cisco DLL을 따로 받아야 합니다) | 기본값은 작음, 해독기는 중간, [rdp.rs](../crates/topos-protocols/src/rdp.rs)의 `GfxCapabilities` |

## 화면과 조작

| 번호 | 정한 내용 | 이유 | 다른 선택지 | 수정 규모·위치 |
|---|---|---|---|---|
| U1 | 오른쪽에는 정보, 파일, 터널, 상태 중 하나만 보여 줍니다. 마지막에 연 패널과 너비는 저장합니다. | 화면을 넓게 씁니다. | 여러 패널을 위아래로 함께 표시 | 중간, [workspace.rs](../crates/topos-ui-gpui/src/workspace.rs) |
| U2 | 탭과 분할 배치는 저장하지 않습니다. 앱을 다시 열면 시작 화면이 나옵니다. | 다시 열 때 모든 서버의 비밀번호를 물어야 합니다. | 배치와 세션 복원 | 큼, [workspace.rs](../crates/topos-ui-gpui/src/workspace.rs) |
| U3 | 연결된 탭을 닫거나 연결·터널·전송이 남은 채 종료하면 확인합니다. 설정에서 끌 수 있습니다. | 실행 중인 작업이 끊기는 것을 막습니다. | 기본값을 끔으로 변경 | 작음, [store.rs](../crates/topos-ui-gpui/src/store.rs)의 `confirm_close` |
| U4 | terminal에서는 Tab, Shift+Tab, Ctrl+C를 항상 서버로 보냅니다. 복사와 붙여넣기는 Ctrl+Shift+C와 Ctrl+Shift+V입니다. | 셸의 자동 완성과 중단이 우선입니다. | 글을 선택했을 때만 Ctrl+C로 복사 | 작음, [session_panel.rs](../crates/topos-ui-gpui/src/session_panel.rs), [workspace.rs](../crates/topos-ui-gpui/src/workspace.rs) |
| U5 | terminal의 이전 출력은 최대 10,000줄입니다. | 메모리 사용을 제한합니다. | 줄 수 변경 | 작음, [topos-terminal](../crates/topos-terminal/src/lib.rs)의 `HISTORY_LINES` |

## 앱 전체

| 번호 | 정한 내용 | 이유 | 다른 선택지 | 수정 규모·위치 |
|---|---|---|---|---|
| A1 | 이전 `iced` 앱을 지우고, 태그 릴리즈가 새 앱을 빌드하게 했습니다(2026-12-24). 새 버전 태그는 [남은 확인](development-plan.md#새-앱으로-전환)을 마친 뒤에 올립니다. | 이전 앱에서 가져올 기능이 없다고 결정하셨습니다. | git 이력에서 이전 앱 되살리기 | 중간, [release.yml](../.github/workflows/release.yml) |
| A2 | 설정과 세션 파일, 진단 로그는 실행 파일 옆에 둡니다. 쓸 수 없는 폴더이면 로그만 임시 폴더에 둡니다. | 폴더째 옮겨 쓸 수 있습니다. | `%APPDATA%`에 저장 | 작음, [files.rs](../crates/topos-core/src/files.rs)의 `data_dir` |
| A3 | X11은 아직 넣지 않았습니다. | 선택하신 화면 구성에 없던 기능입니다. M5에서 만듭니다. | 순서 변경 | 큼, [작업 목록](development-plan.md#작업-목록)의 K21 |
| A4 | 손상된 설정 파일은 다른 이름으로 옮기고 기본값으로 시작합니다. 세션, 터널, 서버 지문 파일은 옮기지 않고 저장을 막습니다. | 설정은 기본값으로도 쓸 수 있지만, 세션과 지문은 사용자가 되살려야 할 자료입니다. | 세션도 옮기고 새로 시작, 자동 백업 | 작음, [files.rs](../crates/topos-core/src/files.rs)의 `load_config` |
| A5 | 진단 로그는 실행할 때마다 새로 만들고 자동으로 지우지 않습니다. | 문제가 생긴 뒤 원인을 찾을 수 있습니다. | 개수나 기간을 정해 오래된 로그 삭제 | 작음, [logging.rs](../crates/topos-core/src/logging.rs) |
