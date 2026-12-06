# Kaleido Suite design

Kaleido Suite is a non-destructive photo and video editor for Windows, written in Rust.
Nothing it does changes the files it was given: an edit is a list of clips with their
settings, and only an export makes a new file. This file says which modules do that,
where the seams are, and what is built so far.

It was the third view of Kaleido's window until it became a program of its own. Its
code was taken from Kaleido at commit `667c480`, without that history.

## Terms

| Term | Meaning |
|---|---|
| Project | One edit: a tab with its own media bin, timeline, playhead and export settings. |
| Media bin | The files a project was given. A file in the bin is not on the timeline until it is dragged there. |
| Clip | A part of a file placed on a track, with its own colour, effects, text or sound settings. |
| Track | A row of the timeline, of one kind: video (V1, V2…), audio (A1…) or text (T1…). Clips on a track never overlap. |
| Main track | V1, the video track at the bottom of the pictures. It is magnetic: its clips follow one another from the start with no gaps. |
| Overlay | A clip on a video track above the main one, drawn over what is below it. |
| Playhead | The moment the preview shows and a split or a new text clip happens at. |
| Export | The timeline rendered into a new file: MP4, MOV, PNG, JPEG or WAV. |

## Kaleido's engine

Suite reads and writes video through `kaleido-engine`, the engine of
[Kaleido](https://github.com/inspectsoftware/Kaleido), as a git dependency pinned to
one commit: a full 40-hex `rev` on Kaleido's `main`, or a `v*` tag once a Kaleido
release holds what Suite needs. Both crates name the same pin.

What Suite takes from it, all public API there:

| Item | Used for |
|---|---|
| `OfflineVideo`, `Container` | Writing MP4 and MOV: each picture is pushed as RGBA, the premixed sound handed over up front. It streams to its file, refuses a path that exists, and deletes its file when dropped unfinished, so dropping it is a cancel. |
| `Codec`, `RateControl`, `codecs` | The export dialog's codecs: only those the PC has a hardware encoder for. |
| `Viewer` (`open_within`, `frame_mode`) | One picture of a video at a time, for the preview and the export. |
| `decode_full` | A file's sound as 48 kHz stereo. |
| `SAMPLE_RATE` | That rate, for mixing and for WAV headers. |
| `save_picture` | PNG and JPEG writing. |
| `probe` | What a file holds: length, size, frame rate, sound. |

Everything else in the engine (its encoder, converter, file writers, capture) stays
private to it. A change Suite needs from the engine is made in the Kaleido repository
first, lands on its `main`, and then the pin here moves to it.

For work on both at once, `.cargo/engine-local.toml` (untracked) patches the git
source to a Kaleido checkout beside this one; [CONTRIBUTING.md](CONTRIBUTING.md) says
how, and why `Cargo.lock` must not be committed while it is in use.

## Modules

### media (`crates/media`, built)

`kaleido-suite-media`: everything that turns a timeline into pictures and sound. It
holds no window code. It is a crate of its own so that debug builds compile it with
optimisations (`[profile.dev.package.kaleido-suite-media]` in `Cargo.toml`):
unoptimised, its pixel loops cannot keep up with the preview. A git dependency does
not bring its own workspace's profiles, so the engine is optimised by the `"*"` entry
beside it.

| Part | File | Notes |
|---|---|---|
| Pictures and effects | `fx.rs` | Loads photos through Windows' imaging component (PNG, JPEG, BMP, the first frame of a GIF), scaling before converting to RGBA because the scaler hands back its own pixel order. The settings of colour (brightness, contrast, saturation, temperature, exposure), effects (grayscale, sepia, vignette, blur, sharpen) and filters, `.cube` look-up tables (`Lut`), the wheels and curves of a `Tone` and the one table they bake into with a clip's own, how much of a clip its fades show, a layer's `Transform` and `Blend`, the canvas `Background`, and text drawn with GDI in Segoe UI. |
| Motion | `motion.rs` | Speed curves and `source_offset` (how far into its source a clip is at a time of it, at its speed, backwards or along its curve), keyframes (`Key`, `Ease`, `transform_at`, eased with smoothstep) and the transitions between two clips, each giving what it does to the outgoing and the incoming clip at a point of its progress (`Shape`: opacity, a move across, a crop). `TimelineSpec::drawn_at` puts both clips of a transition into the picture, held on their last and first frames past their ends. Text motions are `TextOverlay::at` in `fx.rs`, which also draws the outline (the letters' cover grown by a separable maximum) and the shadow (that blurred and moved). |
| Compositor | `gpu.rs` | Direct3D 11, on the graphics card or, without one, on Windows' software renderer (WARP). Each layer is uploaded as a texture and drawn as a quad, fitted inside the canvas and then moved, scaled and turned, at its opacity, premultiplied, with one blend state per blend mode, inside its crop (a scissor rectangle, for wipes), its pixels graded, sharpened or blurred and looked up in its table on the way. A blurred background is the bottom picture drawn to cover an eighth-size target and blurred there in two directions, twice. The canvas is read back as RGBA. Shaders are compiled when it starts (`D3DCompile`). Tested on WARP. |
| Beats | `beats.rs` | A song's beats: how much louder each hundredth of a second gets (low sound counted twice), the tempo as the shortest strong period of that between 60 and 180 beats a minute, and a grid at that tempo placed where the onsets line up best. Tested on a click track. |
| Tracking | `track.rs` | Follows a window's patch through a clip: the file decoded small and in grey, around the playhead up to thirty seconds each way, each frame's patch found in the next by the least sum of differences within ten pixels. Tested on a moving square, and on a real file in the hardware test. |
| Filmstrips | `strip.rs` | A video's small pictures at even steps for the frames on its clips (`strip_step`: a quarter of a second up to four seconds, a four-hundredth of its length between), each from the nearest keyframe on, through the same readers as the export. Tested in the hardware test on an exported file. |
| Retiming | `retime.rs` | The picture between two frames: blended, or by optical flow — block motion on a quarter-size grey picture (8 × 8 blocks, six steps each way, a nudge toward no motion, a 3 × 3 median after), interpolated per pixel, both frames sampled along it to the moment and mixed. Tested on a moving square. |
| Plugins | `plugins.rs` | A CLAP host written against the C ABI: finding `.clap` files, loading each once (its entry kept until its last plugin goes), listing its plugins, making one at 48 kHz, reading and setting its parameters (as events with the next block), and running it over stereo sound in blocks of 512. A chain is the slots of a timeline made into plugins. Tested with a gain plugin built into the tests. |
| VST3 | `vst3.rs` | A VST3 host written against the SDK's COM-style interfaces: the module loaded once (`InitDll`, `GetPluginFactory`, `ExitDll`), its audio effect classes listed, a component made with its processor and its controller (the same object, or a separate one connected to it), stereo buses set up, parameter changes handed over in each block as queues the host owns. Tested with a gain plugin built into the tests whose controller is separate. |
| OpenFX | `ofx.rs` | An OpenFX host written against the 1.4 C API: the property, image effect, parameter, memory, multithread and message suites; bundles loaded once, an effect described and described again as a filter, an instance made for each picture size with its clips and parameters, and each frame handed over bottom row first, as 8-bit or float RGBA, around begin and end sequence render. Tested with an inverting effect built into the tests, written the way plugins are. |
| Video plugins | `filters.rs`, `frei0r.rs` | A clip's plugin effects (`FilterSlot`) and the `Filter` every format provides: a frei0r host that loads a filter once, makes an instance for each picture size, sets bools, numbers, colours and positions, and runs it in the colour order the filter asks for. Tested with an inverting filter built into the tests. |
| FFmpeg | `ffmpeg.rs` | FFmpeg's own `ffmpeg.exe` and `ffprobe.exe` (an LGPL build) run as hidden child processes: a file's shape from `ffprobe`'s JSON, its sound as 48 kHz stereo, its pictures as RGBA from one process kept running while frames follow one another, and ProRes or DNxHR masters written from piped pictures and staged sound. Tested by writing and reading back a ProRes file. |
| Captions | `whisper.rs` | whisper.cpp's `whisper-cli.exe` run hidden on the timeline's sound (as 16 kHz mono WAV) with a speech model fetched once by Windows' `curl`, and its JSON read back as lines with times. Tested on a sentence Windows' speech synthesiser says into a file. |
| Cut-out | `cutout.rs`, `downloads.rs` | Background removal: MODNet run through ONNX Runtime's C API (its function table read at the places the 1.32 header gives), the picture handed over at a short side of 512 in steps of 32, normalised to −1…1, and the matte scaled back up into the picture's alpha. Models are fetched once with Windows' `curl`. Tested on a drawn figure against a wall. |
| Graph | `composite.rs` | A clip's compositing graph: sources, one-input operations and two-input merges, worked out on the processor in straight-alpha float RGBA at the clip's picture size, each node once a frame, loops refused when wiring. Tested on a keyed clip over a solid and on each operation. |
| Sync | `sync.rs` | How much later the same sound comes in one recording than another: the lag at which their loudness envelopes, each less its mean, agree the most. Tested on claps. |
| Loudness | `loudness.rs` | ITU-R BS.1770 / EBU R128: K-weighting (two biquads at 48 kHz), 400 ms blocks a quarter apart, the absolute gate at -70 LUFS and the relative gate 10 LU down; the peak; and the gain that brings a mix to a target without passing -1 dBFS. Tested on a 1 kHz tone. |
| Scopes | `scopes.rs` | A luma waveform (256 × 128), a vectorscope (Rec. 709 Cb and Cr, 128 × 128) and an RGB histogram, drawn from the preview picture on the worker when the scopes are open. |
| Sound | `mix.rs` | The timeline's sound as voices: for each audible clip and sound track, its decoded sound (kept per file and track), where it starts, the part it plays, its gain (clip times track) and fades. Playback and the export mix the same voices, so what is heard is what is exported. Waveform peaks, a hundred a second. |
| Playback | `play.rs` | The timeline's sound through WASAPI in shared mode, on a thread of its own (`suite-audio`), mixing the voices as it writes each buffer; new voices (`remix`) take over where it is, so a change is heard within a buffer. The output stream stays open, paused, while Suite runs, so Play is heard at once without Windows' fade-in. `AudioClock` says what is being heard, and the preview's pictures follow it; each Play has a token, and an older one can never overwrite a newer one's state (unit tested). With nothing to hear, or no output device, the preview follows the wall clock. |
| Export | `export.rs` | `TimelineSpec`, the plain description of a timeline (its layers from the bottom up, sound and text, and the background), is mixed into one sound buffer and drawn picture by picture by a `Renderer` (decoders, photos and the compositor kept between pictures; the preview has one too, so what is seen is what is exported), then written through `OfflineVideo`. Or one picture as PNG or JPEG, or the sound alone as a 48 kHz stereo WAV. Sizes are made even, the frame rate is held to 1 to 240, progress is reported, and a cancel deletes what was begun. |

### app (`crates/app`, built)

`kaleido-suite`, the exe (`KaleidoSuite.exe` once installed): the egui window. It
holds no media logic. `state.rs` is plain data: the window draws it and queues
actions, and `main.rs` carries them out. That keeps drawing testable without
hardware.

**Every control in the window works.** A setting that is not implemented yet is not
shown.

**One copy runs.** `main` takes a named mutex (`KaleidoSuite`, or `KaleidoSuiteTest`
under test). A second start finds it taken, waits up to ten seconds for the first one's
host window, hands it the files it was given, and exits: waiting closes the gap
between the first one taking the mutex and making its window.

**The host window** (`host.rs`) is a hidden top-level window on a thread of its own,
class `KaleidoSuiteHost` (`KaleidoSuiteHostTest` under test), title "Kaleido Suite
host". It is top-level, not message-only, because `FindWindowW` does not find
message-only windows. It takes three messages:

- `WM_COPYDATA` with `dwData` `0x4B53_0001`: file paths in UTF-16, separated by `\0`.
  Of a message over 64 KiB only the whole paths in its first 64 KiB are read, only
  files that exist are kept, and they go into the open project's media bin. This is what a second start sends, and
  what Kaleido's "Open in Kaleido Suite" sends to a Suite that is running; an empty
  list only brings the window up. Encoding and decoding are unit tested on a fixed
  set of paths (`host.rs`), and Kaleido's sender must give the same bytes.
- `WM_APP + 2`: bring the window up.
- `WM_APP + 3` (`0x8003`): quit. The release script's check uses it.

The window's thread drains these in `logic`, which eframe runs while the window is
hidden, so a hidden Suite still takes files and quits when asked. Bringing the window
up is `Visible(true)`, `Minimized(false)` and `Focus`, as in Kaleido: `Focus` alone
does not raise a hidden or minimised window.

**Started hidden.** `--hidden` starts Suite with no window on show; nothing but the
release check uses it. eframe shows the window after its first paint whatever it was
told, so the hiding that sticks is sent from the second painted frame (`hide_again`,
as in Kaleido), and a hidden start also places the window off every display and out
of the taskbar, so that one painted frame is never seen. A Suite started hidden never
brings its window up, for files handed to it or for `WM_APP + 2`: a test can never
make it appear.

**Test runs.** `KALEIDO_SUITE_DATA=<folder>` moves the settings there, makes
`<folder>\Downloads` the default export folder, and switches the mutex and the host
window to their test names, so a test copy runs beside the
user's own Suite instead of handing its files to it. Kaleido's side, once its release
with "Open in Kaleido Suite" is out: under its own test folder (`KALEIDO_DATA`), it
starts Suite with `KALEIDO_SUITE_DATA` set and talks only to `KaleidoSuiteHostTest`.

**Updates** (`updater.rs`, Kaleido's updater with Suite's names). A thread of its own
asks GitHub for the latest release of `inspectsoftware/Kaleido-Suite` three seconds
after the start, every ten minutes, and each time files handed over or a second start
bring the window up. A release whose version is above the running
one opens a dialog with its notes. "Not Now" passes over that version. "Install &
Restart" downloads the release's `KaleidoSuite-<version>-setup.exe` to
`%TEMP%\kaleido-suite-update`, refuses a file under 200 KB or one that is not a
Windows executable, writes a small PowerShell script beside it and starts it hidden,
and Suite quits. The script waits for Suite to exit, runs the setup with
`/VERYSILENT`, starts the installed `KaleidoSuite.exe` again (found through Suite's
uninstall key, or in `%LOCALAPPDATA%\Programs\Kaleido Suite`), and deletes the setup
and itself. A release with no setup attached offers "Open on GitHub" instead. The
requests go through WinHTTP with the system's proxy and carry no credentials.

The app's files:

| File | What it holds |
|---|---|
| `main.rs` | The single-instance check, the eframe app: it drains the host window's messages, carries out the window's actions, repaints at 60 fps while playing and slower otherwise; and the off-screen render tests. |
| `state.rs` | The window's plain data, the actions it queues, and the settings file (`export.folder=`). |
| `doc.rs` | What an edit is made of, with no window code: time in whole ticks, 705,600,000 a second (flicks), which every common frame rate and sound rate divides exactly, and a frame rate for each timeline; the media bin; the tracks (`Track<C>` for each kind of clip, with one set of operations for all three kinds: overwrite, close up, insert into the main track, ripple remove, split); adding and removing tracks, moving a clip between them, snapping targets, relinking, and bringing a version 1 project up to date. Unit tested. |
| `suite_state.rs` | Projects (one tab each) and the edits a user makes on them: add media to a track, split at the playhead, detach audio, delete or ripple delete the selection, what reading a file teaches; the selection (several clips), undo and redo, the project files, the export dialog's choices and what they come to. Unit tested. |
| `suite.rs` | Drawing it: the page dispatch, the project tabs, the viewer of Spectrum, FX and Focus, the timeline (toolbar, track heads, lanes, filmstrip clips, the curve band), the inspector tabs of Spectrum, FX and Focus, and the export dialog; Studio's frame and inspector live in `suite/studio.rs` and `suite/inspector.rs`. The timeline is one widget for any number of tracks: it draws only the clips in view, and a drag moves or trims, snaps, and changes track by the lane under the pointer. A worker thread (`suite-media`) probes files, makes thumbnails and renders the preview, and passes each export to a thread that runs them one after another (`suite-export`), reporting each job's progress by its number, so the window never waits on a file; a second thread (`suite-strip`) makes the clips' filmstrips (decision 52). At its start it asks the engine which codecs have a hardware encoder. |
| `suite/studio.rs` | Studio's docked frame: where each part goes, the panels, the chrome and the rules that drag, the folded left rail, the row under the panels with the folding chevrons, and the status bar; the left panel's Media tab (search, kind chips, sortable columns, the files as a table or a grid, a drop zone); the viewer with the Source monitor, the program meter and the transport. |
| `suite/inspector.rs` | The inspector's sections (Transform, Crop, Graph, Composite, Picture, Speed, Color, Effects, Transitions, Captions and Sound for a video; Sound, Speed, Beats and Captions for audio; Text, Style, Position and Motion for text): which a clip has, their titles, glyphs and row words, whether the clip has changed each, and the rows that draw each. Studio's inspector lists them all: the rail, the clip's header, Find a control and the scrolling sections. Spectrum, FX and Focus show a few under each tab (Layer is Transform and Composite, Effects is Effects and Transitions, Focus is Crop and Picture); the rows ask for what lies beyond the clip through `Wants`, carried out once they are drawn. |
| `interchange.rs` | The edit for other editors: a CMX 3600 EDL (the main track and the first audio track, in timecode at the timeline's rate) and an OpenTimelineIO timeline (every video and audio track, gaps between clips, the markers). |
| `keys.rs` | The shortcuts: each `Command`, its shipped chords, the user's own (`Keymap`, kept in the settings as `key.Command=Ctrl+K` lines for the changed ones only), and whether one was pressed with exactly its modifiers. |
| `kit.rs` | The look: colours, fonts and the painted widgets, copied from Kaleido and trimmed to what Suite draws. `Skin` says which look they draw in: the wall's, or Studio's, which `suite::show` switches on for the top bar and the Studio page. The wall's colours are Studio's tokens. |
| `kit/studio.rs` | Studio's skin: its tokens (greys, rules, teal, sizes) and its widgets (buttons, segmented, dropdown and popup, slider, checkbox, rules and spaced capitals, a flat panel, the scroll bar, tabs and filter chips, a search well, key chips, the program meter, painted transport and viewer glyphs), which `kit`'s widgets hand over to while the skin is Studio. |
| `host.rs` | The hidden host window and its messages, above. |
| `win.rs` | The Windows calls the window needs: the data folder, Downloads, the file and folder pickers, opening a file or a link, showing a file in its folder, thumbnails, whether the window is covered. |
| `updater.rs` | Updates, above. |
| `build.rs` | Embeds the icon and the commit the exe is built from (`KALEIDO_SUITE_GIT_SHA`), rebuilt when `HEAD` moves. |

## Testing

- **Timeline edits, undo and redo, project files, the export dialog's sums, the host
  window's decoding, the settings file**: unit tests. `cargo test --workspace` runs them.
- **Effects and text** are checked on made-up pixels, and the audio clock with made-up
  playback.
- **The timeline under the pointer**: a test drives the real window off screen with
  pointer and key events (`egui_kittest`), finding clips by their accessible labels:
  it reorders the main track, moves a clip up onto V2, snaps it, trims an edge, and
  deletes a selection of two. Others turn snapping off by the magnet, fold Studio's panels by their chevrons, step
  the transport to the ends, scale the chosen clip by a corner of its box in the viewer, clear the program meter's clip lights, fill the screen with the viewer (F) and leave it by Esc without closing the Source monitor, mark the program's In and Out and turn Loop on and
  off from the keys and the transport, filter and choose files in Studio's media panel, and
  give a clip an effect from Studio's Effects tab and open and close its Mixer tab,
  lock V1 and find its clip can be neither dragged, trimmed, cut nor deleted,
  filter Studio's inspector by Find a control, go to a section by Alt and a
  number or by the rail, dip a clip's end to black from its Transitions, and
  separate a clip's sound onto an audio track from its Sound and choose it again,
  and normalize a clip, whose button then waits for its measure, and lay the main
  track's shots on a song's beats from the toolbar, and grow the chosen clip's
  track with Graph and drag a key's value up its curve.
- **Window**: `cargo test -p kaleido-suite` draws the real window from made-up
  projects, off screen, to `target/shots/suite.png`, the export dialog to
  `suite-export.png`, the Projects window to `suite-projects.png`, the Layer tab on a 9:16 canvas to `suite-layer.png`, the Speed tab to `suite-speed.png`, the Exports list to `suite-exports.png`, the scopes to `suite-scopes.png`, the Source monitor to `suite-source.png`, the mixer to `suite-mixer.png`, the Shortcuts window to `suite-shortcuts.png`, Studio with its media panel as a grid, the program marked and looping and V2 locked to `suite-studio.png`, Studio's Effects tab to `suite-effects.png`, Studio's inspector at Transitions to `suite-transitions.png`, at Sound with the clip ducked halfway and being measured to `suite-sound.png`, searched for "fade" with the toolbar laying shots on every 2 beats to `suite-find.png`, at Transitions with the clip's end dipped to white to `suite-dip.png`, the chosen clip's keyframe curves under it in the timeline to `suite-curves.png`, the window at its design size to `suite-view.png`, with the chosen clip's box in the viewer to `suite-box.png`, with the viewer's thirds and safe areas to `suite-guides.png`, and at that
  size with 0.6 pixels per point to `suite-zoom-small.png`. Look at them when the
  window changes.
- **Export on real hardware**: `export_synthetic_mp4_succeeds`, marked ignored, writes
  a short made-up timeline to `target/hardware-test/suite-export.mp4` through the
  engine's hardware encoder and leaves it there:
  `cargo test -p kaleido-suite-media -- --ignored --test-threads=1`. It uses H.264
  unless `KALEIDO_CODEC` says `hevc` or `av1`. `tools\release.ps1 -Hardware` runs it.
- **The built exe**: the release script starts it with `--hidden` under
  `KALEIDO_SUITE_DATA`, finds `KaleidoSuiteHostTest`, posts it `0x8003` and waits for
  it to quit.

The engine itself is tested in the Kaleido repository, including `OfflineVideo` with
every codec.

## Decisions

1. **The engine is shared, the look is copied.** The engine holds hard GPU and Media
   Foundation code, so Suite uses Kaleido's through one public writer
   (`OfflineVideo`) and keeps its encoder and file writers private there. `kit.rs`
   depends on egui alone; shared, it would put every Suite look change behind a
   Kaleido commit and tie both apps to one `eframe`. The updater is copied for the
   same reason.
2. **The media code is a crate of its own**, for the debug profile (above).
3. **No library picker.** Kaleido's Library lived in Kaleido's memory and threads;
   another process has none of it. Kaleido hands files over instead, and Suite keeps
   picking from the PC.
4. **One copy, and files go to the open project.** That is what "Add to Suite" did
   inside Kaleido.
5. **Projects save themselves, as in CapCut.** There is no Save button and nothing to
   lose: an open project that changed is written to its file within a second of the
   change, through a temporary file flushed to the disk and a rename, so a crash or a
   power cut never leaves half a project. A project gets a file once it has something
   in it. The playhead is not part of it, so watching a project does not rewrite it. A
   tab is closed only once its project is saved. The tabs that were open come back at
   the next start (one that cannot be opened stays listed for the next), and the
   Projects window opens the others. Files handed to a Suite that starts with projects
   to restore go into a new project of their own.
6. **Undo works on snapshots.** What an edit can change (the media bin and the
   timeline, `Doc`) is compared once a frame while nothing is held: a drag, a slider or
   a text being typed is one step however many frames it takes, and each press of the
   mouse ends the step before it, so a text box that keeps the keyboard never merges
   what follows into its typing. A snapshot is right by
   construction for every edit, where an inverse per edit would have to be written and
   kept right for each. Facts learned about a file (its real length, the timeline's
   frame rate from its only video) change every snapshot alike and are not a step. A
   file that cannot be read teaches nothing, so a missing file never rewrites a project.
7. **The main track is magnetic, the others are free.** As in CapCut, the main track
   cannot hold a gap, so an edit there never leaves black; overlays, sound and text
   sit where they are put, and one moved over another overwrites it, as in an NLE.
   Dropping media where its track is taken puts it on a track with room instead, so
   a drop never destroys anything.
8. **The project file has a version.** Version 2 holds tracks; a version 1 file (three
   lists of clips) is turned into tracks when it is read (`migrate_v1`) and written
   back as version 2. Its main track becomes V2 over an empty main track when it had
   gaps, so nothing moves in time, and overlapping sounds get a track each.
9. **Layers are composited on the graphics card from the start.** One compositor draws
   both the preview and the export, through Direct3D 11 (the API the encoders use),
   so a later release can hand decoded textures to it and its output to the encoder
   without copying through the processor. A fade is the layer's opacity, so it shows
   the track below (or the background), not black.
10. **The project file went to version 3** when clips got a layer transform and the
   doc a canvas. A version 2 file reads as is (no transform, the source's shape);
   the version number keeps an older Suite from opening a layered project and
   dropping what it does not know.
11. **Keyframes hold a whole transform, at a time of the source.** As in CapCut, a
   keyframe keeps every layer setting at once, and editing a layer that has
   keyframes edits (or adds) the one at the playhead. A keyframe is placed by the
   source's time, so trimming a clip's start leaves it on the same picture, and both
   pieces of a split keep them. A transition belongs to the clip it leads into, and a
   piece cut off another clip starts without one. Project files went to version 4.
12. **Colour and effects run in the compositor's shader.** Each layer's grade,
   effects and look-up table (a 3D texture, sampled with trilinear filtering) are
   applied on the graphics card as it is drawn, in the same order the processor used
   to. Filters are presets of the grade and effects, so a filtered clip can still be
   adjusted.
13. **Sound is mixed while it plays.** The player holds voices, not a mixed buffer, so
   a volume, a mute or a trim changes what is heard without restarting playback. A
   file's sound tracks are kept apart throughout. Project files went to version 5.
14. **Speed is a pace on the clip, not a new length of source.** A clip keeps the part
   of its source it plays; its pace (rate, backwards, curve) says how that part is
   spread over its time on the timeline, so changing the speed changes its length.
   A rate of zero holds one frame. A speed curve only moves time around inside the
   clip (each curve is scaled to play as much source as the steady speed), so trims
   and limits work the same with or without one. Trimming a reversed clip trims the
   other end of its source; cutting a clip with a curve leaves both pieces at its
   steady speed. A change of speed made with a slider is worked out from the clip as
   it was when the slider was taken, so lengths do not drift. Project files went to
   version 6.
15. **Beats belong to the file.** They are found once per file, kept on its media bin
   entry by times of the file (like keyframes, they stay on the music when a clip is
   trimmed or slowed), drawn on every clip of it, and added to the snapping targets.
   Project files went to version 7. A video playing its own sound has its file's
   beats as a song does. Lay shots on beats walks the shots in time order, each
   lasting to the first beat of the grid (every 1 to 16 beats, the `beats.every=`
   setting) a quarter second on, or as far as its source goes; main track clips left
   out between them keep their length and place. One chosen shot is cut on the beats
   instead. Join undoes a cut that changed nothing, so the two pieces must be the same
   clip either side with their source running on. Neither needed a new file version.
16. **Exports are a queue.** The dialog closes once an export is queued, and editing
   goes on: the job holds a copy of the timeline as it was. Jobs run one at a time,
   since two exports at once would share the hardware encoder and the processor
   without finishing sooner. A queued job's file name is chosen when it is queued,
   past existing files and the names of jobs still waiting. Closing the window with a
   job unfinished is refused (with a word in the Exports list); quitting cancels and
   waits up to ten seconds for the running job to delete what it began.
17. **Trims are kinds of drag, not tools to pick.** As in Final Cut's and Premiere's
   modifier shortcuts, the keys held when a drag begins say what it does: Alt on an
   edge with a clip against it rolls the cut, Alt on a body slips, Ctrl and Alt on a
   body slides. Each keeps everything else on the track in place and every clip in its
   source (`Doc::roll`, `slip`, `slide`, built on `paced_drag`). Markers live in the doc
   (project files went to version 8) and are snapping targets. J/K/L move the playhead
   on the wall clock and are silent except at normal forward speed.
18. **The Source monitor is the preview's other face.** A file opened from the media
   bin is drawn by the same worker and compositor, as a timeline of one clip, so it
   needs no second viewer. Studio switches between them in the transport, whose
   buttons then mark, step and go to the ends of the file instead of the timeline,
   and offer Insert, Overwrite and Append. Its In and Out and where it is are not part of the project
   (they are not saved and not undone). Inserting at the playhead splits the clip
   there and moves what follows; overwriting covers what is there, as on any track;
   the main track closes up afterwards either way (`Doc::place_video`, `place_audio`).
19. **Proxies are made like exports and used only by the preview.** A proxy job is an
   export of one clip, queued with the others, kept under the data folder's Proxies by
   the source's name and a hash of its path. The media bin entry remembers it (project
   files went to version 9). `SuiteProject::preview_spec` swaps it in for the
   pictures when proxies are on; `to_timeline_spec`, which exports and playback's
   sound use, never does.
20. **The open sequence is the doc.** A project's other sequences are kept beside it
   (`SuiteProject::sequences`), so every edit, the timeline and the inspector work on
   `doc` as before; opening another swaps it in with its undo steps and brings the
   media bin along. A nested clip names a sequence; `spec_of` puts that sequence's
   whole timeline into the clip's spec (eight levels deep at most, which also stops a
   sequence playing itself), the renderer draws it as one layer that the clip's grade,
   transform, keyframes and fades apply to, and its sound is mixed in, cut to the clip.
   On the main track a nest starts where the first selected main clip did, so no other
   clip is split. Project files went to version 10.
21. **Buses are gain stages.** A track sends its sound to the master or to a bus; the
   level a clip plays at is its own volume times its track's, its bus's and the
   master's (`Doc::routed_gain`), worked out when the timeline is turned into a spec,
   so playback (remixed at once), the export and the loudness measure all hear the
   mixer the same way. The meters read the waveform peaks at the playhead through those
   levels, so they need nothing from the audio thread. Studio's program meter is the
   loudest track that way while playing, the same left and right until the mix
   gives its peaks per channel. Project files went to version 11.
22. **Shortcuts are commands, panels have sizes, not places.** Every key the window
   answers to goes through the keymap, so the Shortcuts window lists all of them and a
   rebinding is the whole story. Each page keeps its one layout with the sizes the
   user dragged, kept in the settings as `layout.<Page>=`; Studio's are its frame's:
   the left panel's width, the inspector's width and the timeline's height
   (`layout.Studio=236,268,319` at the design size), and the 6.x `layout=` line is
   dropped. Moving panels to other places (docking) waits for a docking library that
   matches the egui release.
23. **A multicam clip is a nested clip that shows one track.** Making one puts each
   angle on a track of a new sequence, lined up by the cross-correlation of the
   files' loudness envelopes (the waveforms the timeline already draws), and the clip
   playing it keeps an `angle`: the one track the renderer and the mixer see. Cutting
   to an angle is a split and a new `angle` on the piece after, so every multicam
   edit is an ordinary cut that rolls, ripples and undoes like the rest.
24. **Wheels and curves are baked into the look-up table.** A clip's table, its lift,
   gamma and gain, and its four curves all map one colour to another, so the renderer
   folds them into a single 33-point 3D table (the clip's table at its strength, then
   the wheels, then the curves) and the shader samples that one texture as before.
   The shader stays as it was, a grade costs nothing per pixel more than a table, and
   a baked table is kept by a hash of what made it until sixteen others replace it.
   Curves are monotone cubic (Fritsch and Carlson), so a curve never bulges past the
   points the user set.
25. **Colour nodes are a fixed chain in the shader.** A clip has its own grade and up
   to three nodes after it. Each node's wheels and curves bake into a table of its
   own, and the layer shader runs the three in turn with their masks (qualifier
   times window), so a node costs one more table lookup per pixel and the chain is
   still one draw. A parallel node reads what the node before it was given, and the
   group is averaged. The fixed number keeps the shader one program without loops
   over textures; three nodes past the primary covers the usual secondary, vignette
   and skin-tone work.
26. **A tracked window keeps a path, not keyframes.** Tracking stores how far the
   window moved at each frame's source time, and the renderer adds the path's shift
   at the frame it draws to where the window was placed. The sliders still move the
   whole window, path and all, so a track never has to be redone to nudge it, and a
   clip's speed or trim changes nothing because the path is in source time.
27. **Colour management is a table before the grade.** A clip's source colour (a
   camera log or HDR) is decoded to scene light, its gamut taken to Rec.709, the
   highlights above 0.6 rolled off toward white, and the result encoded with a 2.4
   gamma; all of that is a 65-point table the shader applies first, so the grade
   and the nodes work on Rec.709 as they always did. For an HDR master the table
   leaves out the roll-off, so light past white stays above 1 (decision 39).
28. **Keys and masks are the layer's alpha.** The keyer works on the file's own
   colour, before the grade: a chroma key measures distance in Rec.709 chroma, so
   brightness does not move it, and spill removal takes away the part of each
   pixel's chroma that points toward the key colour. The matte multiplies in, and
   the layer is drawn over the tracks below with that alpha, so compositing is
   still one draw a layer and the blend modes keep working. A graph of compositing
   nodes is left for later.
29. **Noise reduction is split by where it looks.** Within a frame it is a 5 × 5
   bilateral filter in the layer shader, weighted by how close each neighbour's
   colour is, so grain goes and edges stay. Over time it is done on the decoded
   pixels before they reach the graphics card: each frame is pulled toward the one
   before it as already smoothed, by less the more they differ, so still parts
   settle and moving ones are left alone, without motion estimation. It only runs
   when frames come in order (an export, or playing), and starts over after a jump.
30. **Frames between frames are made on the processor.** A slowed clip with Blend or
   Optical flow reads the two frames around each moment and makes one picture of
   them before it is uploaded, so the compositor sees an ordinary layer. Flow is
   block matching rather than a dense method: cheap enough for a preview at a
   quarter size and honest about its limits (fine detail moving differently inside
   a block smears). Scrubbing shows the nearest frame; the made frames appear when
   the preview settles and in every export.
31. **Plugins are CLAP, on the master, in every place sound is made.** CLAP is a plain
   C ABI, so the host needs no SDK and no C++; VST3's COM interfaces and OpenFX's
   suites are much larger and wait. The chain runs after the mix wherever a mix is
   made: an export, a loudness measurement, and the playing thread, which mixes a
   block of 512 frames ahead, runs it through plugins it made itself, and starts
   them over after a jump. The tests never load a plugin from the PC (one could open
   a window or ask for a licence); a gain plugin built into the tests stands in.
32. **A mix with plugins is made a block at a time.** Each voice is routed to one chain
   (its track's, or else its bus's, or none for the master); a track's chain feeds
   its bus's, which always comes later in the list. The mix fills each chain's own
   buffer for a block of 512 frames, runs the chains in order, adds each into the
   one it feeds, and runs the master last. Volumes are applied before the plugins
   (post-fader), and chains with nothing switched on are left out, so a mix without
   plugins is mixed in one pass as before.
33. **Plugin formats share one `Effect`.** A chain holds boxed effects, CLAP or VST3,
   made from slots that name their format, so routing, playback and export do not
   know which is which. VST3 interface ids were checked against the plugins on the
   development PC by reading their files, never by loading them; VST3 parameters
   are shown normalised (0 to 1), as the format hands them over.
34. **Video plugins run on the decoded picture.** A clip's plugin effects change its
   pixels on the processor, in order, before they are uploaded, so the grade, keys
   and nodes see their result and the compositor needs to know nothing about them.
   An instance is kept for each effect and place in a chain and set from the slot
   every frame; one that cannot be loaded is passed by.
35. **The OpenFX host is a filter host.** It offers the filter context (and the
   general context when an effect allows it, with only its Source and Output), one
   picture at a time at full scale, no tiles, no overlays and no animation; its
   multithread suite runs work in turn on one thread, which every effect accepts.
   The API's variadic parameter functions are written with fixed arguments, which
   64-bit Windows passes the same way. Effects that need more than this say so and
   are passed by.
36. **A plugin's window belongs to a copy of it.** The plugins that play live in the
   playing and exporting threads, so a window is opened on a copy made on the
   window's thread from the slot (its state, then its settings). A few times a
   second the copy's parameter values are read back into the slot, and the playing
   chain takes them in place, without being made again; when the window closes,
   the copy's state (a CLAP `clap.state` stream, or a VST3 component's and
   controller's states one after the other) is kept in the slot, in the project as
   base64, and the chains are made again with it. A VST3 window's edits reach its
   copy through a component handler and a zero-length process call. Windows cannot
   be tested here, since nothing a test does may show on the screen.
37. **FFmpeg is a program Suite runs, not a library it links.** Its tools from an LGPL
   build sit in an `ffmpeg` folder beside the app and are started with no window;
   pictures and sound come back through pipes. That keeps Suite free of FFmpeg's
   structures, which change with every major release, keeps the LGPL's terms simple
   (separate programs, their licence and source alongside), and lets the app run
   without them. Windows' own decoders stay first: FFmpeg reads a file only when they
   cannot open it or give no picture.
38. **Models run through ONNX Runtime, not Windows ML.** Windows ML is built into
   Windows but, on the Windows 10 releases Suite supports, only up to operator set
   10, which today's models have outgrown. ONNX Runtime's own DLL is bundled instead
   and reached through its C API, whose table only ever grows, so the places of its
   functions hold for later versions too.
39. **The picture is floating point past the decoder, and 1 is diffuse white.**
   Layers are composited on a half-float canvas, in Rec.709 with a 2.4 gamma, and
   the grade, tables and nodes carry what is brighter than 1 instead of clipping it
   (a table is looked up at the clipped colour and the excess added back). The
   preview and SDR files take the canvas to 8 bits, which clips at white as before;
   screen and multiply layers clip at white first, since their blends assume it.
   An HDR master reads the canvas as floats, takes it to linear light and the
   Rec.2020 gamut, and encodes PQ or HLG with diffuse white at 203 nits (BT.2408),
   into 16-bit RGB that FFmpeg turns into 10-bit ProRes with the right tags. An
   export reads log and HDR files through FFmpeg at 16 bits a channel; a clip that
   needs its pixels on the processor (plugins, background removal, a graph, noise
   reduction over time, retiming between frames) or a nested sequence stays at 8
   bits, which those stages work in. The preview keeps Windows' 8-bit decoders for
   speed. An ACES sequence goes through its Rec.709 output transform, so its HDR
   masters stop at white.
40. **A plugin's keys live in its slot.** Keys are kept beside a slot's settings, at
   seconds of the clip's source for a video effect (so trims and speed keep them on
   the same pictures) and of the timeline for an audio plugin. A video effect is set
   from them each frame; an audio chain each block of 512 frames, so its changes
   move in steps of about 11 ms. A setting with keys is changed by moving its key at
   the playhead.
