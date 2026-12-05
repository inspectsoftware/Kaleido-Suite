# Kaleido Suite requirements

Kaleido Suite's feature list, with the state of each item. `DESIGN.md` says how things
are built; this file says what must exist. The items marked done were built and checked
while Suite was a view of Kaleido's window, and carried over when it became a program
of its own.

Marks: `[x]` done and checked, `[~]` partly there (the note says what is missing),
`[ ]` not started. Update a mark in the same change that lands the feature.

## Rules

- **Nothing changes the files it was given.** An edit is a list of clips with their
  settings; only an export makes a new file.
- **Do not promise what the machine cannot do.** Offer codecs from what this PC's
  hardware encoders really support, not from a fixed list.
- **What is seen is what is exported.** The preview and the export draw with the same
  code.

## Pages

- [x] Six pages on the same project, selection and playhead, centred in the top bar
      and switched with a click or Shift+1 to 6: Home, Media, Studio (the whole
      editor), Spectrum (colour, with the scopes and a strip of the timeline's clips),
      FX (effects and node compositing over the full timeline) and Focus
      (corrections, with the clip strip). The open page is framed, never underlined
- [x] The top bar: the page's name and a line about it, the project switcher (switch,
      new, open a photo, open a saved project, rename, close), undo and redo, the
      export queue's progress, and Export for every page
- [x] Home: the program drawn as an exploded blueprint whose page key opens each
      page; the open project with Continue, the recent projects with their pictures,
      New, Photo and All projects; what is new, this session's exports, and the
      settings (export folder, snapping, proxies, shortcuts, updates)
- [x] Media as a page of its own: every file as a picture (a waveform for sound) with
      its length, kind, size on disk and where it is on the sequence, under its bin;
      filters for kind, not used yet and missing; search; sorting by bin, name,
      length or kind; Ctrl+click to choose several, and a bar that sends the chosen
      files to Studio, Spectrum, FX or Focus; double-click opens one in the Source
      monitor; right-click opens, sends, moves to a bin, relinks, shows its folder or
      removes it
- [x] Each page keeps its own panel sizes, and the page open at closing comes back
- [x] Spectrum: copy a clip's grade (its wheels, curves, tables and nodes) and paste
      it onto the clips chosen in the strip (Ctrl+click for more) or onto every
      clip; a dot marks graded clips
- [x] Spectrum: stills of the viewer kept with the project, and a wipe in the viewer
      between the picture and a still or the same frame before the grade
- [x] FX: a library of every look, effect, transition, text motion, plugin effect
      and preset, given to the chosen clips by a click or to one clip by dragging it
      onto the timeline; the node board as wide as the timeline, in its place
- [x] The effects library in Studio, searched and chipped, dragged onto clips
- [x] Effect presets: a clip's effects, plugin effects, key, mask and transition kept
      under a name beside the settings, and given to other clips from the library
- [x] Focus: a photo opened as a project of its own (Open a photo), on the Focus
      page, its canvas the photo as cropped and its export a full-size JPEG
- [x] Focus: crop, straighten (enlarged so no corner is empty), upright and level
      perspective, and lens distortion; on photos and videos alike
- [x] Focus: Auto enhance (levels, contrast and white balance from the picture),
      clarity and dehaze
- [x] Focus: spots healed or cloned with a click in the viewer, their sources dragged
      into place
- [x] Focus: stabilisation and deflicker, from the clip's motion and light measured
      once: the picture moved back onto its smoothed path and enlarged just enough
      to hide its edges, and each frame's exposure brought to the light around it
- [ ] Focus: AI upscaling (Real-ESRGAN through ONNX Runtime; its model is a download
      not yet agreed)
- [x] Studio's inspector: one scrolling list of sections (11 for a video) with an
      icon rail (Alt+1–9), the clip's name, track, In and length, Find a control (/),
      and how many sections were changed
- [x] Studio: the media panel, the viewer and the inspector docked side by side,
      each side folding with a chevron in the row under it, a status bar with the
      last message and the selection, and the timeline across the full width
- [x] Clips drawn as filmstrips: the name on a dark plate, a row of frames, and the
      clip's own sound as a waveform under them; chosen clips outlined in teal,
      missing ones in red
- [x] Timeline tools in its toolbar: select and blade (click to cut) shown; roll,
      slip, slide and text (click to put a title) by key or the select cell's
      right-click menu, the select cell then showing the tool; keys V, C, N, Y, U and T
- [x] A right-click menu on every clip: split, delete, ripple delete, detach its
      sound, hold a frame, copy and paste its grade, open it in Spectrum, FX or Focus,
      and show its file in Media
