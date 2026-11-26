# Kaleido Suite

Kaleido Suite is a small photo and video editor for Windows, written in Rust. It puts
videos, photos and sound on a timeline, corrects their colour, adds effects and text,
and exports with the graphics card's hardware encoder (H.264, HEVC or AV1 through
Media Foundation) to MP4 or MOV, or a single picture to PNG or JPEG. Nothing it does
changes the files it was given. It began as the Suite view of
[Kaleido](https://github.com/inspectsoftware/Kaleido), the screen recorder, and uses
Kaleido's engine to read and write video. It takes files handed over by Kaleido's
Library, which gains an "Open in Kaleido Suite" button in its next release.

## Features

- **Projects.** Several at once, each with its own media bin, timeline, playhead and
  export settings, switched from the project menu in the top bar. Projects save
  themselves within a second of a change, the ones open at closing come back at the
  next start, and Home lists the others. Undo and redo (Ctrl+Z, Ctrl+Shift+Z) go back 200 steps.
- **Pages.** Home, Media, Studio for the whole edit, Spectrum for colour, FX for
  effects and compositing, and Focus for clean-up, all on the same project, centred
  in the top bar and switched with Shift+1 to 6. Home draws the program as a
  blueprint and keeps the projects, what is new, the exports and the settings.
  Spectrum copies grades between clips and wipes between the picture and a still
  or the frame before its grade. FX has a library of every effect to click or drag
  onto clips, effect presets, and the node board as wide as the timeline. Focus
  opens a photo as a project of its own, and crops, straightens, sets upright,
  fixes lens distortion, enhances, adds clarity, takes away haze and mends spots,
  on photos and videos, and steadies shaky clips and evens their flicker. Studio
  has one viewer for Source and Program, Media and Inspector drawers, timeline tools
  (blade, roll, slip, slide, text) and a right-click menu on every clip. Clips look
  like what they hold: tapes, cassettes, photo cases and title stickers.
- **Media.** A page of its own: videos, photos and sound as pictures sorted into
  bins, filtered by kind, by use and by what is missing, and sent to a page in one
  click. Files given on the command line or by a second start of Kaleido Suite go into
  the open project's bin, and so will those from Kaleido's "Open in Kaleido Suite"
  once a Kaleido release has that button.
- **Timeline.** Any number of video, audio and text tracks, with a magnetic main
  track (V1) and overlays above it. Edits land on the timeline's frames. Drag media
  onto a track, move clips in time and between tracks, trim either edge, with
  snapping; select several (Ctrl+click), split at the playhead (S), detach a video's
  sound, delete (Del) or ripple delete (Shift+Del), and zoom. Files that moved are
  relinked from the media bin.
- **Layers and canvases.** Video and photo clips are layers with a position, scale,
  rotation, opacity and blend, drawn on the graphics card. The picture can be the
  source's shape, 16:9, 9:16, 1:1 or 4:5, over black, white or a blurred background.
- **Preview** with sound, played in step with the sound's own clock (Space plays and
  pauses). The frame under the playhead can be saved as a PNG.
- **ACES.** Grade a sequence in ACEScct and see it through the ACES output transform.
- **Colour.** Brightness, contrast, saturation, temperature and exposure for each
  clip, filters, look-up tables (`.cube`, `.3dl`, `.csp`, `.spi3d`, `.spi1d`), lift, gamma and gain wheels, and master and
  RGB curves, and up to three colour nodes limited by a qualifier or a window that
  can track what it covers, and log or HDR footage (S-Log3, V-Log, LogC3, PQ, HLG)
  brought into Rec.709, all on the graphics card.
- **Smooth slow motion.** Frames blended, or made by optical flow, between a slowed
  clip's own.
- **Audio plugins.** Run your CLAP and VST3 effects on a track, a bus or the whole mix,
  live and in exports, and open their own windows to set them.
- **Video plugins.** OpenFX (Sapphire, Continuum, Universe and the like) and frei0r
  effects on any clip.