41. **ACES is a pair of tables around the grade.** In an ACES sequence each clip's
   input table takes its source colour to scene light, the AP1 primaries and
   ACEScct, so the grade, the tables and the nodes work in ACEScct as Resolve's
   ACEScct grading does; the layers are composited there, and the finished picture
   goes through the ACES output transform for Rec.709 before the text is drawn.
   That transform is the fitted RRT and ODT many renderers use, close to the
   Academy's but not identical; OpenColorIO, which would give the exact one and any
   config, has no C interface to host it through.
42. **A node graph makes a clip's picture.** The graph is worked out after the clip's
   plugin effects and background removal and before its grade, so the result is an
   ordinary layer that the grade, keys, nodes and compositor treat as the clip's
   picture. It runs on the processor in float, which keeps it simple and exact and
   is fast enough at preview size; the tracks under a clip are not one of its
   inputs, since they are composited after it, so a graph brings in other files as
   Media nodes instead.
43. **Pages are layouts, not modes.** Spectrum, FX, Focus and Studio show the same
   project through the same parts (viewer, timeline, clip strip, inspector), each
   with the inspector tabs that fit it, so a page holds no state of its own beyond
   its panel sizes, and work done on one shows on the others at once. Studio keeps
   every section, as one list of sections rather than tabs (decision 53), so nothing
   has to be found on another page to finish an edit.