- [x] Right-click menus on the rest too: projects on Home (continue, open, rename,
      show the folder, move to the Recycle Bin), the viewer (save the frame, keep a
      still, scopes, export), the clip strip (copy and paste a grade, open in a page,
      show in Media), the library (give to the chosen clips, forget a preset) and
      graph nodes (make it the output, take it away)
- [ ] An audio page

## Projects

- [x] Several projects at once, each with its own media bin, timeline, playhead and
      export settings: new, switch and close from the project switcher
- [x] Projects save themselves: an open project that changed is written to its own
      file within a second, safely, with no Save button; an empty one gets no file
- [x] The tabs open at closing come back at the next start
- [x] The Projects window: every saved project, newest first, opened in a tab or moved
      to the Recycle Bin
- [x] Rename a project by double-clicking its tab
- [x] Undo and redo (Ctrl+Z, Ctrl+Shift+Z or Ctrl+Y, and buttons), 200 steps; a drag or
      a slider held is one step
- [x] Relink media that moved or was deleted: a missing file shows in red in the bin
      and on its clips, and finding it also finds the other missing files that are
      in the same folder under their old names
- [x] Project files keep a version, and a file from an older Kaleido Suite is brought
      up to date when it is opened

## Media

- [x] Import videos, photos and audio from the PC, several at once
- [x] A thumbnail for each file in the bin, with a video's or a sound's length and a
      photo's size
- [~] Files from Kaleido: Kaleido's Library hands files to Suite ("Open in Kaleido
      Suite"), or starts it with them, and they go into the open project's bin. Suite
      takes them on the command line and from a running copy's host window; the
      Kaleido release with the button is not out yet
- [x] One copy at a time: a second start hands its files to the first
- [x] Drag and drop from Explorer: files, or folders (the media directly in them),
      with a hint while they hover; other files are left out
- [x] Studio's media panel: search, kind chips, a table with uses, length and format,
      list or grid, drop zone
- [x] Ctrl+I imports

## Timeline

- [x] Any number of video, audio and text tracks, added with the + over the track
      heads and removed when empty from a head's right-click menu; each can be hidden
      or muted by its head, and an audio track's volume set from that menu
- [x] Lock a track by the padlock on its head: its clips can still be chosen, but
      not moved, trimmed, cut or deleted, and nothing new lands on it (a drop on it
      is refused; a three-point edit, a nest or a new text clip goes to the next free
      track); its lane is hatched and its clips drawn faded
- [x] Video tracks above the main one are overlays: a clip on a higher track is drawn
      over the ones below
- [x] A magnetic main track (V1): its clips follow one another from the start with no
      gaps, a clip dropped or moved on it goes into the gap nearest the pointer, and
      a trim or delete on it closes up the clips after
- [x] Drag media from the bin onto the track under the pointer, or onto a new track
      when that time is taken there; a double-click opens it in the Source monitor
- [x] Move a clip in time and onto another track of its kind, trim either edge
- [x] Snapping: dragged edges catch other clips' edges, the playhead, markers and
      beats; the magnet in the timeline's toolbar turns it off, and its menu chooses
      whether clip edges, the playhead, markers and beats are caught
- [x] Select several clips with Ctrl or Shift and a click, or all with Ctrl+A; move or
      delete them together
- [x] Ripple delete (Shift+Del): the clips after each deleted one move up to close
      the gap
