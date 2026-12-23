# wake

Keep your machine awake from the command line on macOS, Linux and Windows. One executable, no background service.

https://github.com/user-attachments/assets/af8e9dd2-73da-4bde-b87b-a84bb513e589

## For AI agents

wake needs no setup beyond being on your `PATH`. Paste this into your `AGENTS.md` or `CLAUDE.md`:

> Before long work that must continue with the lid closed, run `wake 2h --even-lid` with a realistic time. If a session is already active, leave it. Never run `wake stop` on a session you didn't start.

## Install

Download a [release](https://github.com/Bug-Finderr/wake-rs/releases/latest): `wake.exe` for Windows, or the `wake-*.tar.gz` for your system. Put `wake` in a folder on your `PATH`. The Linux build is for x64 and needs glibc 2.34 or newer.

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

On battery, leave out `--no-display` on Windows. Microsoft says many newer laptops sleep about 5 minutes after their sleep timeout once the display is off, even if a program asks them not to.

`--while-app` picks one matching process when it starts and watches only that one.

`--until-charge` works in the direction the battery is already going, and refuses a target it can't reach.

## Staying awake with the lid closed

A closed laptop on battery can run hot and drain quickly.

- **Windows:** wake sets the power plan's lid action to "Do nothing" and puts it back when the session ends. After a crash or restart it is put back at your next sign-in, or sooner if you run `wake status`.
- **macOS:** no password is needed. wake pauses the charging sound during the session, because macOS half sleeps a closed Mac after playing it.
- **Linux:** needs systemd-logind. Every session asks to ignore the lid; with `--even-lid`, wake fails if that is refused. On KDE with systemd older than 257, also set KDE's own lid action to "Do nothing".

WSL can't keep Windows awake, so use `wake.exe` there. Over SSH, Linux refuses sleep locks unless a polkit rule allows them.

## What has been tested

| System | Automated tests | On a real machine |
|---|---|---|
| Windows 11 | yes | 12 minutes with the lid closed on battery, and restoring the lid setting. Not tested: a restart during a session, or `--no-display` on battery. |
| macOS 15 (M4 MacBook Air) | yes | About two minutes with the lid closed on the charger, on battery, and while unplugging and plugging in. Not tested: hours with the lid closed, macOS 26 or newer with a closed lid, or an external display. |
| Linux | yes, with stand-ins for the lock tools | Not tested. The locks were checked with real systemd 252 and 257 in containers, but not on a laptop or a real GNOME or KDE desktop. |

GitHub also runs the automated tests on Windows Server, macOS and Ubuntu for every change.

## State

The session is kept in `%LOCALAPPDATA%\wake` on Windows and `~/.local/state/wake` elsewhere (or under `$XDG_STATE_HOME`). Set `WAKE_STATE_DIR` to use another folder. Set it for your whole account, or the clean-up at sign-in on Windows won't find the session.

## Development

[architecture.md](architecture.md) explains how it works. `cargo test` runs everything except the test that changes your real Windows lid setting, which needs `cargo test -- --ignored`.

## License

[MIT](LICENSE). A Rust port of the MIT-licensed [wake-cli](https://github.com/AbhinavGupta-de/wake-cli).

Built with Claude Opus 5.6 and GPT Astra 6.3 in T3 Code.
