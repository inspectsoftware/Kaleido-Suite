<#
.SYNOPSIS
  Makes a release of Kaleido Suite: sets the version, runs the tests, builds the exe with
  the build machine's folders left out of it, writes
  installer\third-party\THIRD_PARTY_NOTICES.txt, compiles the installer into
  %USERPROFILE%\Downloads\, starts the built app once, hidden, to see that it runs, and
  commits.

.DESCRIPTION
  It refuses to start, and refuses to commit, while kaleido-engine comes from anywhere
  but its pinned git source: Cargo.lock must hold a
  git+https://github.com/inspectsoftware/Kaleido source for it, and no cargo config may
  patch it (.cargo/engine-local.toml is for development only).

  It needs ISCC.exe from Inno Setup 6, on PATH or in an Inno Setup 6 folder under
  Program Files or %LOCALAPPDATA%\Programs, and gh for -Publish. It stops at the first
  step that fails, before anything is committed.

.EXAMPLE
  tools\release.ps1 0.2.0 "feat: titles that roll" "What changed, in a sentence or two."

.EXAMPLE
  tools\release.ps1 0.2.0 "feat: ..." "..." -Hardware
  Also runs the export test that needs a hardware encoder.

.EXAMPLE
  tools\release.ps1 0.2.0 "feat: ..." "..." -Publish
  Then pushes main and makes GitHub release v0.2.0 of inspectsoftware/Kaleido-Suite with
  the installer.
#>
param(
    [Parameter(Mandatory)][string]$Version,
    [Parameter(Mandatory)][string]$Message,
    [string]$Body = "",
    [switch]$Hardware,
    [switch]$Publish
)
$root = Split-Path $PSScriptRoot
Set-Location $root
$utf8 = New-Object System.Text.UTF8Encoding($false)
$engineSource = 'git+https://github.com/inspectsoftware/Kaleido?'

function Find-Iscc {
    $onPath = Get-Command ISCC.exe -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($onPath) { return $onPath.Source }
    $perUser = if ($env:LOCALAPPDATA) { "$env:LOCALAPPDATA\Programs" }
    $folders = @(${env:ProgramFiles(x86)}, $env:ProgramFiles, $perUser) | Where-Object { $_ }
    foreach ($folder in $folders) {
        $iscc = [IO.Path]::Combine($folder, "Inno Setup 6", "ISCC.exe")
        if (Test-Path -LiteralPath $iscc) { return $iscc }
    }
    throw "ISCC.exe from Inno Setup 6 was not found on PATH or in an Inno Setup 6 folder under Program Files (x86), Program Files or %LOCALAPPDATA%\Programs. Install Inno Setup 6 or put ISCC.exe on PATH."
}

function ConvertTo-TomlString([string]$text) {
    '"' + $text.Replace('\', '\\').Replace('"', '\"') + '"'
}

function Assert-EngineFromGit {
    $meta = cargo metadata --format-version 1 | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw "cargo metadata failed" }
    $engine = @($meta.packages | Where-Object { $_.name -eq 'kaleido-engine' })
    if ($engine.Count -ne 1) { throw "cargo resolves $($engine.Count) kaleido-engine packages, not one" }
    if (-not $engine[0].source -or -not $engine[0].source.StartsWith($engineSource)) {
        throw "cargo takes kaleido-engine from $($engine[0].manifest_path), not from its pinned git source: a cargo config patches it. Release without .cargo/engine-local.toml."
    }
    $lock = [IO.File]::ReadAllText("$root\Cargo.lock", $utf8)
    $entry = [regex]::Match($lock, '(?ms)^\[\[package\]\]\r?\nname = "kaleido-engine"\r?\n.*?(?=^\[\[package\]\]|\z)')
    if (-not $entry.Success) { throw "Cargo.lock has no kaleido-engine entry" }
    $pinned = '(?m)^source = "' + [regex]::Escape($engineSource) + '(rev=[0-9a-f]{40}|tag=v[^#"]+)#[0-9a-f]{40}"'
    if ($entry.Value -notmatch $pinned) {
        throw "Cargo.lock's kaleido-engine entry is not the pinned git source (a full rev or a v tag of $($engineSource.TrimEnd('?'))). It was rewritten by the engine-local.toml patch: run a cargo build without it, and check the dependency in crates\*\Cargo.toml."
    }
}

Assert-EngineFromGit
"ok: kaleido-engine comes from its pinned git source"

