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

## Projects

- [x] Several projects at once, one tab each, each with its own media bin, timeline,
      playhead and export settings: new, switch and close
- [ ] Saving projects and opening them again: today closing Suite loses them

## Media

- [x] Import videos, photos and audio from the PC, several at once
- [x] A thumbnail for each file in the bin, with a video's or a sound's length and a
      photo's size
- [~] Files from Kaleido: Kaleido's Library hands files to Suite ("Open in Kaleido
      Suite"), or starts it with them, and they go into the open project's bin. Suite
      takes them on the command line and from a running copy's host window; the
      Kaleido release with the button is not out yet
- [x] One copy at a time: a second start hands its files to the first
- [ ] Drag and drop from Explorer

## Timeline

- [x] Three tracks: text (T1), video and photo (V1), detached audio (A1)
- [x] Drag media from the bin onto the timeline
- [x] Move a clip, trim either edge
- [x] Split at the playhead (S)
- [x] Detach a video's sound onto A1
- [x] Delete the selected clip (Del)
- [x] Video clips never overlap: a clip put over others overwrites them, which are
      trimmed, split or removed where it covers them
- [x] A text clip at the playhead
- [x] Zoom

## Preview

- [x] The timeline's picture at the playhead, with colour, effects and text
- [x] Playing with sound (Space), the pictures following the sound's clock
- [x] Save the picture under the playhead as a PNG

## Inspector

- [x] Colour: brightness, contrast, saturation, temperature, exposure, and reset
- [x] Effects: grayscale, sepia, vignette, blur, sharpen, fade in, fade out, and reset
- [x] Text: the words, size, colour, bold, left, centre or right, position, opacity,
      and a box behind it
- [x] Sound: volume and mute of a video clip and of an audio clip

## Export

- [x] MP4 and MOV
- [x] H.264, HEVC and AV1, each offered only if the PC has a hardware encoder for it
- [x] Resolution: Source, 4K, 1440p, 1080p, 720p, 480p
- [x] Frame rate: 24, 25, 30, 50, 60, 120 fps
- [x] Bit rate: Lower, Recommended, Higher or typed in; variable or constant; the size
      the file will come to
- [~] Colour space: Rec. 709 SDR only
- [x] A still frame as PNG or JPEG
- [x] The sound alone, as a 48 kHz stereo WAV, when video is turned off
- [x] The export folder, chosen and kept for the next run; Downloads by default
- [x] Progress, and cancel, which leaves no file

## Running

- [x] Updates from GitHub Releases, asked before they are installed
- [x] Installs for the current user, without an administrator prompt
- [~] Builds from a clone of this repository: the engine commit it pins (Kaleido
      a2c96a6, the offline video writer) is not on Kaleido's `main` yet, so until it
      is Suite builds only against a Kaleido checkout that has it
