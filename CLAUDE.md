# Kaleido Suite

Windows photo and video editor in Rust, built on Kaleido's engine. `REQUIREMENTS.md` is
the feature list with the state of each item: update its marks when a feature lands.
`DESIGN.md` holds the module design and the rules of the look. `CONTRIBUTING.md` covers
building, testing, the engine pin and commit style for people; this file adds what an
agent needs on top.

## Testing on a machine someone is using

Assume the machine you test on has Kaleido Suite and Kaleido installed and in daily use,
with the user's own exports in `Downloads`, and that its user may be at it while tests
run: playing, moving the mouse, with other builds going.

- Run the app for a test with `KALEIDO_SUITE_DATA` set to a scratch folder. It then
  keeps its settings there, exports to that folder's `Downloads` by default, and runs
  beside the installed copy instead of handing its files to it.
- Without it, exports default to the user's own `Downloads`, which belongs to the
  user. Delete only files a test created, in the scratch folder. A test that exports
  through the media crate writes to `target/` instead.
- Leave the installed Kaleido Suite alone: a test install or uninstall shares its AppId
  and would replace or remove it. Leave the installed Kaleido alone too.
- Nothing a test does may show on the displays or touch the mouse and keyboard. The
  render tests draw off screen; start the app only with `--hidden`.
- A hardware test that fails once may only have met a busy PC. Look at the CPU
  (another `rustc`?) and run it again before reading anything into it. Run the ignored
  export test (`cargo test -p kaleido-suite-media -- --ignored --test-threads=1`) with
  `KALEIDO_CODEC` unset, `hevc` and `av1` when a change touches export.

## The engine

`kaleido-engine` comes from the Kaleido repository, pinned to a commit. A change the
engine needs is made there first; this repo then moves its pin. To build against a
local Kaleido checkout, pass `--config .cargo/engine-local.toml` to cargo, and run a
cargo command without it before committing, so `Cargo.lock` holds the git source again
(`CONTRIBUTING.md` has the details).

## Finishing a change

A change is finished when `cargo test --workspace` passes and the app builds. Installed
copies update themselves from GitHub Releases, so a change does not need its own
installer.

Push to GitHub only when the maintainer asks. A pushed commit on `main` that raises the
version in `Cargo.toml` is a release: the `Release` workflow builds and publishes it,
and every installed copy is offered it. Raise the version (patch for a fix, minor for
a feature) only when the maintainer wants the change to reach users.

Cut a release locally only when the maintainer asks for one:
`tools\release.ps1 <version> "<commit subject>" "<what changed>"`. It checks that the
engine comes from its pinned git source, sets the version (the patch number up for a
fix, the minor number for a feature), runs the tests, builds, compiles
`%USERPROFILE%\Downloads\KaleidoSuite-<version>-setup.exe`, starts the built app once,
hidden, and commits. Add `-Hardware` when export changed: it also runs the export test
that needs a hardware encoder. Add `-Publish` to push and create the GitHub Release the
updater offers.
