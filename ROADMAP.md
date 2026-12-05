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
the parts that matter most. Done in 2.0 to 4.0.

## Level 4: Pages (5.x and 6.0)

Suite splits into pages, each for one kind of work, all on the same project, the same
selection and the same playhead, switched from the top bar:

- **Spectrum**: colour. The grade, wheels and curves, colour nodes, qualifiers and
  windows, look-up tables, source colour and ACES, and the scopes, with a big viewer
  (split and wipe before and after), a strip of the timeline's clips to move between
  them, copying a grade to other clips, and stills to compare against.
- **FX**: effects. A library of every effect, transition and text motion (built in,
  frei0r and OpenFX) to drag onto clips; node compositing on a full-size board; keys,
  masks and tracking; effect presets. It keeps the full timeline.
- **Focus**: quality, photo first. A photo opens as a project of its own (no
  timeline; it exports an image). Crop and straighten, perspective and lens
  correction, auto enhance, clarity and dehaze, denoise and sharpen, healing and
  clone, background removal, AI upscaling; for video, stabilisation and deflicker.
- **Studio**: editing and finishing. The media bin, the source monitor, the timeline,
  layer and speed, the mixer and audio plugins, captions, multicam and export.
  Sound stays here until a page of its own for audio engineering comes after 6.0.

| Release | What it brings | Foundation it lays |
|---|---|---|
| 5.0 Pages | The page switcher, a layout for each page kept between runs, Shift+1 to 4; today's window becomes Studio as it is | Viewer, timeline, clip strip and inspector as parts the pages share |
| 5.0.x Float | The picture worked in floating point from decoding to export, so HDR keeps its highlights | A float picture pipeline, before Spectrum grades in it |
| 5.1 Spectrum | Colour moves to its page, with the viewer, clip strip, grade copying and stills | |
| 5.2 FX | Effects and compositing move to their page, with the library and the full board | Effect presets |
| 5.3 Focus | Photo projects; crop, straighten, perspective and lens; auto enhance; clarity and dehaze; healing and clone | The photo project |
| 5.4 Focus for video and AI | AI upscaling (Real-ESRGAN through ONNX Runtime); stabilisation from the tracker; deflicker | |
| 5.5 Studio | The Studio inspector rearranged around layer, speed and sound; source and program side by side; the mixer docked | |
| 6.0 New look | The whole interface redesigned; timeline clips drawn as VHS cassettes (video), compact cassettes (audio), DVD cases (photos) and label stickers (text), simpler when a clip is short; mocked up first | A design system |
| 7.0 Studio | Studio rebuilt as a docked editor: the media panel, one viewer with its meter and transport, and an inspector of sections with a rail, flat and full bleed with teal for what is on; filmstrip clips, the timeline's tools in its toolbar, program In and Out with loop, track lock, viewer zoom, guides and full screen, keyframe curves in the timeline, dips to black or white, sound fades apart from the picture, ducking, one clip normalized, join, and shots laid on beats | Studio's own skin (`kit::studio`), filmstrips from their own thread |

Done when a colourist, an effects artist, a photographer and an editor each work on
their own page of the same project without stepping on one another.

## Choices made for every level

- **Rust stays.** The engine's hardware encode, decode and sound code carries over.
- **egui stays**, with the model and the GPU work kept apart from it, so the interface
  can be replaced later without touching them.
- **FFmpeg as separate LGPL DLLs**, never linked statically and never a GPL build.
  Without x264 or x265, a PC with no hardware encoder delivers ProRes, DNxHR or AV1,
  not H.264 or HEVC.
- **D3D11 for rendering**, on the device that decodes and encodes, so an export never
  copies frames through the CPU; the viewer gets its own swapchain.
- **Not yet:** OCIO configurations (OpenColorIO has no C interface to host), OpenFX
  overlays (they draw with OpenGL), smart rendering, and the audio page, until the
  levels before them are done.