44. **Stills are PNG files beside the project.** A still is the preview's picture as
   it was, kept in a `.stills` folder next to the project file so the project file
   stays small and saves fast; they are read when the project's stills are first
   wanted, and go to the Recycle Bin with the project. The comparison "before the
   grade" is a second picture the worker draws from the same timeline with every
   grade, table and node left out and source colour kept, only while it is shown.
45. **Effect presets live beside the settings, not in a project.** A preset is
   for any project, so the presets are one JSON file next to `settings.txt`,
   written whenever one is kept or forgotten. A preset replaces a clip's effects
   and plugin effects, and its key, mask and transition when it has them; the
   plugin effects in it are their saved settings and state, loaded again on the
   clip as any plugin effect is.
46. **Corrections run on the processor, first.** Crop, straighten, perspective and
   lens are one inverse mapping of each output pixel to the file's picture,
   sampled bilinearly; dehaze (a dark-channel estimate through a box mean) and
   clarity (local contrast against a box mean, weighted to the middle tones) use
   summed-area tables, so their cost does not grow with their radius; spots are
   mended last, in the corrected picture's coordinates, so the viewer places them
   where they are seen. They come before plugin effects and everything after,
   which then work on the corrected picture. A clip with corrections is read at
   8 bits, as other processor stages are. Auto enhance is worked out from the
   picture the viewer shows and sets the grade, so it can be changed afterwards.
