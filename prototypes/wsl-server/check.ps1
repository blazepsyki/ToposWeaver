# WSL의 실제 xrdp, TigerVNC 서버에 시제품으로 연결합니다. 배포판이 없으면 만듭니다.
# 실행: pwsh -File check.ps1            지우기: wsl --unregister topos-rdp-test
param([string]$Bin = 'R:\cargo-target\ToposWeaver-proto\release', [string]$Location, [switch]$SetupOnly, [string[]]$UiArgs = @())
$ErrorActionPreference = 'Stop'
$env:WSL_UTF8 = 1
$d = 'topos-rdp-test'
if ((wsl -l -q) -notcontains $d) {
    $loc = if ($Location) { '--location', $Location } else { @() }
    wsl --install Ubuntu-26.04 --name $d @loc --no-launch
    if ($LASTEXITCODE) { throw '배포판을 만들지 못했습니다.' }
    wsl -d $d -u root --cd $PSScriptRoot -- bash ./setup.sh
    if ($LASTEXITCODE) { throw '서버를 구성하지 못했습니다.' }
}
if ($SetupOnly) { return }
# 쓰는 동안 배포판이 꺼지지 않게 붙잡아 둡니다.
$hold = Start-Process wsl -ArgumentList "-d $d -u root -- sleep infinity" -PassThru -WindowStyle Hidden
try {
    $pw = (wsl -d $d -u root -- cat /root/password).Trim()
    foreach ($port in 33890, 35920) {
        for ($i = 0; -not (Test-Connection 127.0.0.1 -TcpPort $port -TimeoutSeconds 1 -Quiet); $i++) {
            if ($i -ge 20) { throw "$port 포트에 연결되지 않습니다." }
            Start-Sleep -Milliseconds 500
        }
    }
    $env:TOPOS_RDP_PASSWORD = $env:TOPOS_VNC_PASSWORD = $pw
    $a = @('--rdp', '127.0.0.1:33890:tester', '--vnc', '127.0.0.1:35920', '--size', '1280x720') + $UiArgs
    Start-Process "$Bin\topos-proto-ui.exe" -ArgumentList $a -Wait
}
finally {
    if (-not $hold.HasExited) { Stop-Process -Id $hold.Id }
    wsl --terminate $d | Out-Null
}
