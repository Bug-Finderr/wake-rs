# Architecture

`wake` starts one detached copy of itself, the worker, and exits. The worker keeps the machine awake until its session ends. There is no service and nothing runs between sessions.

| File | Job |
|---|---|
| `args.rs` | Turns arguments into what the session waits for |
| `commands.rs` | `start`, `status` and `stop` |
| `worker.rs` | Waits for the session's end, then cleans up |
| `session.rs` | The saved session, its lock and crash recovery |
| `process.rs` | Process identity, app lookup and starting the worker |
| `battery.rs` | Battery targets |
| `platform/*.rs` | Staying awake, the lid and the battery on each system, chosen at compile time |

## A session

1. `start` takes the lock, cleans up any dead session and refuses if one is live.
2. It starts the worker, passing the session in the same text form as the state file.
3. The worker adds its own process identity, keeps the machine awake and saves the session.
4. `start` sees the saved session, applies the lid setting if asked and prints the result. It does this itself so that errors reach the user.
5. When the wait is over, the worker takes the lock, puts the lid setting back and deletes the state.

`stop` kills the worker and does step 5 itself. So does any command that finds a session whose worker is gone.

`start`, `status` and `stop` hold the lock until they finish, and the worker holds it for its cleanup. So whatever appears during `start` came from its own worker, unless an earlier `start` was killed in its first moments and left a worker behind.

## Keeping awake

| | While the worker runs | Lid closed |
|---|---|---|
| Windows | `SetThreadExecutionState` | Power plan lid action |
| macOS | A `caffeinate` child tied to the worker | A kernel switch, `kPMSetClamshellSleepState` |
| Linux | The worker runs inside `systemd-inhibit` | The `handle-lid-switch` lock |

All of these end with the worker, except the lid settings on Windows and macOS and the paused charging sound on macOS. If the worker is killed, the next `wake status` puts those back.

**Windows.** The plan's original values are saved before they are changed, and only values still at "Do nothing" are put back, so a choice made during the session survives. Signing out or restarting ends the worker without warning, so a `RunOnce` registry entry runs `wake status` at the next sign-in. A tool that runs commands in a job that kills everything when it closes also ends the worker.

**macOS.** The switch needs no admin rights, but it is undocumented, can't be read back and is shared with Apple's own `powerd`. `powerd` turns it off after a full wake-up, so the worker sets it again every second. `powerd` also turns it off when an Apple app lets go of its own lid lock, and a closed Mac then sleeps at once, before the worker can react. The one app seen doing this is `PowerChime`, which plays the charging sound, so wake pauses it during the session. While it is paused, choosing Sleep yourself may take up to 30 seconds longer. A restart clears all of this. With a charger and an external display, `powerd` wants the switch on for itself, so wake leaves it on. Unplugging either one with the lid closed probably still sleeps the Mac.

**Linux.** GNOME ignores logind's idle lock. Before systemd 257, logind also lets GNOME and KDE suspend despite a lock held by the same user. So on GNOME the worker also runs inside `gnome-session-inhibit`, and on KDE the lid action has to be changed by hand.

## Identity

A process is always its pid plus its start time, so a reused pid never matches. The exception is watching another user's process on macOS, where the start time can't be read and only the pid is compared.

## Time

Every deadline, durations included, is a clock time checked at least every 30 seconds. Sleeping therefore doesn't stretch a session, but changing the clock does move its end. `--until` takes the first matching time still ahead, including when clocks change.
