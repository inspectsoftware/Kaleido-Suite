# Security

## Reporting a vulnerability

Please report vulnerabilities privately, through GitHub's private vulnerability
reporting: open the repository's **Security** tab and choose **Report a vulnerability**.
Do not open a public issue for a security problem. If the Security tab has no
**Report a vulnerability** button, open an issue that asks for a private way to report,
with no details of the problem in it.

Say what is affected, how to reproduce it, and which version you tested (the version is
in the window's title bar). The discussion stays in the report's thread. A fix ships as
a new release, which installed copies pick up through the updater.

A problem in `kaleido-engine`, the video reading and writing Kaleido Suite takes from
Kaleido, belongs to the [Kaleido](https://github.com/inspectsoftware/Kaleido)
repository; report it there.

## Areas that matter most

- **The updater.** Kaleido Suite checks GitHub Releases for a newer version, downloads
  the setup executable to the temporary folder, and runs it silently through a hidden
  PowerShell script before starting Kaleido Suite again. Anything that could make it
  fetch or run a file other than the published installer is a vulnerability.
- **Files it reads.** Videos, photos and sound added to a project are parsed by
  Windows' decoders (Media Foundation, the imaging component) on its behalf, and the
  settings file by Kaleido Suite itself.
- **Files handed to it.** A running Kaleido Suite takes file paths from any program of
  the same user, through `WM_COPYDATA` to its hidden host window, as Kaleido and a
  second start of Kaleido Suite send them. It refuses a message over 64 KiB, keeps
  only paths of files that exist, and only adds them to the media bin; nothing is
  opened or run.
  Anything that would let that message do more is a vulnerability.