47. **A photo project is a project with one photo clip.** It keeps the timeline
   model, so every page works on it, but it opens on Focus, its canvas is the photo
   as cropped, and its export is a full-size JPEG of the frame.
48. **Stabilisation and deflicker come from one measurement.** A clip's file is
   read once, small, at its frame rate (at most 30 a second): each frame's shift
   from the one before is the least difference of the whole picture, found at a
   quarter size and refined to a fraction of a pixel, and its mean light is kept.
   Holding still is then the layer's transform moved onto the path smoothed over
   up to a second and a half either side, and enlarged by the largest move
   needed, so it costs nothing on the processor at play time; evening the light is
   a change of exposure in the grade. Both follow the source's time, so trims and
   speed keep them. Only shifts are held, not turns.
49. **Studio has one viewer in a docked frame.** Source and Program share one large
   viewer with no header, switched in the transport under it (or in the viewer's
   corner when the transport has no room); the Source monitor's file waits while
   Program is shown, and the worker draws its picture from its own timeline of the
   one file. The viewer's shape, background, scopes and mixer are in its right-click
   menu, and the program meter beside it opens the mixer.
   The frame fills the window under the top bar, edge to edge: the left panel (its
   Media and Effects tabs, and a Mixer tab while the mixer is open) on the left, the viewer with the master meter, the inspector's rail
   and the inspector (or the scopes) on the right, split by 1px rules that drag. A
   row under them holds what Media has and a chevron that folds the left panel to
   a rail, the transport, and the chevron that folds the inspector. A status bar
   at the bottom shows the last message (the recent ones behind its menu) and how
   many clips are chosen, so Studio has no floating messages. The open sides and
   the sizes are kept in the settings (`studio.panels=`, `layout.Studio=`), and so
   is the left panel's tab (`studio.left=effects`); 6.x
   drawer sizes are dropped. The timeline runs the full
   width under them, with its tools (select, blade, roll, slip, slide, text) in its
   header; what its buttons used to do is in each clip's right-click menu and keys.
   Bars that cannot fit drop their least needed controls first, the ones with keys
   of their own, and the top bar shows the pages as icons when their names do not
   fit.
