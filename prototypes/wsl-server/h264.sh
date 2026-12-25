#!/bin/bash
# setup.sh 다음에 root로 실행합니다. H.264를 쓰는 RDP 서버 두 가지를 127.0.0.1에 엽니다. Ubuntu의 xrdp와 FreeRDP는
# H.264 없이 빌드돼 있어 Debian(sid)의 공식 패키지를 /srv/sid에 따로 설치합니다.
#   33891  FreeRDP shadow 서버. TigerVNC와 같은 화면이며 NLA로 로그인합니다(도메인 CORP).
#   33892  xrdp. 글이 계속 올라가는 화면이라 속도를 재기 좋습니다.
set -e
[ "$WSL_DISTRO_NAME" = topos-rdp-test ] || { echo "topos-rdp-test 배포판에서만 실행합니다."; exit 1; }
R=/srv/sid
export DEBIAN_FRONTEND=noninteractive LC_ALL=C.UTF-8
if [ ! -x $R/usr/sbin/xrdp ]; then
  apt-get install -y -qq --no-install-recommends debootstrap debian-archive-keyring >/tmp/apt.log 2>&1
  [ -f $R/etc/debian_version ] || debootstrap --variant=minbase sid $R http://deb.debian.org/debian >/tmp/debootstrap.log
  printf '#!/bin/sh\nexit 101\n' > $R/usr/sbin/policy-rc.d; chmod +x $R/usr/sbin/policy-rc.d
  unshare -m sh -c "mount -t proc proc $R/proc; exec chroot $R sh -c 'apt-get update -qq; exec apt-get install -y -qq --no-install-recommends \
    freerdp-shadow-x11 winpr-utils xrdp xorgxrdp xserver-xorg-core xterm x11-xserver-utils xauth fonts-nanum'" >/tmp/sid.log 2>&1
fi

PW=$(cat /root/password); ID=$(id -u tester)
chroot $R id tester >/dev/null 2>&1 || chroot $R useradd -m -s /bin/bash -u $ID tester
echo "tester:$PW" | chroot $R chpasswd
chroot $R usermod -aG ssl-cert xrdp   # 없으면 인증서를 읽지 못해 TLS를 쓰지 않습니다.
(umask 077; chroot $R winpr-hash -u tester -d CORP -p "$PW" -f sam > $R/etc/topos-sam; chown $ID $R/etc/topos-sam)
cat > $R/home/tester/.xsession <<'X'
xsetroot -solid '#335577'
export LC_ALL=C.UTF-8
exec xterm -geometry 440x140+0+0 -fa NanumGothicCoding -fs 14 -bg '#101820' -fg '#e0e0e0' -e sh -c 'n=0; while :; do n=$((n+1)); printf "\033[3%dm%06d 가나다라 The quick brown fox jumps over the lazy dog 0123456789\033[0m " $((n % 7 + 1)) $n; [ $((n % 200)) = 0 ] && sleep 0.03; done'
X
chown $ID $R/home/tester/.xsession
sed -i 's/^port=3389/port=tcp:\/\/127.0.0.1:33892/' $R/etc/xrdp/xrdp.ini
sed -i 's/^X11DisplayOffset=.*/X11DisplayOffset=40/' $R/etc/xrdp/sesman.ini

# 이 서비스에서만 보이는 mount를 하고 그 안에서 실행합니다.
cat > /usr/local/bin/in-sid <<'I'
#!/bin/sh
R=/srv/sid
mount -t proc proc $R/proc; mount --rbind /dev $R/dev; mount -t tmpfs tmpfs $R/run
mkdir -p $R/tmp/.X11-unix; mount --bind /tmp/.X11-unix $R/tmp/.X11-unix
exec chroot $R "$@"
I
chmod +x /usr/local/bin/in-sid
cat > /etc/systemd/system/topos-shadow.service <<U
[Unit]
After=topos-vnc.service
[Service]
ExecStart=/usr/bin/unshare -m in-sid setpriv --reuid $ID --clear-groups env HOME=/home/tester DISPLAY=:20 freerdp-shadow-cli /port:33891 /bind-address:127.0.0.1 /sam-file:/etc/topos-sam
Restart=on-failure
RestartSec=2
[Install]
WantedBy=multi-user.target
U
cat > /etc/systemd/system/topos-xrdp-h264.service <<'U'
[Unit]
After=topos-x11.service
[Service]
ExecStart=/usr/bin/unshare -m in-sid sh -c 'mkdir -p /run/xrdp; xrdp-sesman -n & exec xrdp -n'
[Install]
WantedBy=multi-user.target
U
systemctl daemon-reload
systemctl enable -q topos-shadow topos-xrdp-h264
systemctl restart topos-shadow topos-xrdp-h264
echo 준비됐습니다.