- [x] Frame-exact: each timeline has a frame rate (the first video's, 23.976 to 120),
      and moves, trims, splits and the playhead land on its frames; the arrow keys step
      one frame, Home and End go to the first and the last
- [x] Split at the playhead (S)
- [x] Join two pieces of one shot: the toolbar's join merges the chosen clip with the
      next one where the cut between them changes nothing
- [x] Separate a video's sound onto an audio track with room for it ("Separate
      audio"), and choose it again from the video ("Select its sound")
- [x] Delete the selected clips (Del)
- [x] Shortcuts act only without Ctrl, Alt or Shift held, so Ctrl+S or Ctrl+Z never
      splits or deletes
- [x] Clips on a track never overlap: a clip moved over others on its track
      overwrites them, which are trimmed, split or removed where it covers them
- [x] A text clip at the playhead from the toolbar's Add text: a title, a lower third
      or a caption
- [x] Zoom: out and in, a slider, and fit the whole timeline, keeping the playhead
      where it is on screen

## Professional editing

- [x] Roll (Alt and a drag on a cut), slip (Alt and a drag on a clip) and slide (Ctrl,
      Alt and a drag on a clip), each keeping the rest of the track in place and every
      clip within its source
- [x] Timecode: the playhead as hours, minutes, seconds and frames, with drop frames at
      29.97 and 59.94
- [x] J, K and L: play backwards or forwards at 1, 2, 4 or 8 times, and stop; normal
      forward play is heard, the rest is silent
- [x] Markers on the timeline (M), snapped to; Up and Down step through the clip
      edges and markers
- [x] Program In and Out (I, O) and loop playback (Ctrl+L): the marked part shows on
      the ruler, play starts at its In, and Loop plays it, or the whole timeline,
      over and over
- [x] A program meter beside the viewer (dB scale, peak hold, clip lights): the mix
      while it plays, the Source monitor's file where it is shown; a click on the
      lights clears them, anywhere else opens the mixer
- [x] A Source monitor: a double-clicked file in Media or the bin shows in Studio's
      one viewer, switched with Program in the transport under it, with its own scrub
      bar, In (I) and Out (O) marks
- [x] Three-point editing: the marked part (all of it without marks) inserted at the
      playhead (,), put over what is there (.), or appended, on the track of the
      selected clip or on V1 or A1
- [x] Several sequences a project, sharing its media bin, each with its own undo
      steps, picked from the list over the track heads
- [x] Nested sequences: the selected clips become a sequence of their own, played by
      one clip in their place; it is graded, moved and faded as one picture, its sound
      mixed in, and a double-click opens it
- [x] Proxies: lighter copies of the videos (their own size up to 540 lines, H.264),
      made in the export queue with the PC's encoder and kept in the data folder's
      Proxies; the preview draws from them while "Use proxies" is on, and exports and
      sound always use the files themselves
- [x] Panels sized by dragging the gaps between them (a double-click puts one back),
      kept for the next run; they cannot be moved to other places yet
- [x] Shortcuts of one's own: every command listed in the Shortcuts window (the
      keyboard button), rebound by clicking it and pressing the keys, a key taken from
      the command that had it, reset all; kept in the settings
- [x] Scopes: a luma waveform, a vectorscope and an RGB histogram of the picture at
      the playhead, in place of the inspector (in Studio, from the foot of the
      inspector's rail or the viewer's right-click menu)
- [x] Loudness: the mix measured as streaming sites and broadcasters do (EBU R128,
      integrated, with its peak), and an export brought to -14, -16 or -23 LUFS without
      passing -1 dBFS, and one clip brought to -14, -16 or -23 LUFS from its Sound