$iscc = Find-Iscc
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE ".cargo" }
$remaps = @("$env:USERPROFILE=~", "$cargoHome=cargo", "$root=kaleido-suite") | ForEach-Object { ConvertTo-TomlString "--remap-path-prefix=$_" }
$remapConfig = Join-Path $env:TEMP "kaleido-suite-release-remap.toml"
[IO.File]::WriteAllText($remapConfig, "[target.x86_64-pc-windows-msvc]`nrustflags = [$($remaps -join ', ')]`n", $utf8)

function Step($name, [scriptblock]$run) {
    $lines = & $run 2>&1 | ForEach-Object { "$_" }
    if ($LASTEXITCODE -ne 0) {
        $lines | Where-Object { $_ -match "FAILED|panicked|error|left:|right:|assert|should|slow|dipped" } | Select-Object -First 30 | ForEach-Object { Write-Host $_ }
        throw "$name failed"
    }
    "ok: $name"
    $lines
}

$toml = "$root\Cargo.toml"
$text = [IO.File]::ReadAllText($toml, $utf8)
[IO.File]::WriteAllText($toml, [regex]::Replace($text, '(?m)^version = "[^"]+"', "version = `"$Version`""), $utf8)

Step "FFmpeg" { powershell -NoProfile -ExecutionPolicy Bypass -File "$PSScriptRoot\fetch-ffmpeg.ps1" } | Where-Object { $_ -match '^ok:' }
Step "whisper.cpp" { powershell -NoProfile -ExecutionPolicy Bypass -File "$PSScriptRoot\fetch-whisper.ps1" } | Where-Object { $_ -match '^ok:' }
Step "ONNX Runtime" { powershell -NoProfile -ExecutionPolicy Bypass -File "$PSScriptRoot\fetch-onnxruntime.ps1" } | Where-Object { $_ -match '^ok:' }
Step "tests" { cargo test --workspace } | Where-Object { $_ -match '^ok:|test result: ok\. [1-9]' }
if ($Hardware) {
    Step "hardware tests" { cargo test -p kaleido-suite-media -- --ignored --test-threads=1 } | Where-Object { $_ -match '^ok:|test result' }
}
Step "release build" { cargo build --release -p kaleido-suite --config $remapConfig } | Where-Object { $_ -match '^ok:' }
Step "third-party notices" { powershell -NoProfile -ExecutionPolicy Bypass -File "$PSScriptRoot\third-party-notices.ps1" } | Where-Object { $_ -match '^ok:' }
$downloads = Join-Path $env:USERPROFILE "Downloads"
Step "installer" { & $iscc /Q "/O$downloads" installer\kaleido-suite.iss } | Where-Object { $_ -match '^ok:' }

Add-Type -Namespace KaleidoSuite -Name Native -MemberDefinition '[DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern System.IntPtr FindWindowW(string cls, string title); [DllImport("user32.dll")] public static extern bool PostMessageW(System.IntPtr h, uint m, System.IntPtr w, System.IntPtr l);'
$env:KALEIDO_SUITE_DATA = Join-Path $env:TEMP "kaleido-suite-release-check"
$app = Start-Process -FilePath "$root\target\release\kaleido-suite.exe" -ArgumentList "--hidden" -PassThru
Start-Sleep -Seconds 6
$hostWindow = [KaleidoSuite.Native]::FindWindowW("KaleidoSuiteHostTest", "Kaleido Suite host")
if ($app.HasExited -or $hostWindow -eq [IntPtr]::Zero) { $env:KALEIDO_SUITE_DATA = $null; throw "the built app did not stay up" }
[KaleidoSuite.Native]::PostMessageW($hostWindow, 0x8003, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
if (-not $app.WaitForExit(10000)) { Stop-Process -Id $app.Id -Force; $env:KALEIDO_SUITE_DATA = $null; throw "the built app did not quit when asked" }
$env:KALEIDO_SUITE_DATA = $null
"ok: the built app starts and quits"

Assert-EngineFromGit
$notes = if ($Body) { "$Message`n`n$Body" } else { $Message }
$notesFile = Join-Path $env:TEMP "kaleido-suite-release-notes.txt"
[IO.File]::WriteAllText($notesFile, $notes, $utf8)
git add -A
git -c core.safecrlf=false commit -q -F $notesFile 2>$null
"committed " + (git log --oneline -1)
$setup = "$downloads\KaleidoSuite-$Version-setup.exe"
Get-Item $setup | ForEach-Object { "installer: $($_.FullName) ($([Math]::Round($_.Length / 1MB, 1)) MB)" }
if ($Publish) {
    Step "git push" { git push origin main } | Where-Object { $_ -match '^ok:' }
    Step "github release" { gh release create "v$Version" $setup --repo inspectsoftware/Kaleido-Suite --title "Kaleido Suite v$Version" --notes-file $notesFile } | Where-Object { $_ -match '^ok:' }
}
