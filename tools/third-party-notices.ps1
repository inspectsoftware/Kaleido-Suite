<#
.SYNOPSIS
  Writes installer\third-party\THIRD_PARTY_NOTICES.txt: every Rust crate compiled into
  KaleidoSuite.exe on Windows, with its licence and the licence files it ships. Identical
  licence texts are written once and referred to after that. kaleido-engine is left out:
  it is Kaleido's own engine, under the same MIT licence as Kaleido Suite.

.DESCRIPTION
  tools\release.ps1 runs it before it builds the installer, and the installer puts the
  file next to KaleidoSuite.exe. Run it yourself after a dependency changes. Needs only
  cargo, and works offline once the crates are downloaded. Runs in Windows PowerShell 5.1
  and PowerShell 7.

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File tools\third-party-notices.ps1
#>
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    $lines = cargo tree -p kaleido-suite -e normal,no-proc-macro --target x86_64-pc-windows-msvc --prefix none -f '{p}'
    if ($LASTEXITCODE -ne 0) { throw 'cargo tree failed' }
    $meta = cargo metadata --format-version 1 | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw 'cargo metadata failed' }
} finally {
    Pop-Location
}
$wanted = $lines | ForEach-Object {
    if ($_ -match '^(\S+) v(\S+)') { "$($Matches[1]) $($Matches[2])" }
} | Sort-Object -Unique
$firstParty = @('kaleido-engine')
$byKey = @{}
foreach ($p in $meta.packages) {
    if ($p.source -and $firstParty -notcontains $p.name) { $byKey["$($p.name) $($p.version)"] = $p }
}
$extraFolders = @{
    'epaint_default_fonts' = 'fonts'
}