- **Background removal.** Keep the people in a clip and lose the rest, on this PC.
- **Captions from speech.** On this PC, in any language, with whisper.cpp.
- **Any file, and masters.** Files Windows cannot open are read through FFmpeg, and
  ProRes and DNxHR masters are written with it. HDR masters (PQ or HLG) keep the
  highlights of HDR footage and of grades pushed past white.
- **Node compositing.** A graph of nodes for any clip: keys, masks, glows, grades and
  merges of other files, wired by dragging.
- **Compositing.** Green and blue screen keys with spill removal, luma keys, and
  shape masks on any layer, over the tracks under it.
- **Effects.** Grayscale, sepia, vignette, blur, sharpen, noise reduction in space
  and time, fade in and fade out.
- **Text.** Overlays with their own font, size, colour, weight, alignment, position,
  opacity, box, outline and shadow, coming on and going off with a fade, rise, pop or
  typewriter.
- **Multicam.** Clips of one moment from several cameras line up by their sound; cut
  between them with 1 to 9 as it plays.
- **Your workspace.** Panels sized by dragging, and every shortcut can be changed.
- **Sequences.** Several timelines a project, and clips nested into a sequence of
  their own that plays as one clip.
- **Proxies.** Lighter copies of big videos for a smooth preview, made by the PC's
  encoder; exports still use the originals.
- **Measure and hand over.** Scopes, loudness measured and normalized on export
  (EBU R128), and EDL and OpenTimelineIO files for other editors.
- **Professional trims.** Roll, slip and slide, timecode with drop frames, J/K/L,
  markers, and a Source monitor for three-point edits: mark In and Out, then insert,
  overwrite or append.
- **Beats.** A song's beats are found on the PC and marked on its clips, and clips
  snap to them.
- **Speed.** Clips play faster or slower, backwards, or along a speed curve, and a
  frame can be held.
- **Motion.** Keyframes move, scale, turn and fade a layer over time, and clips that
  meet hand over with a dissolve, a fade, a wipe or a slide.
- **Sound.** A mixer with buses and a master; volume, mute and fades for each clip and volume for each audio track,
  mixed at 48 kHz stereo as it plays, so changes are heard at once; waveforms; every
  sound track of a file.
- **Export.** Presets for YouTube, TikTok, Reels, Shorts and Instagram, or MP4 or MOV in H.264, HEVC or AV1, each offered only when the PC has a
  hardware encoder for it; the source's size or 4K, 1440p, 1080p, 720p or 480p; 24 to
  120 fps; a bit rate from three presets or typed in, variable or constant, with the
  size it will come to. Or the picture under the playhead as PNG or JPEG, or the sound
  alone as a WAV. An export shows its progress and can be cancelled, which leaves no
  file.
- **One copy at a time.** Starting Kaleido Suite again hands the files to the one
  already running.

[REQUIREMENTS.md](REQUIREMENTS.md) lists what is built, what is partly there, and what
is not started.

## System requirements

- Windows 10 or 11, 64-bit.
- A graphics card with a hardware video encoder that Media Foundation can use (NVIDIA,
  AMD or Intel) and Direct3D 11, to export video. There is no software encoder.
  Pictures, sound and still frames export without one.
- To read HEVC or AV1 files, Windows needs Microsoft's codec extensions.

## Install

