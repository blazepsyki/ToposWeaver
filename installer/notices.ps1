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
    if (-not $files) {
        $authors = ($p.authors -replace '\s*<.*$') -join ', '
        $missing += "$name | $license | $(if ($authors) { "만든 사람: $authors" } else { "저장소: $($p.repository ?? $source)" })"
    }
    foreach ($file in $files) {
        $text = [IO.File]::ReadAllText($file.FullName).Replace("`r`n", "`n").Trim()
        if (-not $text) { continue }
        if (-not $texts.Contains($text)) { $texts[$text] = [Collections.Generic.List[string]]::new() }
        $texts[$text].Add("$name ($([IO.Path]::GetRelativePath($root, $file.FullName)))")
    }
}

# Apache-2.0과 MIT는 본문을 한 번만 싣고, 라이브러리마다 다른 부분(저작권 표시 등)은 모두 남깁니다.
# 다른 라이선스가 함께 든 파일은 본문만 빼고 나머지를 그대로 싣습니다. 본문이 표준과 다르면 줄이지 않습니다.
function Get-Pattern([string]$text) {
    # 띄어쓰기와 줄바꿈, 주소를 적는 방법, 따옴표의 모양, 항목 번호 (a)~(d)와 마지막 마침표가 있는지는 무시합니다.
    $words = foreach ($word in $text.Trim() -split '\s+') {
        $word = [regex]::Escape($word) -replace '^http:(.*/licenses/)$', 'https?:$1(LICENSE-2\.0)?' -replace '"', '["''\u201c\u201d]'
        if ($word -match '^\\\([a-d]\\?\)$') { "($word\s+)?" } else { "$word\s+" }
    }
    (-join $words) -replace '(\\\.)?\\s\+$', '\.?'
}
$apache = [IO.File]::ReadAllText("$PWD/LICENSE-APACHE").Replace("`r`n", "`n")
$apache = $apache.Substring(0, $apache.IndexOf('END OF TERMS AND CONDITIONS')).Trim("`n").TrimEnd()
$mit = [IO.File]::ReadAllText("$PWD/LICENSE-MIT").Replace("`r`n", "`n")
$mit = $mit.Substring($mit.IndexOf('Permission is hereby granted')).Trim()
$common = @(
    @{ Name = 'Apache License 2.0'; Text = $apache; Body = (Get-Pattern $apache) + '(\s+END\s+OF\s+TERMS\s+AND\s+CONDITIONS)?'
        # 원문 끝에 붙는 사용 방법과, 이름을 채우지 않은 예시입니다.
        Usage = '(?s)APPENDIX:\s+How\s+to\s+apply.{0,900}?third-party\s+archives\.\s+Copyright\s+[\[{]yyyy[\]}]\s+[\[{]name\s+of\s+copyright\s+owner[\]}]\s+Licensed\s+under\s+the.{0,700}?limitations\s+under\s+the\s+License\.'
        Drop = '(?s)APPENDIX:\s+How\s+to\s+apply.{0,900}?third-party\s+archives\.',
        '(?s)Licensed\s+under\s+the\s+Apache\s+License,\s+Version\s+2\.0.{0,700}?limitations\s+under\s+the\s+License\.',
        'Copyright\s+[\[{]yyyy[\]}]\s+[\[{]name\s+of\s+copyright\s+owner[\]}]' }
    @{ Name = 'MIT License'; Text = $mit; Body = Get-Pattern $mit; Drop = , '(?im)^[ \t#]*(The\s+)?MIT\s+License(\s+\(MIT\))?[ \t]*$' }
)
foreach ($c in $common) { $c.Users = [ordered]@{} }
foreach ($text in @($texts.Keys)) {
    foreach ($c in $common) {
        $body = [regex]::Match($text, $c.Body)
        if (-not $body.Success) { continue }
        $rest = $text.Remove($body.Index, $body.Length)
        foreach ($drop in $c.Drop) { $rest = $rest -replace $drop }
        $rest = @($rest -split "`n" | ForEach-Object Trim | Where-Object { $_ }) -join "`n"
        if ($rest.Length -gt 600) { continue }
        if (-not $c.Users.Contains($rest)) { $c.Users[$rest] = [Collections.Generic.List[string]]::new() }
        $c.Users[$rest].AddRange($texts[$text])
        $texts.Remove($text)
        break
    }
}
$shared = [ordered]@{}
foreach ($text in $texts.Keys) {
    $short = $text
    foreach ($c in $common) {
        $short = $short -replace "[ \t]*$($c.Body)", "[$($c.Name)의 본문은 위에 있습니다.]"
        if ($c.Usage) { $short = $short -replace $c.Usage }
    }
    $short = $short.Trim()
    if (-not $shared.Contains($short)) { $shared[$short] = [Collections.Generic.List[string]]::new() }
    $shared[$short].AddRange($texts[$text])
}
$texts = $shared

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
foreach ($c in $common) {
    [void]$all.AppendLine().AppendLine($line).AppendLine("$($c.Name): 다음 라이브러리에 적용합니다. 들여 쓴 줄은 그 라이브러리의 저작권 표시입니다.").AppendLine($line)
    foreach ($rest in $c.Users.Keys) {
        # 라이브러리의 맨 위 폴더에 있는 파일이면 이름만 적습니다.
        $users = $c.Users[$rest] | ForEach-Object { $_ -replace ' \([^\\/]+\)$' } | Sort-Object -Unique
        [void]$all.AppendLine($users -join ', ')
        if ($rest) { [void]$all.AppendLine(($rest -replace '(?m)^', '    ')) }
    }
    [void]$all.AppendLine().AppendLine($c.Text)
}
foreach ($text in $texts.Keys) {
    [void]$all.AppendLine().AppendLine($line)
    foreach ($user in $texts[$text]) { [void]$all.AppendLine($user) }
    [void]$all.AppendLine($line).AppendLine($text)
}
[IO.File]::WriteAllText($Out, $all.ToString().Replace("`r`n", "`n").Replace("`n", "`r`n"), [Text.UTF8Encoding]::new($true))
"라이브러리 $(@($packages).Count)개의 고지를 모았습니다. 라이선스 파일이 없는 것은 $($missing.Count)개입니다: $Out"