$out = New-Object System.Text.StringBuilder
[void]$out.AppendLine('Third-party software in Kaleido Suite')
[void]$out.AppendLine('=====================================')
[void]$out.AppendLine('')
[void]$out.AppendLine('Each Rust crate below is compiled into KaleidoSuite.exe. Its licence is as')
[void]$out.AppendLine('its author declared it; the licence files it ships follow. A text already')
[void]$out.AppendLine('given above is named instead of repeated. epaint_default_fonts holds the')
[void]$out.AppendLine('fonts egui draws with by default; the licences of those fonts follow its')
[void]$out.AppendLine('entry. kaleido-engine, from the Kaleido repository, is under the same MIT')
[void]$out.AppendLine('licence as Kaleido Suite and is not listed.')
[void]$out.AppendLine('')
$seen = @{}
$std = @{}
$count = 0
foreach ($key in $wanted) {
    $p = $byKey[$key]
    if (-not $p) { continue }
    $count++
    $license = if ($p.license) { $p.license } elseif ($p.license_file) { "see $($p.license_file)" } else { 'not declared' }
    [void]$out.AppendLine(('-' * 78))
    [void]$out.AppendLine("$($p.name) $($p.version)  ($license)")
    if ($p.repository) { [void]$out.AppendLine($p.repository) }
    $dir = Split-Path -Parent $p.manifest_path
    $files = @(Get-ChildItem -LiteralPath $dir -File | Where-Object { $_.Name -match '^(LICEN[CS]E|COPYING|NOTICE|UNLICENSE)' } | Sort-Object Name)
    if (-not $files) {
        [void]$out.AppendLine('')
        [void]$out.AppendLine("@@STD@@$license@@")
    }
    $folder = $extraFolders[$p.name]
    if ($folder) {
        $files += @(Get-ChildItem -LiteralPath (Join-Path $dir $folder) -File -Filter '*.txt' | Sort-Object Name)
    }
    foreach ($f in $files) {
        $name = if ($f.DirectoryName -eq $dir) { $f.Name } else { "$folder/$($f.Name)" }
        $text = (Get-Content -LiteralPath $f.FullName -Raw -Encoding utf8).Trim()
        $sha = [System.BitConverter]::ToString(
            [System.Security.Cryptography.SHA256]::Create().ComputeHash([System.Text.Encoding]::UTF8.GetBytes($text))
        )
        [void]$out.AppendLine('')
        if ($seen.ContainsKey($sha)) {
            [void]$out.AppendLine("${name}: the same text as $($seen[$sha]).")
        } else {
            $seen[$sha] = "$name of $($p.name) $($p.version)"
            [void]$out.AppendLine("${name}:")
            [void]$out.AppendLine($text)
        }
        $kind = switch -Regex ($f.Name) {
            '^LICEN[CS]E.*APACHE' { 'Apache-2.0' } '^LICEN[CS]E.*MIT' { 'MIT' } '^LICEN[CS]E.*ZLIB' { 'Zlib' } '^LICEN[CS]E.*BSD' { 'BSD-3-Clause' }
            '^UNLICENSE' { 'Unlicense' } '^LICEN[CS]E.*UNICODE' { 'Unicode-3.0' } default { $null }
        }
        if ($kind -and -not $std.ContainsKey($kind)) { $std[$kind] = $seen[$sha] }
    }
    [void]$out.AppendLine('')
}
$text = [regex]::Replace($out.ToString(), '@@STD@@(.*?)@@', {
    param($m)
    $refs = @()
    foreach ($id in 'Apache-2.0', 'MIT', 'Zlib', 'BSD-3-Clause', 'Unlicense', 'Unicode-3.0') {
        if ($m.Groups[1].Value -match [regex]::Escape($id) -and $std.ContainsKey($id)) { $refs += "$id as in $($std[$id])" }
    }
    if ($refs) { "The package ships no licence file. Its licence text: $($refs -join '; ')." }
    elseif ($m.Groups[1].Value -match 'BSL-1\.0') {
        'The package ships no licence file. The Boost Software License 1.0 asks for no notice in machine-executable code; its text is at https://www.boost.org/LICENSE_1_0.txt.'
    }
    else { 'The package ships no licence file; see its repository.' }
})
$ffmpeg = Join-Path $root 'third_party\ffmpeg'
if (Test-Path (Join-Path $ffmpeg 'LICENSE.txt')) {
    $source = (Get-Content (Join-Path $ffmpeg 'SOURCE.txt') -ErrorAction SilentlyContinue | Select-Object -First 1)
    $commit = if ($source -match '-g([0-9a-f]+)-') { $Matches[1] } else { 'master' }
    $text += "`n== FFmpeg (in the ffmpeg folder) ==`n"
    $text += "FFmpeg $source, an LGPL build made by https://github.com/BtbN/FFmpeg-Builds, runs as separate programs and libraries.`n"
    $text += "Its source is at https://github.com/FFmpeg/FFmpeg/commit/$commit and https://ffmpeg.org; it is licensed under the GNU Lesser General Public License version 3 or later:`n`n"
    $text += [IO.File]::ReadAllText((Join-Path $ffmpeg 'LICENSE.txt'))
}
if (Test-Path (Join-Path $root 'third_party\whisper\Release\whisper-cli.exe')) {
    $text += "`n== whisper.cpp (in the whisper folder) ==`n"
    $text += "whisper.cpp release b5907 (https://github.com/ggml-org/whisper.cpp), with ggml, runs as a separate program. Its speech models are downloaded on first use from https://huggingface.co/ggerganov/whisper.cpp and are OpenAI's Whisper weights, MIT licensed.`n`n"
    $text += "MIT License`n`nCopyright (c) 2023-2024 The ggml authors`n`nPermission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the `"Software`"), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the following conditions:`n`nThe above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software.`n`nTHE SOFTWARE IS PROVIDED `"AS IS`", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.`n"
}
$ort = Join-Path $root 'third_party\onnxruntime'
if (Test-Path (Join-Path $ort 'LICENSE')) {
    $text += "`n== ONNX Runtime (in the onnxruntime folder) ==`n"
    $text += "Microsoft.ML.OnnxRuntime 1.32.0 (https://www.nuget.org/packages/Microsoft.ML.OnnxRuntime), MIT licensed; the notices of what it contains are in onnxruntime\ThirdPartyNotices.txt. The background-removal model it runs, MODNet (https://github.com/ZHKKKe/MODNet, in the ONNX form at https://huggingface.co/Xenova/modnet), is downloaded on first use and is licensed under the Apache License 2.0.`n`n"
    $text += [IO.File]::ReadAllText((Join-Path $ort 'LICENSE'))
}
$dest = Join-Path $root 'installer\third-party\THIRD_PARTY_NOTICES.txt'
New-Item -ItemType Directory -Force (Split-Path -Parent $dest) | Out-Null
[System.IO.File]::WriteAllText($dest, $text.Replace("`r`n", "`n"), (New-Object System.Text.UTF8Encoding $false))
Write-Host "wrote $dest ($count crates, $($seen.Count) distinct licence texts)"
