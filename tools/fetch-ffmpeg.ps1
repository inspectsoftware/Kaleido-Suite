<#
.SYNOPSIS
  Puts FFmpeg's LGPL shared build (release 8.1, from the FFmpeg-Builds project on
  GitHub) in third_party\ffmpeg, for development, the tests and the installer.

.DESCRIPTION
  Kaleido Suite runs ffmpeg.exe and ffprobe.exe from that folder (or from an ffmpeg
  folder beside its own exe once installed) for the files Windows cannot read and for
  ProRes and DNxHR exports. Only LGPL builds are used, never a GPL one. Does nothing
  when the folder already holds ffmpeg.exe, unless -Force is given.
#>
param([switch]$Force)
$root = Split-Path $PSScriptRoot
$target = Join-Path $root "third_party\ffmpeg"
if ((Test-Path (Join-Path $target "bin\ffmpeg.exe")) -and -not $Force) {
    "ok: FFmpeg is already in $target"
    return
}
$release = Invoke-RestMethod -Uri "https://api.github.com/repos/BtbN/FFmpeg-Builds/releases/latest" -Headers @{ "User-Agent" = "kaleido-suite-build" }
$asset = $release.assets | Where-Object { $_.name -like "*-win64-lgpl-shared-8.1.zip" } | Select-Object -First 1
if (-not $asset) { throw "The latest FFmpeg-Builds release has no win64 LGPL shared 8.1 build" }
$zip = Join-Path $env:TEMP $asset.name
Invoke-WebRequest -Uri $asset.browser_download_url -OutFile $zip -UseBasicParsing
$unpacked = Join-Path $env:TEMP "kaleido-suite-ffmpeg"
if (Test-Path $unpacked) { Remove-Item -Recurse -Force $unpacked }
Expand-Archive -Path $zip -DestinationPath $unpacked
$inner = Get-ChildItem $unpacked -Directory | Select-Object -First 1
if (Test-Path $target) { Remove-Item -Recurse -Force $target }
New-Item -ItemType Directory -Force (Split-Path $target) | Out-Null
Move-Item $inner.FullName $target
$hash = (Get-FileHash $zip -Algorithm SHA256).Hash
[IO.File]::WriteAllText((Join-Path $target "SOURCE.txt"), "$($asset.name)`n$($asset.browser_download_url)`nSHA-256 $hash`n")
Remove-Item $zip
"ok: FFmpeg $($asset.name) in $target"
