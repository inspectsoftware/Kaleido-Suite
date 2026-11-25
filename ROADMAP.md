# Kaleido Suite roadmap

Where Kaleido Suite is going, and in what order: from a CapCut-level editor to a
DaVinci Resolve-level one, one level at a time. `REQUIREMENTS.md` marks what is done;
this file says what comes next and why it comes in that order.

Each release ships on its own and is usable. A level is built on foundations it keeps:
the next one adds to it instead of replacing it. Nothing new is built on code that a
later step throws away.

## Level 1: CapCut (0.2 to 0.9)

A fast, friendly editor for social and YouTube video.

| Release | What it brings | Foundation it lays |
|---|---|---|
| 0.2 Safe and saved | Export never destroys a file and stops on media it cannot read; projects save themselves; undo and redo; frame-exact edits | Exact time (ticks and frame rates), undo on snapshots, the project file |
| 0.3 Real timeline | Any number of video, audio, text and overlay tracks; a magnetic main track; snapping; select several; ripple delete; relink | The track model (project file version 2) and one timeline widget |
| 0.4 GPU preview | Layers with position, scale, rotation, opacity and blend; 9:16, 1:1 and 16:9 canvases with a blurred or filled background; real-time 1080p | The D3D11 render core; decoding through FFmpeg |
| 0.5 Motion | Keyframes, transitions, text styles and animations | Parameters and effects |
| 0.6 Look and sound | Filters and `.cube` LUTs; colour on the GPU; a real-time mixer, volume, fades, waveforms; every sound track of a file | The audio engine |
| 0.7 Speed | Speed, reverse, freeze frame, speed curves | |
| 0.8 Smart | Captions from speech (Whisper, on the PC), beat marks, background removal | |
| 0.9 Delivery | Presets (YouTube, TikTok, 4K, HEVC), export in the background, a queue | The export pipeline |

Done when a creator makes a captioned 9:16 short with music, transitions and text
faster than in CapCut, and never loses work.

## Level 2: Premiere and Final Cut (1.x)

Professional editing: ripple, roll, slip and slide; a source monitor and three-point
editing; J, K and L; timecode and NTSC rates through to delivery; nested sequences,
markers, several sequences a project; proxies; docking panels and your own shortcuts;
scopes; an audio mixer with buses and loudness; ProRes and DNxHR; EDL and OTIO; multicam.

Done when a 20-minute documentary is cut, delivered and handed to a colourist.

## Level 3: DaVinci Resolve (2.x)

Node-based colour with wheels, curves, qualifiers and tracked windows; HDR and colour
management; node-based compositing; plugins (VST3, CLAP, OpenFX); noise reduction and
optical-flow retiming. Full Resolve parity is beyond a small team: this level takes
the parts that matter most.

## Choices made for every level

- **Rust stays.** The engine's hardware encode, decode and sound code carries over.
- **egui stays**, with the model and the GPU work kept apart from it, so the interface
  can be replaced later without touching them.
- **FFmpeg as separate LGPL DLLs**, never linked statically and never a GPL build.
  Without x264 or x265, a PC with no hardware encoder delivers ProRes, DNxHR or AV1,
  not H.264 or HEVC.
- **D3D11 for rendering**, on the device that decodes and encodes, so an export never
  copies frames through the CPU; the viewer gets its own swapchain.
- **Not yet:** OpenFX, VST, ACES or OCIO, tracking, multicam, smart rendering, or AI
  beyond captions, until the levels before them are done.
