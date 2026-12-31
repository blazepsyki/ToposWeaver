#!/bin/bash
# setup.sh 다음에 root로 실행합니다. RD Gateway인 rdpgw(Apache-2.0)를 127.0.0.1에 엽니다.
#   33443  OIDC 로그인. 시험용 OIDC 서버(33480)가 묻지 않고 tester로 로그인시킵니다.
#   33444  NTLM 로그인. 계정은 tester입니다.
# rdgw-file <서버:포트>는 브라우저처럼 로그인해 받은 .rdp 파일의 내용을 출력합니다.
set -e
[ "$WSL_DISTRO_NAME" = topos-rdp-test ] || { echo "topos-rdp-test 배포판에서만 실행합니다."; exit 1; }
cd "$(dirname "$0")"
D=/opt/rdpgw; S='/run/rdpgw/auth.sock'
export DEBIAN_FRONTEND=noninteractive
apt-get install -y -qq --no-install-recommends python3-cryptography curl >/tmp/apt.log 2>&1
systemctl stop topos-rdgw-oidc topos-rdgw-ntlm topos-rdgw-auth topos-rdgw-idp 2>/dev/null || true
[ -x $D/rdpgw ] || { python3 -I rdgw/fetch.py $D; ln -sf libpam.so.0.85.1 $D/libpam.so.0; chmod +x $D/rdpgw $D/rdpgw-auth $D/ld-musl-x86_64.so.1; }
install -m 644 rdgw/idp.py $D/idp.py
[ -f $D/key.pem ] || openssl req -x509 -newkey rsa:2048 -nodes -days 3650 -subj /CN=localhost -addext subjectAltName=DNS:localhost,IP:127.0.0.1 \
  -keyout $D/key.pem -out $D/cert.pem 2>/dev/null

# 이름은 게이트웨이가 찾습니다. Windows에서는 찾을 수 없는 이름입니다.
grep -q rdp.topos /etc/hosts || echo '127.0.0.1 rdp.topos' >> /etc/hosts
key(){ openssl rand -hex 16; }
config(){ cat <<C
Server:
  Authentication: [$1]
  GatewayAddress: localhost:$2
  Port: $2
  BindAddress: 127.0.0.1
  CertFile: $D/cert.pem
  KeyFile: $D/key.pem
  HostSelection: unsigned
  Hosts: ["127.0.0.1:33890", "rdp.topos:33890", "127.0.0.1:33891", "127.0.0.1:9"]
  SessionKey: $(key)
  SessionEncryptionKey: $(key)
  AuthSocket: $S
OpenId:
  ProviderUrl: http://127.0.0.1:33480
  ClientId: rdpgw
  ClientSecret: test
Security:
  PAATokenSigningKey: $(key)
Caps:
  TokenAuth: $3
C
}
umask 077
config openid 33443 true > $D/oidc.yaml
config ntlm 33444 false > $D/ntlm.yaml
printf 'Users:\n  - Username: tester\n    Password: "%s"\n' "$(cat /root/password)" > $D/users.yaml
umask 022

unit(){ printf '[Unit]\nAfter=%s\n[Service]\nWorkingDirectory=%s\nExecStartPre=/bin/sh -c "grep -q rdp.topos /etc/hosts || echo 127.0.0.1 rdp.topos >> /etc/hosts"\nExecStart=%s\nRestart=on-failure\nRestartSec=1\nRuntimeDirectory=%s\n[Install]\nWantedBy=multi-user.target\n' "$2" $D "$3" "$4" > /etc/systemd/system/topos-rdgw-$1.service; }
unit idp network.target "/usr/bin/python3 -I $D/idp.py" topos-idp
unit oidc topos-rdgw-idp.service "$D/rdpgw -c $D/oidc.yaml" topos-oidc
unit auth network.target "$D/ld-musl-x86_64.so.1 --library-path $D $D/rdpgw-auth -c $D/users.yaml -s $S" rdpgw
unit ntlm topos-rdgw-auth.service "$D/rdpgw -c $D/ntlm.yaml" topos-ntlm

cat > /usr/local/bin/rdgw-file <<'F'
#!/bin/sh
J=$(mktemp); trap 'rm -f "$J"' EXIT
curl -sSfkL -c "$J" -b "$J" "https://localhost:33443/connect?host=$1"
F
chmod +x /usr/local/bin/rdgw-file
systemctl daemon-reload
systemctl enable -q topos-rdgw-idp topos-rdgw-oidc topos-rdgw-auth topos-rdgw-ntlm
systemctl restart topos-rdgw-idp topos-rdgw-auth topos-rdgw-oidc topos-rdgw-ntlm
echo 준비됐습니다.
