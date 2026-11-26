<#
.SYNOPSIS
  Puts ONNX Runtime 1.32.0 (CPU, MIT licence, from Microsoft's NuGet package) in
  third_party\onnxruntime, and the MODNet portrait-matting model (Apache 2.0) in
  third_party\models, for development, the tests and the installer.

.DESCRIPTION
  Kaleido Suite loads onnxruntime.dll from that folder (or from an onnxruntime folder
  beside its own exe once installed) to remove backgrounds. The app downloads the
  model itself on first use; the tests use the copy fetched here. Does nothing for a
  part that is already there.
#>
$root = Split-Path $PSScriptRoot
$target = Join-Path $root "third_party\onnxruntime"
if (-not (Test-Path (Join-Path $target "onnxruntime.dll"))) {
    $package = Join-Path $env:TEMP "microsoft.ml.onnxruntime.1.32.0.zip"
    Invoke-WebRequest -Uri "https://api.nuget.org/v3-flatcontainer/microsoft.ml.onnxruntime/1.32.0/microsoft.ml.onnxruntime.1.32.0.nupkg" -OutFile $package -UseBasicParsing
    $unpacked = Join-Path $env:TEMP "kaleido-suite-onnxruntime"
    if (Test-Path $unpacked) { Remove-Item -Recurse -Force $unpacked }
    Expand-Archive -Path $package -DestinationPath $unpacked
    New-Item -ItemType Directory -Force $target | Out-Null
    Copy-Item (Join-Path $unpacked "runtimes\win-x64\native\onnxruntime.dll") $target
    Copy-Item (Join-Path $unpacked "build\native\include\onnxruntime_c_api.h") $target
    Copy-Item (Join-Path $unpacked "LICENSE*") $target -ErrorAction SilentlyContinue
    Copy-Item (Join-Path $unpacked "ThirdPartyNotices*") $target -ErrorAction SilentlyContinue
    $hash = (Get-FileHash $package -Algorithm SHA256).Hash
    [IO.File]::WriteAllText((Join-Path $target "SOURCE.txt"), "Microsoft.ML.OnnxRuntime 1.32.0 (NuGet)`nhttps://www.nuget.org/packages/Microsoft.ML.OnnxRuntime/1.32.0`nSHA-256 $hash`n")
    Remove-Item $package
}
$models = Join-Path $root "third_party\models"
New-Item -ItemType Directory -Force $models | Out-Null
$model = Join-Path $models "modnet.onnx"
if (-not (Test-Path $model)) {
    Invoke-WebRequest -Uri "https://huggingface.co/Xenova/modnet/resolve/main/onnx/model.onnx" -OutFile $model -UseBasicParsing
}
"ok: ONNX Runtime in $target"