50. **Sending media to a page means choosing its clips there.** A file already on
   the open sequence has its clips chosen and the playhead taken to the first; a
   file that is not yet there is put after the last clip of its track first. Bins
   are a name on each file, so a file is in one bin at most, and a file without
   one is shown with its kind. A file whose clips are on the timeline cannot be
   removed from the project until they are taken off.
51. **The installer has no `AppMutex`.** The updater runs the setup with
   `/VERYSILENT /SUPPRESSMSGBOXES`, and a mutex found in silent mode can stop the
   install. The updater's script waits for Suite to exit instead.
52. **Filmstrips come from their own thread, one atlas per file.** The first time a
   video's clip is drawn, a `suite-strip` thread opens the video (its proxy when it
   has one) and decodes small pictures of it (104 × 58 at most) at even steps, four
   a second for short videos and one every four seconds at most for long ones, in
   batches of eight, one file at a time, so a long video never holds up the
   preview's worker. Each file's pictures go into one texture, 32 across, filled as
   they come; a frame on a clip shows the picture nearest its moment of the source,
   and the file's thumbnail until that picture has come. A relink, or the file going
   missing or changing length, drops the filmstrip and the timeline asks again.
53. **Studio's inspector is sections with a rail.** Every section of the chosen clip
   is in one scrolling list, each folding by its head, with a rail of their icons
   beside it: a click or Alt and a number scrolls to one, the rail lights the one at
   the top and dots those the clip has changed, and Find a control keeps only the
   sections and rows whose names hold what is typed. The other pages keep their
   tabs; a tab chosen there is the section Studio's inspector goes to, and the
   section Studio shows is the tab they open on. Sections scrolled out of view are
   laid out but not drawn.