- [x] A mixer in Studio's left panel, opened from the meter beside the viewer: a strip for each video track's sound and
      each audio track with a level meter, fader and mute, sent to the master or a bus
      (Dialogue, Music, Effects or one of one's own) with a fader and mute of its own,
      and a master fader; the export hears them
- [x] ProRes 422 HQ and DNxHR HQ masters, with 24-bit sound, written by FFmpeg
- [x] EDL (CMX 3600, the main track and the first audio track) and OpenTimelineIO
      (every video and audio track, with gaps and markers), for other editors
- [x] Multicam: selected video clips become the angles of one clip, lined up by their
      sound (or by where they were when a file has none); 1 to 9 or the inspector cut
      to an angle at the playhead, and the cuts can be trimmed like any others

## Preview

- [x] The timeline's picture at the playhead, with colour, effects and text
- [x] Layers: each video or photo clip has a position, scale, rotation, opacity and
      blend (normal, add, screen, multiply), set in the Layer tab or by dragging it in
      the preview, and fades show what is under it
- [x] On the picture, the chosen clip's box: drag inside to move it, a corner to scale it
      (about its middle; Shift holds the scale to steps of 5 %)
- [x] Viewer zoom and pan in Studio: Auto fits the picture, or 25 % to 400 % of its own
      pixels from the transport; Ctrl+wheel zooms about the pointer, the middle button
      pans, a double-click on the zoom fits again; a still picture is drawn with as many
      pixels as it takes on screen, up to the canvas's
- [x] Guides over the picture: thirds, safe areas (90 % and 80 %, dashed) and the centre,
      turned on from the transport and chosen from its menu (with the canvas's Shape and
      Background); kept between runs
- [x] The viewer full screen (F): only the picture and the transport; Esc or F leaves it,
      and so does another page or another project
- [x] Canvases: the source's shape, 16:9, 9:16, 1:1 or 4:5, over a black, white or
      blurred background (the bottom picture, stretched and blurred)
- [x] Drawn on the graphics card through Direct3D 11, the same for the preview and the
      export: three full-HD layers with a blurred background take about 7 ms a frame
- [x] Files Windows cannot read (MKV, WebM, MXF, ProRes, DNxHR, HEVC or AV1 without
      Windows' extensions, Opus, AIFF and more) read through FFmpeg's LGPL tools,
      bundled beside the app: their length, size and rate, a thumbnail, their
      pictures and their sound
- [x] Playing with sound (Space), the pictures following the sound's clock
- [x] The sound is mixed as it plays: a change of volume, a mute, a fade or a trim is
      heard at once, without stopping
- [x] Save the picture under the playhead as a PNG (the camera button)

## Inspector

- [x] Colour: brightness, contrast, saturation, temperature, exposure, and reset,
      worked out on the graphics card with the effects
- [x] Filters: Vivid, Warm, Cool, Faded, Mono, Noir and Vintage
- [x] Look-up tables on any video or photo clip, at a strength of their own: `.cube`
      (3D or 1D), `.3dl`, Cinespace `.csp` with its shapers, `.spi3d` and `.spi1d`
- [x] Colour wheels: lift, gamma and gain, each a wheel to push the colour (a
      double-click centres it) and a slider for all three channels
- [x] Curves: master, red, green and blue, each shaped by points (a click adds one,
      a drag moves it, a double-click takes it away), smooth without overshooting
- [x] Colour nodes: up to three after the clip's own grade, each with its own wheels
      and curves, in series or parallel to the one before, each to switch off
- [x] Qualifiers: a node takes only the colours in a hue, saturation and luma range,
      with a soft edge; its mask can be shown in the viewer
- [x] Windows: a circle or rectangle, placed, sized, turned, soft-edged, or the
      outside of it
- [x] Tracking a window to what it covers: from the playhead forwards and back
      through the clip, by matching its patch frame to frame; tracking again or
      stopping it at any time
- [x] Source colour: Sony S-Log3, Panasonic V-Log, ARRI LogC3, HDR PQ and HLG
      clips turned into Rec.709 before the grade, highlights rolled off
- [x] HDR delivery: Rec.2100 PQ or HLG ProRes 422 HQ masters in 10 bits, tagged
      Rec.2020, written by FFmpeg, with white at 203 nits
- [x] HDR highlights above diffuse white: the layers are composited in floating
      point, log and HDR footage is read at 16 bits for an export, and an HDR master
      keeps what the file or the grade puts past white, up to 10,000 nits for PQ;
      SDR outputs roll an HDR file's highlights off as before
- [x] ACES: a sequence can be graded in ACEScct, every clip brought in from its source
      colour, and shown through the ACES output transform for Rec.709 (the widely
      used fitted RRT and ODT, not the Academy's exact one)
- [ ] OCIO configurations: OpenColorIO has no C interface to host it through
- [x] Keying: green or blue screen, any other colour, or the dark (or bright) parts,
      with tolerance, softness and spill removal; what is kept can be shown in grey
- [x] Masks: a layer shown only inside (or outside) a circle or rectangle, placed,
      sized, turned and soft-edged
- [x] Compositing as a graph of nodes (Fusion's way), in the Graph tab: the clip's
      picture, solids and other files as sources; transform, blur, glow, grade, key
      and mask; merges with blend modes; wired by dragging, its output the clip's
      picture
- [x] Slow motion between frames: the nearest frame, the two around it blended, or
      optical flow (block motion, both frames moved to the moment and mixed)
- [x] Effects: grayscale, sepia, vignette, blur, sharpen, fade in, fade out, and reset
- [x] Noise reduction: within a frame (edges kept) and from frame to frame where the
      picture holds still
- [x] Text: the words, font, size, colour, bold, left, centre or right, position,
      opacity, a box behind it, an outline of any width and colour, and a shadow
- [x] Text motions: each text clip comes on and goes off with a fade, a rise, a pop or
      a typewriter, over a length of its own
- [x] Keyframes: a layer's position, scale, rotation and opacity animated between
      keyframes, eased or linear, added and removed at the playhead, stepped through,
      and shown as marks on the clip; they stay with the picture when it is trimmed,
      and are edited as curves in the timeline (Graph): a key dragged across moves it,
      up or down sets its value, and a right-click makes it linear, smooth or gone
- [x] Transitions between two clips that meet on a track: dissolve, fade through,
      wipe and slide, over a length of their own, centred on the cut, and a clip's
      end dipped to black or white
- [x] Sound: volume and mute of a video clip and of an audio clip, and the volume of
      each audio track; gain in dB (-40 to +12, a double-click back to 0), fades on a
      video's own sound apart from its picture
- [x] Ducking: a clip lowered under other clips' sound, a little (-6 dB), halfway
      (-12 dB) or a lot (-18 dB), such as music under a voice ("Lower under other
      audio" in Sound)
- [x] Speed: any video or audio clip at 0.1× to 8×, keeping the part of its source it
      plays (its length changes), played backwards, or shaped by a speed curve (ramp
      up, ramp down, montage, hero, bullet); the sound changes pitch with it
- [x] Freeze frame: the picture under the playhead held for two seconds between the
      two halves of its clip
- [x] Waveforms on audio clips and under video clips with sound
- [x] Beat marks: a song's beats found on the PC (its tempo from 60 to 180 beats a
      minute, the grid placed on its onsets), marked on its clips, and snapped to;
      found in a video's sound too, and shots laid or cut on every 1–16 beats (Lay
      shots on beats)
- [x] Captions from speech, on the PC: whisper.cpp's own tool (bundled), its base
      speech model downloaded once, the timeline's sound heard in any language, or
      from one clip, the lines laid on a text track of their own, low in the picture
- [x] Background removal: only the people in a clip shown, by a portrait-matting
      model (MODNet, downloaded once) run through ONNX Runtime on the PC, over
      whatever is under the clip
- [x] Every sound track of a file: a video's sound plays them all, and detaching it
      puts each on an audio track of its own (a Kaleido recording's microphone and
      desktop sound)

## Plugins

- [x] CLAP audio effects: found in the usual CLAP folders, added from
      the mixer, switched off or taken out, every setting a slider; heard while
      playing, measured for loudness, and in every export
- [x] A plugin's own window (CLAP and VST3), opened from its row in the mixer: what is
      turned there is heard and copied into its settings, and what it keeps of itself
      is saved in the project when the window closes
- [x] Effects on single tracks and buses: a track's plugins, then its bus's, then the
      master's; every chain hears every block, so echoes and reverbs ring out
- [x] VST3 audio effects, beside CLAP in the same chains: found in the usual VST3
      folders (files and bundles), each parameter a slider from 0 to 1
- [x] frei0r video effects on clips: found in `FREI0R_PATH` and the folders frei0r,
      Shotcut and Kdenlive install them in; numbers, switches, colours and positions
      as sliders; run on the clip's pictures before its grade, in order
- [x] OpenFX video effects on clips, in the filter context: bundles found in the OFX
      folder, the effect picked when a bundle holds several, numbers, switches,
      choices, colours and points as sliders, 8-bit or float pictures as the effect
      asks
- [x] Animated plugin settings: every setting of a clip's video effect (OpenFX and
      frei0r alike, by the clip's source time) and of an audio plugin (by the
      timeline's time) can have keys, set with the diamond beside it
- [ ] OpenFX overlays drawn in the viewer, custom interfaces, and the general
      context's extra clips

## Export

- [x] MP4 and MOV
- [x] H.264, HEVC and AV1, each offered only if the PC has a hardware encoder for it
- [x] Resolution: Source, 4K, 1440p, 1080p, 720p, 480p, as the canvas's short side
      (1080p of a 9:16 canvas is 1080 × 1920)
- [x] Frame rate: 24, 25, 30, 50, 60, 120 fps
- [x] Bit rate: Lower, Recommended, Higher or typed in; variable or constant; the size
      the file will come to
- [~] Colour space: Rec. 709 SDR only
- [x] A still frame as PNG or JPEG
- [x] The sound alone, as a 48 kHz stereo WAV, when video is turned off
- [x] The export folder, chosen and kept for the next run; Downloads by default
- [x] Progress, and cancel, which leaves no file
- [x] Exports run in the background, one after another, while editing goes on; the
      Exports list in the top bar shows each one's progress, lets it be cancelled and
      shows the finished file; queued exports never share a name; closing Suite waits
      while one runs
- [x] Presets: YouTube 1080p, YouTube 4K, TikTok, Reels and Shorts (9:16), Instagram
      square (1:1), a small 720p file and an HEVC master; the dialog shows which preset
      its settings are
- [x] An export never replaces a file: when the name is taken it becomes
      `name (2).mp4`, and the dialog shows the name it will use
- [x] A clip that cannot be decoded (a missing file, a codec Windows lacks) stops the
      export with its name, instead of exporting black frames or silence

## Running

- [x] Updates from GitHub Releases, asked before they are installed
- [x] Installs for the current user, without an administrator prompt
- [~] Builds from a clone of this repository: the engine commit it pins (Kaleido
      0f00546, the offline video writer) is not on Kaleido's `main` yet, so until it
      is Suite builds only against a Kaleido checkout that has it
