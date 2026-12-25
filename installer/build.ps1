# SPDX-License-Identifier: MIT OR Apache-2.0
# 앱을 빌드하고 Windows 설치 프로그램을 만듭니다. PowerShell 7과 Inno Setup 6.7이 필요합니다.
# 결과는 cargo target 폴더의 installer에 있습니다.
param([string]$Iscc = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe")
$ErrorActionPreference = 'Stop'
if (-not (Test-Path $Iscc)) { throw "Inno Setup을 찾지 못했습니다: $Iscc" }
Set-Location (Split-Path $PSScriptRoot)

$meta = cargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json
if ($LASTEXITCODE -ne 0) { throw 'cargo metadata가 실패했습니다.' }
$version = ($meta.packages | Where-Object name -eq 'topos-ui-gpui').version
if ($env:GITHUB_REF_TYPE -eq 'tag' -and $env:GITHUB_REF_NAME -ne "v$version") {
    throw "태그($env:GITHUB_REF_NAME)와 Cargo.toml의 버전($version)이 다릅니다."
}

cargo build --release --locked
if ($LASTEXITCODE -ne 0) { throw '빌드가 실패했습니다.' }
$exe = Join-Path $meta.target_directory 'release/topos-weaver-gpui.exe'

$out = Join-Path $meta.target_directory 'installer'
if (Test-Path $out) { Remove-Item "$out/*-setup.exe", "$out/SHA256SUMS.txt" -ErrorAction Ignore }
New-Item -ItemType Directory -Force $out | Out-Null
$notices = Join-Path $out 'THIRD-PARTY-NOTICES.txt'
& "$PSScriptRoot/notices.ps1" -Out $notices

& $Iscc /Qp "/DAppVersion=$version" "/DSourceExe=$exe" "/DNotices=$notices" "/DOutputDir=$out" "$PSScriptRoot/topos-weaver.iss"
if ($LASTEXITCODE -ne 0) { throw '설치 프로그램을 만들지 못했습니다.' }

$setup = Get-Item "$out/ToposWeaver-$version-windows-x64-setup.exe"
$hash = (Get-FileHash $setup -Algorithm SHA256).Hash.ToLower()
# sha256sum -c로도 확인할 수 있게 줄바꿈을 LF로 씁니다.
"$hash  $($setup.Name)`n" | Set-Content "$out/SHA256SUMS.txt" -NoNewline
"$($setup.FullName) ($([math]::Round($setup.Length / 1MB, 1))MB)"
