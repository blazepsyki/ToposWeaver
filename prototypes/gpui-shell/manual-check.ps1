# 실제 키보드로 확인하는 수동 시험. 시험 서버와 시제품을 띄우고, 서버가 받은 키를 원격 화면 왼쪽 아래와 이 창에 보여 줍니다.
# 실행: pwsh -File manual-check.ps1        (시제품 창을 닫으면 시험 서버도 함께 끝납니다)
param([string]$Bin = 'R:\cargo-target\ToposWeaver-proto\release', [string]$Size = '1920x1080', [string]$Layout)
$ErrorActionPreference = 'Stop'
$log = Join-Path ([IO.Path]::GetTempPath()) 'topos-proto-keys.jsonl'
Set-Content $log '' -Encoding utf8
$server = Start-Process "$Bin\topos-proto-testserver.exe" -PassThru -WindowStyle Hidden `
    -ArgumentList "--size $Size --rdp-port 33950 --vnc-port 35950 --log `"$log`""
try {
    Start-Sleep 1
    $env:RUST_LOG = 'warn'
    $uiArgs = "--size $Size --rdp-port 33950 --vnc-port 35950 --key-log `"$log`""
    if ($Layout) { $uiArgs += " --layout `"$Layout`"" }
    $ui = Start-Process "$Bin\topos-proto-ui.exe" -PassThru -ArgumentList $uiArgs
    $names = @{ '0x72' = '한/영'; '0x71' = '한자'; '0x38+' = '오른쪽 Alt(한/영)'; '0x1d+' = '오른쪽 Ctrl(한자)'; '0xff31' = '한/영'; '0xff34' = '한자' }
    Write-Host '원격 화면을 클릭한 뒤 한/영, 한자, 일반 키를 눌러 보십시오. 서버가 받은 키가 원격 화면 왼쪽 아래와 이 창에 나옵니다.'
    $seen = 0
    while (-not $ui.HasExited) {
        $lines = @(Get-Content $log -Encoding utf8)
        for (; $seen -lt $lines.Count; $seen++) {
            if ($lines[$seen] -notmatch '"ev":"key"') { continue }
            $e = $lines[$seen] | ConvertFrom-Json
            $k = $e.code + $(if ($e.ext) { '+' })
            '{0}  {1,-8} {2}  {3}' -f $e.proto, $k, $(if ($e.down) { '누름' } else { '뗌  ' }), $names[$k]
        }
        Start-Sleep -Milliseconds 100
    }
}
finally {
    if (-not $server.HasExited) { Stop-Process -Id $server.Id }
}
