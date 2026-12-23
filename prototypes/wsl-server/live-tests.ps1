# 제품의 연결 코드로 실제 SSH, xrdp, TigerVNC 서버와 NLA 시험 서버에 접속합니다(창 없음).
# 실행: pwsh -File live-tests.ps1 -Bin <시제품 실행 파일 폴더>
param([string]$Bin = 'R:\cargo-target\ToposWeaver-proto\release', [string]$Filter = 'live_tests')
$ErrorActionPreference = 'Stop'
$env:WSL_UTF8 = 1
$d = 'topos-rdp-test'
& "$PSScriptRoot\check.ps1" -SetupOnly
$hold = Start-Process wsl -ArgumentList "-d $d -u root -- sleep infinity" -PassThru -WindowStyle Hidden
try {
    $env:TOPOS_TEST_PASSWORD = (wsl -d $d -u root -- cat /root/password).Trim()
    $a = "--size 1280x720 --rdp-port 33990 --vnc-port 35990 --nla tester:$env:TOPOS_TEST_PASSWORD"
    $server = Start-Process "$Bin\topos-proto-testserver.exe" -ArgumentList $a -PassThru -WindowStyle Hidden
    foreach ($port in 33822, 33890, 35920, 33990) {
        for ($i = 0; -not (Test-Connection 127.0.0.1 -TcpPort $port -TimeoutSeconds 1 -Quiet); $i++) {
            if ($i -ge 20) { throw "$port 포트에 연결되지 않습니다." }
            Start-Sleep -Milliseconds 500
        }
    }
    cargo test --locked --manifest-path "$PSScriptRoot\..\..\Cargo.toml" -p topos-protocols $Filter -- --ignored --test-threads=1
    $code = $LASTEXITCODE
}
finally {
    foreach ($p in $server, $hold) { if ($p -and -not $p.HasExited) { Stop-Process -Id $p.Id } }
    wsl --terminate $d | Out-Null
}
exit $code
