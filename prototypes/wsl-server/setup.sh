#!/bin/bash
# 시험 전용 WSL 배포판 안에서 root로 실행합니다. SSH(33822), SFTP가 없는 SSH(33825와 33826), Telnet(33823과 33824), xrdp(33890),
# TigerVNC(35920)와 그 화면을 함께 보여 주는 x11vnc(35921)를 127.0.0.1에만 엽니다.
set -e
[ "$WSL_DISTRO_NAME" = topos-rdp-test ] || { echo "topos-rdp-test 배포판에서만 실행합니다."; exit 1; }
cd "$(dirname "$0")"
export DEBIAN_FRONTEND=noninteractive
# 설치 중 서비스가 기본 포트로 시작되지 않게 합니다.
printf '#!/bin/sh\nexit 101\n' > /usr/sbin/policy-rc.d; chmod +x /usr/sbin/policy-rc.d
apt-get update -qq
apt-get install -y -qq --no-install-recommends openssh-server putty-tools xrdp xorgxrdp tigervnc-standalone-server tigervnc-tools x11vnc openbox \
  pipewire pipewire-bin pipewire-pulse wireplumber pipewire-module-xrdp pulseaudio-utils \
  ibus ibus-hangul ibus-gtk3 fonts-nanum dbus-x11 x11-utils x11-xkb-utils x11-xserver-utils xauth \
  python3-gi gir1.2-gtk-3.0 locales tinyproxy-bin microsocks iproute2 inetutils-telnetd busybox-static tcsh >/tmp/apt.log 2>&1 || { tail -20 /tmp/apt.log; exit 1; }
locale-gen ko_KR.UTF-8 >/dev/null

