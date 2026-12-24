#!/bin/bash
# 시험 전용 WSL 배포판 안에서 root로 실행합니다. SSH(33822), xrdp(33890), TigerVNC(35920)를 127.0.0.1에만 엽니다.
set -e
[ "$WSL_DISTRO_NAME" = topos-rdp-test ] || { echo "topos-rdp-test 배포판에서만 실행합니다."; exit 1; }
cd "$(dirname "$0")"
export DEBIAN_FRONTEND=noninteractive
# 설치 중 서비스가 기본 포트로 시작되지 않게 합니다.
printf '#!/bin/sh\nexit 101\n' > /usr/sbin/policy-rc.d; chmod +x /usr/sbin/policy-rc.d
apt-get update -qq
apt-get install -y -qq --no-install-recommends openssh-server putty-tools xrdp xorgxrdp tigervnc-standalone-server tigervnc-tools openbox \
  ibus ibus-hangul ibus-gtk3 fonts-nanum dbus-x11 x11-utils x11-xkb-utils x11-xserver-utils xauth \
  python3-gi gir1.2-gtk-3.0 locales >/tmp/apt.log 2>&1 || { tail -20 /tmp/apt.log; exit 1; }
locale-gen ko_KR.UTF-8 >/dev/null

id tester >/dev/null 2>&1 || useradd -m -s /bin/bash tester
PW=$(head -c 4 /dev/urandom | od -An -tx1 | tr -d ' \n')   # VNC 비밀번호는 8자까지만 쓰입니다.
echo "tester:$PW" | chpasswd
(umask 077; echo "$PW" > /root/password)
install -d /home/tester/.config/tigervnc
echo "$PW" | tigervncpasswd -f > /home/tester/.config/tigervnc/passwd
chmod 600 /home/tester/.config/tigervnc/passwd
install -m 755 xsession /home/tester/.xsession
install -m 644 entry.py /home/tester/entry.py
chown -R tester: /home/tester

install -d /etc/ssh/sshd_config.d
cat > /etc/ssh/sshd_config.d/topos.conf <<'S'
Port 33822
ListenAddress 127.0.0.1
PermitRootLogin no
PasswordAuthentication yes
Match User keyonly
  AuthenticationMethods publickey
Match User mfa
  KbdInteractiveAuthentication yes
  AuthenticationMethods publickey,keyboard-interactive
S
# 여러 형식의 개인키입니다. 시험에서만 쓰며 암호는 모두 test-key입니다.
K=/home/tester/keys
rm -rf $K; install -d $K
ssh-keygen -q -t ed25519 -N test-key -f $K/ed25519
ssh-keygen -q -t rsa -b 2048 -m PEM -N test-key -f $K/rsa.pem
ssh-keygen -q -t ecdsa -N '' -f $K/ecdsa
echo test-key > $K/pass
puttygen $K/ed25519 --old-passphrase $K/pass --new-passphrase $K/pass -O private -o $K/ed25519.ppk
puttygen $K/rsa.pem --old-passphrase $K/pass --new-passphrase $K/pass --ppk-param version=2 -O private -o $K/rsa.ppk
chown -R tester: $K
for u in tester keyonly mfa; do
  id $u >/dev/null 2>&1 || useradd -m -s /bin/bash $u
  echo "$u:$PW" | chpasswd
  install -d -m 700 -o $u -g $u /home/$u/.ssh
  cat $K/*.pub > /home/$u/.ssh/authorized_keys
  chown $u: /home/$u/.ssh/authorized_keys
done
systemctl disable -q --now ssh.socket 2>/dev/null || true   # 켜져 있으면 위 포트 설정 대신 22번을 엽니다.

usermod -aG ssl-cert xrdp   # 없으면 인증서를 읽지 못해 TLS를 쓰지 않습니다.
sed -i 's/^port=3389/port=tcp:\/\/127.0.0.1:33890/' /etc/xrdp/xrdp.ini
sed -i 's/^AllowRootLogin=true/AllowRootLogin=false/' /etc/xrdp/sesman.ini
# xrdp의 기본 설정은 세부 종류 3을 Mac 키보드로 처리해 한/영, 한자 키가 동작하지 않습니다.
grep -q rdp_keyboard_kr101a /etc/xrdp/xrdp_keyboard.ini || cat >> /etc/xrdp/xrdp_keyboard.ini <<'I'

; 한국어 101키 A형(오른쪽 Alt=한/영, 오른쪽 Ctrl=한자)
[rdp_keyboard_kr101a]
keyboard_type=8
keyboard_subtype=3
variant=kr104
rdp_layouts=default_rdp_layouts
layouts_map=default_layouts_map
I

# WSLg가 읽기 전용으로 붙이는 X 소켓 폴더를 이 배포판에서만 분리합니다.
cat > /etc/systemd/system/topos-x11.service <<'U'
[Unit]
Before=xrdp-sesman.service topos-vnc.service
[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=/bin/sh -c 'while umount /tmp/.X11-unix 2>/dev/null; do :; done; mkdir -p /tmp/.X11-unix; chmod 1777 /tmp/.X11-unix'
[Install]
WantedBy=multi-user.target
U
cat > /etc/systemd/system/topos-vnc.service <<'U'
[Service]
User=tester
WorkingDirectory=/home/tester
Environment=HOME=/home/tester
ExecStart=/bin/sh -c '/usr/bin/Xtigervnc :20 -geometry 1280x720 -depth 24 -localhost=1 -rfbport 35920 -SecurityTypes VncAuth -PasswordFile /home/tester/.config/tigervnc/passwd & sleep 1; DISPLAY=:20 sh /home/tester/.xsession vnc'
[Install]
WantedBy=multi-user.target
U
rm -f /usr/sbin/policy-rc.d
systemctl daemon-reload
systemctl enable -q ssh topos-x11 topos-vnc xrdp xrdp-sesman
systemctl restart ssh topos-x11 xrdp-sesman xrdp topos-vnc
echo 준비됐습니다.