54. **The program has an In and an Out of its own.** Each sequence's doc keeps them,
   so undo takes them back and a nested sequence starts without them; I and O mark
   the program while no Source monitor file is open, the same frame again takes a
   mark away, and a mark that would cross the other takes that one. The ruler shows
   the part between them in teal. Play starts at the In when the playhead is outside
   that part or at its end; with Loop on (Ctrl+L, kept in the settings as
   `loop=on`) it jumps back to the In at the Out, and without it plays on to the end
   as before. Project files went to version 32 for the program marks.
55. **Studio's viewer zooms in the app, not in the project.** Auto fits the picture;
   25 % to 400 % are of the canvas's own pixels, Ctrl+wheel zooms about the pointer
   and the middle button pans, never past the picture's edges. The zoom, the pan and
   full screen (F) are the window's, not saved; the guides (thirds, safe areas, the
   centre) are kept in the settings as `guides=` with the kinds shown. A settled
   picture in Studio is drawn with as many pixels as it takes on screen, from 800 up
   to the canvas's own; while it plays or is scrubbed, and on the other pages, it
   stays at 800 on its long side. Full screen leaves the top bar and the frame out,
   and goes when Esc (before the Source monitor's Esc), another page or another
   project comes.
56. **A locked track is enforced by the doc, not the timeline.** `Track::locked` is
   checked where an edit lands: `delete` passes locked tracks over (so a ripple
   never moves them), `split`, `set_span` (and so roll, slip, slide and a pace
   change) and `settle_clip` leave their clips be, `move_to_track` refuses one as
   source or target, and `free_track`, `place_video`/`place_audio` and `add_asset`
   go on to the next unlocked track. The timeline only mirrors it: a locked track's
   clips take clicks but no drags, the blade and a media drop pass them by, its
   lane is hatched and its clips are drawn at 60 %. The lock is part of the doc, so
   undo covers it. Project files went to version 33 for the lock.
57. **A clip's end dips to a colour in the shader.** `Effects::dip` holds black or
   white and a length; the compositor mixes the layer toward that colour after its
   grade, tables and nodes and before its opacity and blend, so a dip to black over
   a white background ends black, where a fade out would show the white. White is 1,
   diffuse white, on the 8-bit and the floating-point paths alike. The preview and
   the export ask `dip_at` for the amount at the frame. Transitions in Studio and on
   FX hold In (only where a clip meets it on the left), Out (None, Black, White)
   and the picture's fades. Project files went to version 34 for the dip.
58. **A video's sound fades apart from its picture.** `VideoClip::sound_fades` holds
   the fade in and out of its sound, in seconds; the mix reads it, not the picture's
   `Effects` fades, and separating the sound gives the audio clip the same fades. A
   project from before version 35 copies its picture's fades into its sound's on
   opening, in every sequence, so it plays as it did. Sound in Studio holds Separate
   audio (or, once separated, where its sound is and Select its sound), Gain in dB
   from -40 to +12 over the clip's volume (silence reads -∞ dB, a double-click
   goes back to 0), Mute, and the sound's fades. Captions from transcript hears that
   one clip only (`spec_of_clip`, the timeline with only it, where it is) and waits
   while a transcript is being made. Project files went to version 35 for the
   sound's fades.
