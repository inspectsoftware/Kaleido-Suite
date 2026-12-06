# Contributing to Kaleido Suite

Kaleido Suite is a Windows-only program. Everything below runs on Windows 10 or 11; video
export needs a graphics card with a hardware video encoder.

## Build

You need Rust 1.95 or later (stable, `x86_64-pc-windows-msvc`), the Visual Studio C++
build tools, a Windows SDK, and Git on `PATH`.

```
cargo build -p kaleido-suite               # debug build of the app
cargo build --release -p kaleido-suite     # target\release\kaleido-suite.exe
```

Debug builds compile the dependencies, the engine and `kaleido-suite-media` with
optimisations (see `Cargo.toml`): unoptimised, the preview cannot keep up.

ONNX Runtime (from Microsoft's NuGet package) and the MODNet model the cut-out test
uses are fetched into `third_party\onnxruntime` and `third_party\models` by
`tools\fetch-onnxruntime.ps1`.

whisper.cpp's tools are fetched into `third_party\whisper` by
`tools\fetch-whisper.ps1` (add `-Model` for the tiny speech model the caption test
uses).

FFmpeg's LGPL build is fetched into `third_party\ffmpeg` (ignored by git) by
`powershell -ExecutionPolicy Bypass -File tools\fetch-ffmpeg.ps1`; the release script
does it too. Without it the app still runs and reads what Windows reads, and the
FFmpeg tests skip themselves.

The installer needs Inno Setup 6: after a release build, run
`tools\third-party-notices.ps1` and then `ISCC.exe installer\kaleido-suite.iss`. You
only need it to test the installer itself.

When you add, remove or update a dependency, run
`powershell -ExecutionPolicy Bypass -File tools\third-party-notices.ps1` and commit the
new `installer\third-party\THIRD_PARTY_NOTICES.txt` with the change.

## Kaleido's engine

Video is read and written by `kaleido-engine`, from the
[Kaleido](https://github.com/inspectsoftware/Kaleido) repository, pinned to one commit
in `crates/media/Cargo.toml` and `crates/app/Cargo.toml`:

```toml
kaleido-engine = { git = "https://github.com/inspectsoftware/Kaleido", rev = "<full 40-hex sha>" }
```

Both name the same pin. Use a full SHA (with a short one Cargo fetches every branch and
tag), or `tag = "v<version>"` once a Kaleido release holds what Suite needs. Cargo
fetches it through the git CLI (`.cargo/config.toml`), so your git credentials apply.

A change to the engine is made in the Kaleido repository first. To build Suite against
your Kaleido checkout meanwhile, put this in `.cargo/engine-local.toml`, which
`.gitignore` keeps out of the repository:

```toml
[patch."https://github.com/inspectsoftware/Kaleido"]
kaleido-engine = { path = "../Kaleido indev/crates/engine" }
```

The path is relative to this folder; point it at your checkout. Then pass it to each
cargo command:

```
cargo --config .cargo/engine-local.toml test --workspace
```

Do not put the patch in a `.cargo/config.toml` above both repositories: Kaleido would
then warn about an unused patch on every build.

**`Cargo.lock` must not be committed with the patch in it.** The patch rewrites the
`kaleido-engine` entry to your local path. Before you commit, run any cargo command
without the patch (`cargo build --workspace`), which puts the entry back, and check
that it reads `source = "git+https://github.com/inspectsoftware/Kaleido?rev=…"`. Do not
`git checkout Cargo.lock` instead: that also undoes a real dependency change in the
same commit. A build without the patch fails until the engine change you need is on
Kaleido's `main` and the pin has moved to it. `tools\release.ps1` refuses to release or
commit while the entry is not the git source, or while any cargo config patches it.

## Test

```
cargo test --workspace
```

This is what must pass before a change is done. It includes the window rendered off
screen to `target/shots/*.png`, so it needs a working GPU adapter. Look at those
pictures when you change the window.

The export test that needs a hardware encoder is marked `#[ignore]`:

```
cargo test -p kaleido-suite-media -- --ignored --test-threads=1
```

It exports a short made-up timeline and leaves the file in `target/hardware-test/`.

### Testing on a PC someone is using

Assume the PC you test on has Kaleido Suite (and Kaleido) installed and in daily use,
with the user's own exports in `Downloads`, and that someone may be at it while the
tests run.

- Run the app with `KALEIDO_SUITE_DATA` set to a scratch folder. It then keeps its
  settings there, exports to its `Downloads` folder by default, and runs beside the
  installed copy instead of handing its files to it.
- Without it, exports go to the user's own `Downloads`, and a file there belongs to
  the user. Delete only files your test created, in the scratch folder.
- Do not install or uninstall a test build over a real install. Every Kaleido Suite
  installer shares one AppId, so it would replace or remove the installed copy.
- Nothing a test does may show on the displays or take the mouse and keyboard. The
  window is tested off screen, and the app is only started with `--hidden`.
- A hardware test that fails once may only have met a busy PC. Check the CPU (another
  `rustc`?) and run it again before reading anything into it.
- The export test uses H.264 unless `KALEIDO_CODEC` says otherwise. When a change
  touches export, run it with `KALEIDO_CODEC=hevc` and `KALEIDO_CODEC=av1` too.

## Code style

- **No comments.** Make the code say it through names, types and structure. A surprise
  in our own code gets fixed (rename, extract, type), not explained. The exceptions:
  - legal or licence headers;
  - behaviour forced by something we cannot change: an external dependency, Windows, a
    driver, a protocol;
  - `// prettier-ignore`, and lint suppressions only when the rule is wrong, pedantic
    or about style; never suppress a rule that protects correctness or safety;
  - doc comments that define a public API contract;
  - links to an issue or a specification for a constraint the code cannot express.

  No narration, banners, commented-out code or TODOs. When unsure, leave the comment
  out.
- **No `cargo fmt`.** The code is not rustfmt-formatted: it keeps related things on one
  line and runs to long lines where that reads better, and `cargo fmt` would rewrite
  most files. Follow the style of the file you are in, and do not reformat code you are
  not changing.
- **Plain logic is unit tested.** Code that decides something (the timeline's edits,
  the export dialog's sums, the host window's decoding) is kept apart from the Windows
  calls so it can be tested without hardware.

## Commits

Subjects follow the Conventional Commits prefixes and say what changed for the user, in
lower case:

```
feat: text that fades in with its clip
fix: a split at the very end of a clip no longer leaves an empty piece
```

`feat:` for a new feature, `fix:` for a bug or a visual correction, `docs:` and `test:`
where they fit, `release:` for a release commit. A scope may follow the type, as in
`feat(media):`.

When a feature lands, update its mark in [REQUIREMENTS.md](REQUIREMENTS.md) in the same
change. If it changes how a module works, update [DESIGN.md](DESIGN.md) too.

## Versions and releases

The version is in `[workspace.package]` in the root `Cargo.toml`; the installer and the
updater read it from there. Do not change it by hand in a pull request.

A release raises the patch number for fixes and the minor number for a feature.
Installed copies update from the latest GitHub Release, so a release is what reaches
users; a push without one reaches nobody.

The usual way: raise the version in a commit on `main` and push it. The `Release`
workflow (`.github/workflows/release.yml`) sees a version with no GitHub Release yet,
runs the tests, builds, compiles the installer and publishes `v<version>` with the
commit message as its notes. Pushes that keep the version do nothing; running the
workflow by hand builds without publishing.

On the maintainer's PC, `tools\release.ps1` does the same with more checks: that the
engine comes from its pinned git source, the export test with `-Hardware`, and a
hidden start of the built app. It sets the version, commits, and with `-Publish`
pushes and creates the release itself.
