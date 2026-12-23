# wake

Keep your machine awake from the command line on macOS, Linux and Windows. One executable, no background service.

## For AI agents

wake needs no setup beyond being on your `PATH`. Paste this into your `AGENTS.md` or `CLAUDE.md`:

> Before long work that must continue with the lid closed, run `wake 2h --even-lid` with a realistic time. If a session is already active, leave it. Never run `wake stop` on a session you didn't start.

## Install

Download a [release](https://github.com/Bug-Finderr/wake-rs/releases/latest): `wake.exe` for Windows, or the `wake-*.tar.gz` for your system. Put `wake` in a folder on your `PATH`. The Linux build needs glibc 2.35 or newer.

To check where a download came from, run `gh attestation verify <file> --repo Bug-Finderr/wake-rs`. To build it yourself, run `cargo build --release`.

## Usage

```sh
wake                     # until you stop it
wake 1h30m               # for a duration, up to 30 days
wake --until 23:00       # until the next local clock time
wake --until-charge 80   # until the battery reaches 80%
wake --while-pid 1234    # while this process runs
wake --while-app Slack   # while a matching app runs
wake status
wake stop
```

Any session can add `--no-display` to let the display sleep, and `--even-lid` to stay awake with the lid closed. Sessions run in the background, one at a time.

`--until-charge` works in the direction the battery is already going, and refuses a target it can't reach.

## Staying awake with the lid closed

A closed laptop on battery can run hot and drain quickly.

- **Windows:** wake sets the power plan's lid action to "Do nothing" and puts it back when the session ends. After a crash or restart it is put back at your next sign-in, or sooner if you run any wake command.
- **macOS:** no password is needed. Unplugging the charger while the lid is closed is expected to sleep the Mac.
- **Linux:** needs systemd-logind. On KDE with systemd older than 257, also set KDE's own lid action to "Do nothing".

WSL can't keep Windows awake, so use `wake.exe` there. Over SSH, Linux refuses sleep locks unless a polkit rule allows them.

## What has been tested

| System | Automated tests | On a real machine |
|---|---|---|
| Windows 11 | yes | 12 minutes with the lid closed on battery, and restoring the lid setting. Not tested: a restart during a session. |
| macOS 15 (M4 MacBook Air) | yes | Two minutes with the lid closed, both on the charger and on battery. Not tested: unplugging while closed, or an external display. |
| Linux | yes | Not tested. The locks were checked with real systemd 252 and 257 in containers, but not on a laptop or a real GNOME or KDE desktop. |

## State

The session is kept in `%LOCALAPPDATA%\wake` on Windows and `~/.local/state/wake` elsewhere (or under `$XDG_STATE_HOME`). Set `WAKE_STATE_DIR` to use another folder.

## Development

[architecture.md](architecture.md) explains how it works. `cargo test` runs everything except the test that changes your real Windows lid setting, which needs `cargo test -- --ignored`.

## License

[MIT](LICENSE). A Rust port of the MIT-licensed [wake-cli](https://github.com/AbhinavGupta-de/wake-cli).

Built with Claude Opus 5.6 and reviewed by GPT-6.3 Astra, through T3 Code.