59. **Ducking is a gain envelope made in `voices()`.** A video or audio clip's `duck`
   (Off, or down to -6, -12 or -18 dB) is turned into one envelope a hundredth of a
   second apart, shared by the voices that duck as far: the key is the clips that do
   not duck, their peaks summed each step and heard above -40 dBFS, and the gain
   goes down over 50 ms, holds 250 ms after the key stops and comes back over 400 ms.
   The voice multiplies its gain by the envelope at the timeline frame, so playback,
   the remix and the export hear the same ducking, and a nested sequence's voices
   take the outer clip's duck. Sound in Studio holds "Lower under other audio" as a
   dropdown under its label. Project files went to version 36 for ducking.
60. **A clip is normalized through the mix's own measure.** Normalize sends
   `AudioAsk::Measure` the timeline with only that clip at its file's own loudness
   (`spec_of_clip` with `unity`: the clip, its track and the master at 1, unmuted,
   no bus), and remembers the clip with that timeline's sound fingerprint. The
   measure that comes back with the same fingerprint sets the clip's volume to reach
   the target (-14, -16 or -23 LUFS, the export's targets too) short of -1 dBFS and
   within the gain slider's -40 to +12 dB; any other measure is the mix's, for the
   export dialog. The target is a setting (`loudness.clip=`), not the project's, and
   the button waits while a clip is measured.

## Known limits

- The blur and sharpen work in the layer's own pixels, so they look slightly
  different at the preview's size and the export's.
- A look-up table's domain is taken as 0 to 1. Every kind is turned into one 3D table
  the shader samples: 1D tables and `.csp` shapers are baked into a 33-point cube.
- A file's sound is decoded whole into memory the first time it is needed.
- A reversed clip plays backwards by seeking to each frame, so its preview is slow;
  its export is right. Sound at another speed changes pitch.
- Each picture is read back from the graphics card, for the preview and for the
  encoder alike.
- Files are read by Windows' decoders, not FFmpeg yet.
- Relinking finds a file the user points at; it does not search the disk.
- Undo keeps the last 200 steps of each open project, in memory; closing a tab
  forgets them.
- Files cannot be dragged in from Explorer; they come from the PC button, the command
  line, a second start or Kaleido.
- A hand-over carries at most 64 KiB of paths: a second start leaves out the paths
  that do not fit, and of a larger message Suite keeps the whole paths that fit and
  drops the rest.
- Video exports need a hardware encoder; there is no software one. Pictures, sound and
  still frames do not.
- HEVC and AV1 files are read by Windows' decoders: without Microsoft's codec
  extensions they show no picture.
- The colour space is Rec. 709 SDR only.
- Text has one face, Segoe UI, regular or bold, drawn with GDI.
- Sound plays on the default output device only.

## Look

Suite keeps Kaleido's look, so the two read as one family. The rules, from Kaleido's
DESIGN.md, in `crates/app/src/kit.rs` and `suite.rs`:

- **One scale.** The window zooms its content by one factor, fitted to the design
  size (`DESIGN`, 1600 × 1000, in `main.rs`, through `zoom_for`): a larger window
  shows the same layout larger, never more or fewer things.
- **Flat fills, smooth edges.** Surfaces are flat rounded rects, which epaint smooths
  and snaps to pixels like the outline on them. No mesh fills under an outline: their
  edges are left jagged, which shows on a small window. Outlines are never thinner
  than one screen pixel (`kit::outline`).
- **Studio's colours on every page.** The wall's greys, text and teal are Studio's
  tokens (`kit::studio`): teal is what is on or chosen, red is what went wrong, and
  the one white fill is a page's main button (`kit::PRIMARY`: Export, Continue, Send
  to Studio).
