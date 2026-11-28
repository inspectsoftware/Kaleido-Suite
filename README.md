# Kaleido Suite

A photo and video editor for Windows, written in Rust. It never changes the files you give it; only an export writes a new file.

## Features

- Projects with any number of video, audio and text tracks, a magnetic main track, roll, slip and slide trims, J/K/L, three-point editing, nested sequences, multicam and proxies.
- Six pages on one project: Home, Media, Studio (editing), Spectrum (colour), FX (effects and compositing) and Focus (photo and clip clean-up).
- Colour on the GPU: wheels, curves, LUTs (`.cube`, `.3dl`, `.csp`, `.spi3d`, `.spi1d`), qualifiers and tracked windows, ACES, and log or HDR footage brought into Rec.709.
- Node compositing, green and blue screen keys, masks, keyframes, transitions, speed curves and animated text.
- Plugins: CLAP and VST3 audio effects, OpenFX and frei0r video effects.
- On-device captions from speech (whisper.cpp), background removal (ONNX Runtime with MODNet) and beat detection.
- Hardware-encoded export to MP4 or MOV in H.264, HEVC or AV1, ProRes and DNxHR masters through FFmpeg, EBU R128 loudness, and EDL and OpenTimelineIO hand-off.

## System requirements

- Windows 10 or 11, 64-bit.
- A GPU with Direct3D 11 and a hardware video encoder Media Foundation can use (NVIDIA, AMD or Intel) to export video. There is no software encoder; photos, sound and still frames export without one.
- Microsoft's HEVC and AV1 codec extensions to read those files.

Network use is limited to update checks against this repository's GitHub Releases and a one-time download of the speech and matting models on first use. There is no telemetry.

## Build from source

You need Rust 1.95 or later (stable, `x86_64-pc-windows-msvc`), the Visual Studio C++ build tools with a Windows SDK, and Git on `PATH`.

Video is read and written by `kaleido-engine` from the [Kaleido](https://github.com/inspectsoftware/Kaleido) repository, pinned to a commit in `crates/app/Cargo.toml` and `crates/media/Cargo.toml`. Cargo fetches it with the git CLI, so a build needs access to that repository. [CONTRIBUTING.md](CONTRIBUTING.md) explains how to build against a local Kaleido checkout instead.

```
git clone https://github.com/inspectsoftware/Kaleido-Suite
cd Kaleido-Suite
cargo build --release -p kaleido-suite
```

This produces `target\release\kaleido-suite.exe`. The C runtime is linked statically, so no Visual C++ redistributable is needed.

The helper tools are optional and go into `third_party\` (ignored by git):

```
powershell -ExecutionPolicy Bypass -File tools\fetch-ffmpeg.ps1        # FFmpeg LGPL build: other formats, ProRes, DNxHR
powershell -ExecutionPolicy Bypass -File tools\fetch-whisper.ps1       # whisper.cpp for captions
powershell -ExecutionPolicy Bypass -File tools\fetch-onnxruntime.ps1    # ONNX Runtime and MODNet for background removal
```

Run the tests with:

```
cargo test --workspace
```

They render the window off screen to `target\shots\`, so they need a working GPU adapter. The export test that needs a hardware encoder is ignored by default: `cargo test -p kaleido-suite-media -- --ignored --test-threads=1`.

To build the installer, install [Inno Setup 6](https://jrsoftware.org/isinfo.php), then after a release build:

```
powershell -ExecutionPolicy Bypass -File tools\third-party-notices.ps1
ISCC.exe installer\kaleido-suite.iss
```

The installer is written to your `Downloads` folder as `KaleidoSuite-<version>-setup.exe`.

## Documentation

- [DESIGN.md](DESIGN.md): modules, decisions and known limits.
- [REQUIREMENTS.md](REQUIREMENTS.md): the feature list and the state of each item.
- [ROADMAP.md](ROADMAP.md): what comes next.
- [CONTRIBUTING.md](CONTRIBUTING.md): building, testing, code style and commits.
- [SECURITY.md](SECURITY.md): reporting a vulnerability.

## License

The code and docs are under the [MIT License](LICENSE). The names Kaleido and Kaleido Suite and the icon (`crates/app/assets/` and `reference/logo/`) are not covered by it; a fork should use its own name and icon.
