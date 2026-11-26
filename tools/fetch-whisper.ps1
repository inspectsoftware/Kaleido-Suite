<#
.SYNOPSIS
  Puts whisper.cpp's Windows command-line tools (release b5907, CPU, MIT licence) in
  third_party\whisper, and with -Model the tiny speech model the tests use.

.DESCRIPTION
  Kaleido Suite runs whisper-cli.exe from that folder (or from a whisper folder beside
  its own exe once installed) to make captions from speech. The app downloads the
  speech model it uses on first use; the tests use the small one fetched here. Does
  nothing for a part that is already there.
#>
param([switch]$Model)
$root = Split-Path $PSScriptRoot
$target = Join-Path $root "third_party\whisper"
if (-not (Get-ChildItem $target -Recurse -Filter "whisper-cli.exe" -ErrorAction SilentlyContinue)) {
    $zip = Join-Path $env:TEMP "whisper-bin-x64.zip"
    Invoke-WebRequest -Uri "https://github.com/ggml-org/whisper.cpp/releases/download/b5907/whisper-bin-x64.zip" -OutFile $zip -UseBasicParsing
    if (Test-Path $target) { Remove-Item -Recurse -Force $target }
    Expand-Archive -Path $zip -DestinationPath $target
    $hash = (Get-FileHash $zip -Algorithm SHA256).Hash
    [IO.File]::WriteAllText((Join-Path $target "SOURCE.txt"), "whisper.cpp b5907 whisper-bin-x64.zip`nhttps://github.com/ggml-org/whisper.cpp/releases/tag/b5907`nSHA-256 $hash`n")
    Remove-Item $zip
}
if ($Model) {
    $models = Join-Path $target "models"
    New-Item -ItemType Directory -Force $models | Out-Null
    $file = Join-Path $models "ggml-tiny.bin"
    if (-not (Test-Path $file)) {
        Invoke-WebRequest -Uri "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-tiny.bin" -OutFile $file -UseBasicParsing
    }
}
"ok: whisper.cpp in $target"