- **Alpha borders.** Outlines are white at a low alpha (`kit::BORDER`, `BORDER_HI`,
  `BORDER_HOT`), so one reads the same on the page, a panel or a picture.
- **Concentric corners.** A shape inside another has the outer radius minus the gap
  between them.
- **Higher is lighter.** Page `#171717`, panel `#252525`, chips `#303030` to
  `#383838`, dialogs `#252525` (`MODAL`) with lighter rows and buttons in them, popups,
  menus and tooltips `#2b2b2b` (`FLOAT`). Wells,
  things you type or drag in, are darker than what holds them. No glow for depth.
- **Masked edges.** Outside Studio, a row or list that goes on past what is shown
  fades out at that edge (`kit::fade`, `kit::fade_scroll`) instead of cutting a card
  in half.
- No rail bars outside Studio: nothing marks a row or a panel with a bar on its edge,
  and nothing marks the open page or tab with an underline. What is open or chosen is
  framed: a lighter fill and a 1.5 px teal outline round the whole button.
- The top bar draws in Studio's skin on every page.
- The pages sit in the middle of the top bar, the page's name on its left and the
  project and Export on its right; each page has one place in the window.
- Timeline clips are filmstrips on every page that shows the timeline (Studio and
  FX); the Studio section below says how they are drawn.
- Labels in spaced capitals, numbers in Bahnschrift, icons from Segoe MDL2 Assets.
- The icon is the optics lens: a polished barrel and domed glass with a kaleidoscope of
  coloured glass behind it, Kaleido's lens drawn as a finer optic. Each Windows icon
  size is drawn at its own size, from a simpler master at 64 px and below. It is the
  one place with a full spectrum. Sources in `reference/logo`.

### Studio

Studio has its own skin (`kit::studio`, switched on by `kit::set_skin` for the Studio
page and the top bar); Home, Media, Spectrum, FX and Focus keep the wall's shapes
above, in Studio's colours.

- **Teal is on.** Teal (`#3fb8a5`) marks what is on, chosen or live. Red stays the
  colour of missing media, errors and an overloaded meter, as on every page.
- **Flat, square, full bleed.** Panels fill the window under the top bar edge to edge,
  without corners or gaps, and 1 px `#333` rules part them. Controls have a 2 to 3 px
  corner, tool cells 4.
- **Underlines and bars mark what is open.** The open tab and the selected segment
  carry a teal underline; the inspector rail marks its open section with a teal bar
  on its edge and its changed sections with teal dots.
- **No masked fades.** Lists in Studio stop at their edge and show a thin scroll bar.
- **Mono numbers.** Values, timecodes, counts and the status cells are in Cascadia
  Mono; labels in Segoe UI, section heads in spaced semibold capitals.
- **The viewer has no header.** The picture sits in a darker well with no title or
  controls over it; the chosen clip shows a teal box with square corner handles, and
  the guides are thin white lines and dashed safe areas. Beside it, the program meter
  is a dB scale from 0 to -48 with two bars, teal up to -6, amber to -1 and red
  over, clip lights on top and the level under "L R".
- **The transport is one row under the viewer.** The timecode in mono, bright, then
  the length dim; painted cells in the middle (mark in, start, step back, play, step
  forward, end, mark out, then loop, teal while on); on the right the viewer's zoom
  ("Auto"), the guides and full screen. The rows either side of it hold what Media
  has and how many sections the inspector has and changed, each with its folding
  chevron.
- **The timeline is flat** (on FX too): 55 pt lanes split by 1 px rules, the chosen
  clip's lane a shade lighter, a locked track's lane hatched, a 2 px rule above the
  first audio track, 112 pt track heads (name, eye or speaker, padlock), a mono ruler labelled every step that leaves 110 pt, a teal playhead with a
  pentagon head, and a scroll bar across the full width.
- **The timeline's toolbar holds the editing actions** (on FX too): the select and
  blade cells in a dark well (the rarer tools behind the select cell's right-click),
  the snap magnet with its menu, split, join and marker, Add text with its presets,
  Find beats, Lay shots on beats on every 1 to 16 beats, and on the right Graph,
  zoom out, a zoom slider, zoom in and fit, parted by 1 px rules. Graph grows the chosen
  video clip's track by 96 pt for its keyframe curves (across, down, scale, rotation,
  opacity in muted colours, the one edited in teal, picked in its head).
  Glyphs Segoe MDL2 lacks are painted (`kit::studio::glyph`).
- **Clips are filmstrips.** A video or photo is a row of 16:9 frames from its left
  edge, over a sage waveform band when it plays its own sound; a sound clip is all
  waveform on slate, grey when muted; a title is flat violet, a nested sequence flat
  slate. Every clip carries its name on a dark plate at its top left, a teal outline
  when chosen, red when its file is missing, and teal marks for beats, keyframes
  and transitions.
- **The media panel is a table.** Strong tabs (MEDIA, EFFECTS) in spaced capitals with
  their counts and a teal underline on the rule; under them a search well, import, the
  list and grid switch and a "more" menu; filter chips with a thin grey underline;
  then one 32 pt row a file (picture, name, uses, length, format), the chosen ones a
  teal-grey, over a dashed drop zone that names the import key. The EFFECTS tab is
  the FX library flat: a search well, chips for its sections, one 30 pt row an item
  with its section's name at the right. The mixer opens as a third tab, MIXER, with
  a × that closes it; the folded panel's rail opens any of the three.
- **The inspector is one list of sections.** A 29 pt rail of section icons beside it
  (a teal bar on the one at the top of the list, teal dots on the changed ones, the
  scopes at its foot); over the list the clip's icon, name, track, In and length,
  and the Find a control well with its "/" key chip; each section a 31 pt head
  (chevron, spaced capitals) over its rows: sliders with the label above and the
  mono value at the right, teal checkboxes, segments with a teal-tinted chosen cell,
  dropdowns, and buttons as wide as their labels, dashed while they cannot be used.
- **The status bar says what happened.** The last message (red for an error, faint
  once it is old) after a menu of the recent ones, and how many clips are chosen at
  the right.

## Layout

```
Kaleido Suite/
  .cargo/            links the C runtime statically, fetches git through the git CLI
  crates/media/      kaleido-suite-media: effects, playback, export
  crates/app/        kaleido-suite: the window, projects, host window, updater
  installer/         Inno Setup script, third-party licence notices
  tools/             release.ps1 (version, tests, build, installer, commit, GitHub Release),
                     third-party-notices.ps1
  reference/logo/    the icon's drawings, full size and the small master
```

Installers are not kept in the repository: `tools/release.ps1` builds them and, with
`-Publish`, publishes each as a GitHub Release of `inspectsoftware/Kaleido-Suite`,
which is where the updater finds them.

## What comes next

`REQUIREMENTS.md` is the project's feature list, with the state of every item.
`ROADMAP.md` is the order of work, from a CapCut-level editor to a DaVinci Resolve-level one.