id tester >/dev/null 2>&1 || useradd -m -s /bin/bash tester
# VNC 비밀번호는 8자까지만 쓰입니다. 다시 실행해도 h264.sh로 만든 서버와 어긋나지 않게 처음 만든 것을 계속 씁니다.
[ -s /root/password ] || (umask 077; head -c 4 /dev/urandom | od -An -tx1 | tr -d ' ' > /root/password)
PW=$(cat /root/password)
echo "tester:$PW" | chpasswd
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
cat > /etc/systemd/system/topos-x11vnc.service <<'U'
[Unit]
After=topos-vnc.service
[Service]
User=tester
Environment=HOME=/home/tester
ExecStart=/usr/bin/x11vnc -display :20 -rfbport 35921 -localhost -rfbauth /home/tester/.config/tigervnc/passwd -forever -shared -noxdamage
Restart=on-failure
RestartSec=2
[Install]
WantedBy=multi-user.target
U
# Windows에서 바로 닿지 않는 SSH 서버입니다. 이 배포판 안의 별도 네트워크에 있고 이름도 여기서만 찾을 수 있습니다.
cat > /etc/systemd/system/topos-inner.service <<'U'
[Unit]
After=ssh.service
[Service]
# WSL이 켜질 때마다 hosts를 새로 쓰므로 이름도 그때마다 넣습니다.
ExecStartPre=/bin/sh -c 'grep -q inner.topos /etc/hosts || echo "10.77.0.2 inner.topos" >> /etc/hosts'
ExecStartPre=/bin/sh -c 'mkdir -p /run/sshd; ip netns del inner 2>/dev/null; ip link del to-inner 2>/dev/null; ip netns add inner && ip link add to-inner type veth peer name eth0 netns inner && ip addr add 10.77.0.1/24 dev to-inner && ip link set to-inner up && ip -n inner addr add 10.77.0.2/24 dev eth0 && ip -n inner link set eth0 up && ip -n inner link set lo up'
ExecStart=/usr/sbin/ip netns exec inner /usr/sbin/sshd -D -p 2222 -o ListenAddress=10.77.0.2
ExecStopPost=-/usr/sbin/ip netns del inner
[Install]
WantedBy=multi-user.target
U
# SFTP가 없는 SSH 서버 두 개입니다. 33826은 공유기처럼 BusyBox의 명령만 씁니다.
rm -rf /opt/busybox; install -d /opt/busybox
for a in $(/bin/busybox --list); do ln -s /bin/busybox /opt/busybox/$a; done
ln -sf /usr/bin/scp /opt/busybox/scp
for n in 33825 33826; do cat > /etc/ssh/topos-$n.conf <<C
Port $n
ListenAddress 127.0.0.1
PidFile none
PermitRootLogin no
UsePAM yes
PasswordAuthentication yes
C
cat > /etc/systemd/system/topos-scp-$n.service <<U
[Service]
ExecStartPre=/bin/mkdir -p /run/sshd
ExecStart=/usr/sbin/sshd -D -f /etc/ssh/topos-$n.conf
[Install]
WantedBy=multi-user.target
U
done
echo 'SetEnv PATH=/opt/busybox' >> /etc/ssh/topos-33826.conf
# 로그인 셸이 sh와 다르고, 명령만 실행할 때도 안내문을 출력하는 계정입니다.
id noisy >/dev/null 2>&1 || useradd -m -s /bin/tcsh noisy
echo "noisy:$PW" | chpasswd
echo 'echo "Welcome (안내문)"' > /home/noisy/.cshrc
chown noisy: /home/noisy/.cshrc
# tester가 고칠 수 있지만 소유자는 root인 파일입니다.
install -d -o tester -g tester /srv/topos
install -m 666 -o root -g root /dev/null /srv/topos/shared
# 만든 곳이 다른 Telnet 서버 두 가지입니다(inetutils, netkit). 패키지끼리 충돌해 netkit은 실행 파일만 씁니다.
systemctl disable -q --now inetutils-inetd 2>/dev/null || true   # 모든 주소에 23번을 엽니다.
(cd /tmp && rm -rf netkit && apt-get download -qq telnetd-ssl 2>/dev/null && dpkg -x telnetd-ssl_*.deb netkit && rm telnetd-ssl_*.deb)
install -m 755 "$(find /tmp/netkit -name in.telnetd -type f | head -1)" /usr/local/sbin/netkit-telnetd
install -d /etc/telnetd-ssl   # 암호화를 쓰지 않아도 인증서가 없으면 시작하지 않습니다.
openssl req -x509 -newkey rsa:2048 -nodes -days 3650 -subj /CN=topos-test -keyout /tmp/telnet.key -out /tmp/telnet.crt 2>/dev/null
(umask 077; cat /tmp/telnet.key /tmp/telnet.crt > /etc/telnetd-ssl/telnetd.pem); rm /tmp/telnet.key /tmp/telnet.crt
for n in 33823 33824; do cat > /etc/systemd/system/topos-telnet-$n.socket <<U
[Socket]
ListenStream=127.0.0.1:$n
Accept=yes
[Install]
WantedBy=sockets.target
U
done
telnet_service(){ printf '[Service]\nExecStart=%s\nStandardInput=socket\nStandardOutput=socket\nStandardError=journal\n' "$2" > /etc/systemd/system/topos-telnet-$1@.service; }
telnet_service 33823 '-/usr/sbin/telnetd -h'
telnet_service 33824 '-/usr/local/sbin/netkit-telnetd -h -L /usr/bin/login'
# 실제 프록시 프로그램 두 가지입니다. 둘 다 로그인해야 쓸 수 있습니다.
cat > /etc/tinyproxy-topos.conf <<C
Port 33128
Listen 127.0.0.1
Timeout 600
BasicAuth tester $PW
C
chmod 600 /etc/tinyproxy-topos.conf
cat > /etc/systemd/system/topos-http-proxy.service <<'U'
[Service]
ExecStart=/usr/bin/tinyproxy -d -c /etc/tinyproxy-topos.conf
[Install]
WantedBy=multi-user.target
U
cat > /etc/systemd/system/topos-socks-proxy.service <<'U'
[Service]
ExecStart=/bin/sh -c 'exec microsocks -i 127.0.0.1 -p 33180 -u tester -P "$(cat /root/password)"'
[Install]
WantedBy=multi-user.target
U
rm -f /usr/sbin/policy-rc.d
systemctl daemon-reload
systemctl enable -q ssh topos-x11 topos-vnc topos-x11vnc xrdp xrdp-sesman topos-inner topos-http-proxy topos-socks-proxy topos-scp-33825 topos-scp-33826 topos-telnet-33823.socket topos-telnet-33824.socket
systemctl restart ssh topos-x11 xrdp-sesman xrdp topos-vnc topos-x11vnc topos-inner topos-http-proxy topos-socks-proxy topos-scp-33825 topos-scp-33826 topos-telnet-33823.socket topos-telnet-33824.socket
echo 준비됐습니다.
