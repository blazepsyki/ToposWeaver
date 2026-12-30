# SPDX-License-Identifier: MIT OR Apache-2.0
# 실행 파일에 들어가는 라이브러리의 라이선스 고지를 한 파일로 모읍니다.
param([Parameter(Mandatory)][string]$Out)
$ErrorActionPreference = 'Stop'
$target = 'x86_64-pc-windows-msvc'
Set-Location (Split-Path $PSScriptRoot)
# cargo는 UTF-8로 출력합니다. 정하지 않으면 Windows의 언어에 따라 만든 사람의 이름이 깨집니다.
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)

$meta = cargo metadata --locked --format-version 1 --filter-platform $target | ConvertFrom-Json
if ($LASTEXITCODE -ne 0) { throw 'cargo metadata가 실패했습니다.' }
$tree = cargo --color never tree --locked -p topos-ui-gpui -e normal --target $target --prefix none -f '{p}'
if ($LASTEXITCODE -ne 0) { throw 'cargo tree가 실패했습니다.' }
$used = [Collections.Generic.HashSet[string]]::new()
foreach ($line in $tree) {
    if ($line -match '^(\S+) v(\S+)') { [void]$used.Add("$($Matches[1]) $($Matches[2])") }
}
$own = @($meta.workspace_members)
$packages = $meta.packages | Where-Object { $own -notcontains $_.id -and $used.Contains("$($_.name) $($_.version)") } |
    Sort-Object name, version

$list = [Text.StringBuilder]::new()
$texts = [ordered]@{}
$missing = @()
foreach ($p in $packages) {
    $name = "$($p.name) $($p.version)"
    $license = if ($p.license) { $p.license } else { "파일 $($p.license_file)" }
    # source가 없는 것은 저장소에 넣어 고친 사본(vendor)입니다.
    $source = if ($p.source) { "https://crates.io/crates/$($p.name)/$($p.version)" } else { "https://github.com/blazepsyki/ToposWeaver/tree/master/vendor/$($p.name)" }
    [void]$list.AppendLine("$name | $license | $source")
    $root = Split-Path $p.manifest_path
    $files = Get-ChildItem -LiteralPath $root -Recurse -Depth 3 -File |
        Where-Object { $_.Name -match '^(LICEN[SC]E|COPYING|COPYRIGHT|NOTICE|UNLICENSE)([-_.].*)?$' -and $_.Extension -notin '.rs', '.toml', '.json', '.py', '.svg' } |
        Sort-Object FullName
    if (-not $files) { $missing += "$name | $license | 만든 사람: $(($p.authors -replace '\s*<.*$') -join ', ')" }
    foreach ($file in $files) {
        $text = [IO.File]::ReadAllText($file.FullName).Replace("`r`n", "`n").Trim()
        if (-not $text) { continue }
        if (-not $texts.Contains($text)) { $texts[$text] = [Collections.Generic.List[string]]::new() }
        $texts[$text].Add("$name ($([IO.Path]::GetRelativePath($root, $file.FullName)))")
    }
}

$line = '=' * 80
$all = [Text.StringBuilder]::new()
[void]$all.AppendLine('ToposWeaver에 들어 있는 라이브러리의 라이선스 고지입니다.')
[void]$all.AppendLine('각 줄은 이름과 버전, 라이선스, 소스를 받을 수 있는 주소입니다. MPL-2.0 라이브러리는 수정하지 않았습니다.')
[void]$all.AppendLine().Append($list)
if ($missing) {
    [void]$all.AppendLine().AppendLine($line)
    [void]$all.AppendLine('다음은 라이선스 파일 없이 배포된 라이브러리입니다. MIT, Apache-2.0, MPL-2.0의 원문은 같은 폴더에 있습니다.')
    foreach ($m in $missing) { [void]$all.AppendLine($m) }
}
foreach ($text in $texts.Keys) {
    [void]$all.AppendLine().AppendLine($line)
    foreach ($user in $texts[$text]) { [void]$all.AppendLine($user) }
    [void]$all.AppendLine($line).AppendLine($text)
}
[IO.File]::WriteAllText($Out, $all.ToString().Replace("`r`n", "`n").Replace("`n", "`r`n"), [Text.UTF8Encoding]::new($true))
"라이브러리 $(@($packages).Count)개의 고지를 모았습니다. 라이선스 파일이 없는 것은 $($missing.Count)개입니다: $Out"