Download `KaleidoSuite-<version>-setup.exe` from
[Releases](https://github.com/inspectsoftware/Kaleido-Suite/releases) and run it. It
installs for the current user, without an administrator prompt, to
`%LOCALAPPDATA%\Programs\Kaleido Suite`. The installer is not code-signed, so Windows
SmartScreen may warn about an unknown publisher.

Kaleido Suite updates itself. It looks for a newer release on GitHub a few seconds
after it starts, every 10 minutes while it runs, and whenever its window is brought up
by files handed to it. When there is one it asks first;
"Install & Restart" downloads the setup, runs it silently and starts Kaleido Suite
again.

## Your files and the network

- Settings: `%APPDATA%\Kaleido Suite\settings.txt`, plain text. It holds the export
  folder.
- Exports: your `Downloads` folder by default, or the folder chosen in the export
  dialog.
- Updates: the setup is downloaded to `%TEMP%\kaleido-suite-update` and deleted once it
  has run.

Kaleido Suite's only network traffic is the update check and the download of a new
setup, both from GitHub. There is no telemetry, analytics or crash reporting.

## Build from source

You need:

- Rust 1.95 or later, stable, with the `x86_64-pc-windows-msvc` target.
- The Visual Studio C++ build tools and a Windows SDK (the linker, and the resource
  compiler that embeds the icon).
- Git on `PATH`. Cargo fetches Kaleido's engine with it, from the commit pinned in
  `crates/media/Cargo.toml` and `crates/app/Cargo.toml` (`.cargo/config.toml` sets
  `git-fetch-with-cli`). The build also embeds the commit it was built from, or
  `unknown`.

The pinned commit, 0f00546 (`fix(engine): the offline writer streams to its file and never replaces one`), is
not on Kaleido's `main` yet. Until it is, cargo cannot fetch it, and a build from a
clone of this repository fails; [CONTRIBUTING.md](CONTRIBUTING.md) says how to build
against a Kaleido checkout that has it.

```
cargo build --release -p kaleido-suite
```

That gives `target\release\kaleido-suite.exe`, which the installer names
`KaleidoSuite.exe`. The C runtime is linked in statically (`.cargo/config.toml`), so
the exe needs no Visual C++ redistributable.

To make the installer, install [Inno Setup 6](https://jrsoftware.org/isinfo.php),
refresh the licence notices of the crates compiled in, and run Inno Setup's compiler
on the script:

```
powershell -ExecutionPolicy Bypass -File tools\third-party-notices.ps1
ISCC.exe installer\kaleido-suite.iss
```

The installer takes the version from `[workspace.package]` in `Cargo.toml`, puts
`THIRD_PARTY_NOTICES.txt` next to `KaleidoSuite.exe`, and is written to your
`Downloads` folder as `KaleidoSuite-<version>-setup.exe`.

## Tests

```
cargo test --workspace
```

This runs the unit tests and renders the real window off screen, from made-up
projects, to `target/shots/*.png` with `egui_kittest` and wgpu, so it needs a working
GPU adapter.

The export test that needs a hardware encoder is marked `#[ignore]`:

```
cargo test -p kaleido-suite-media -- --ignored --test-threads=1
```

It exports a short timeline to `target/hardware-test/suite-export.mp4` and leaves the
file there. It uses H.264 unless `KALEIDO_CODEC` is `hevc` or `av1`.
[CONTRIBUTING.md](CONTRIBUTING.md) explains how to build against a Kaleido checkout of
your own and how to run the tests on a PC someone is using.

## Repository layout

| Path | What it holds |
|---|---|
| `crates/media` | `kaleido-suite-media`: picture loading, colour, effects and text; the timeline's sound and its clock; rendering and export |
| `crates/app` | `kaleido-suite`, the exe: the window, projects and the timeline, the single-instance host window, settings, updater |
| `crates/app/assets` | The icon, built into the exe |
| `installer` | The Inno Setup 6 script and the third-party licence notices it installs |
| `tools/release.ps1` | The maintainer's release script |
| `tools/third-party-notices.ps1` | Writes the licence notices of every crate compiled into the exe |

## More

- [DESIGN.md](DESIGN.md): the modules, the decisions behind them, known limits and the
  rules of the look.
- [REQUIREMENTS.md](REQUIREMENTS.md): the feature list, with the state of each item.
- [CONTRIBUTING.md](CONTRIBUTING.md): building, testing, code style and commits.
- [SECURITY.md](SECURITY.md): how to report a vulnerability.

## Licence

The code and the docs are under the [MIT licence](LICENSE).

The names Kaleido and Kaleido Suite and the icon (the files in `crates/app/assets/` and `reference/logo/`)
are not part of that licence. A fork is welcome; give it a name and an icon of its
own, and say what you changed.
