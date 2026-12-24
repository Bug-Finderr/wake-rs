use std::path::PathBuf;
use std::process::{Command, Output};
use std::thread::sleep;
use std::time::{Duration, Instant};

/// A private state folder whose session is stopped when the test ends, even if it fails.
struct Wake {
    dir: PathBuf,
}

impl Wake {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("wake {name} {}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        #[cfg(target_os = "linux")]
        linux::install_fake_locks(&dir);
        Self { dir }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_wake"));
        command.args(args).env("WAKE_STATE_DIR", &self.dir);
        #[cfg(target_os = "linux")]
        linux::use_fake_locks(&mut command, &self.dir);
        command
    }

    #[track_caller]
    fn run(&self, args: &[&str], code: i32, expected: &str) -> String {
        check(self.command(args).output().unwrap(), code, expected)
    }

    fn state(&self) -> Option<String> {
        std::fs::read_to_string(self.dir.join("session.properties")).ok()
    }

    fn pid(&self) -> String {
        let state = self.state().unwrap();
        let pid = state.lines().find_map(|line| line.strip_prefix("pid="));
        pid.unwrap().to_string()
    }

    #[track_caller]
    fn wait_until_over(&self) {
        let start = Instant::now();
        while self.state().is_some() {
            assert!(start.elapsed() < Duration::from_secs(10), "still running");
            sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Wake {
    fn drop(&mut self) {
        let _ = self.command(&["stop"]).output();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[track_caller]
fn check(output: Output, code: i32, expected: &str) -> String {
    let text = String::from_utf8_lossy(&[output.stdout, output.stderr].concat()).into_owned();
    assert_eq!(output.status.code(), Some(code), "{text}");
    assert!(text.contains(expected), "{text}");
    text
}

fn kill(pid: &str) {
    let killed = if cfg!(windows) {
        Command::new("taskkill").args(["/F", "/PID", pid]).output()
    } else {
        Command::new("kill").args(["-9", pid]).output()
    };
    assert!(killed.unwrap().status.success());
}

#[test]
fn fixed_commands() {
    let wake = Wake::new("fixed");
    wake.run(&["--version"], 0, env!("CARGO_PKG_VERSION"));
    wake.run(&["help"], 0, "usage:");
    wake.run(&["status", "extra"], 2, "does not accept arguments");
    wake.run(&["--bogus"], 2, "unknown flag");
    wake.run(&["status"], 0, "no active session");
    wake.run(&["stop"], 0, "no active session");
}

#[test]
fn a_session_runs_until_stopped() {
    let wake = Wake::new("stop");
    wake.run(&["--no-display"], 0, "session active");
    wake.run(&["status"], 0, "may sleep");
    wake.run(&["5s"], 1, "session already active");
    wake.run(&["stop"], 0, "stopped");
    assert_eq!(wake.state(), None);
    wake.run(&["status"], 0, "no active session");
}

#[test]
fn a_timed_session_ends_by_itself() {
    let wake = Wake::new("timed");
    wake.run(&["1s"], 0, "left)");
    wake.wait_until_over();
}

#[test]
fn a_session_ends_with_the_process_it_watches() {
    let wake = Wake::new("watched");
    let mut watched = if cfg!(windows) {
        Command::new("ping")
            .args(["-n", "60", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
    } else {
        Command::new("sleep").arg("60").spawn()
    }
    .unwrap();
    let pid = watched.id().to_string();
    wake.run(&["--while-pid", &pid], 0, &format!("while pid {pid} runs"));
    wake.run(&["status"], 0, "session active");
    watched.kill().unwrap();
    watched.wait().unwrap();
    wake.wait_until_over();
}

#[test]
fn a_killed_worker_is_cleaned_up() {
    let wake = Wake::new("killed");
    wake.run(&[], 0, "session active");
    kill(&wake.pid());
    wake.run(&["status"], 0, "no active session");
    assert_eq!(wake.state(), None);
}

#[test]
fn damaged_state_is_kept_for_the_user() {
    let wake = Wake::new("damaged");
    let damaged = "version=2\nevenLid=true\n";
    std::fs::write(wake.dir.join("session.properties"), damaged).unwrap();
    for command in ["status", "stop", "forever"] {
        wake.run(&[command], 1, "damaged or from another wake version");
    }
    assert_eq!(wake.state().as_deref(), Some(damaged));
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    /// Stands in for both lock tools: logs the request, refuses it on demand, or runs the command.
    const FAKE_LOCK: &str = r#"#!/bin/sh
tool=${0##*/}
request=$tool
while :; do
  case $1 in
    --what=*) request="$request ${1#--what=}" ;;
    --inhibit) request="$request $2"; shift ;;
    --app-id | --reason) shift ;;
    --who=* | --why=*) ;;
    --*) exit 64 ;;
    *) break ;;
  esac
  shift
done
echo "$request" >>"$WAKE_STATE_DIR/locks"
case $request in *"${WAKE_REFUSE:-nothing}"*) exit 1 ;; esac
exec "$@"
"#;

    pub fn install_fake_locks(dir: &Path) {
        for tool in ["systemd-inhibit", "gnome-session-inhibit"] {
            let path = dir.join(tool);
            std::fs::write(&path, FAKE_LOCK).unwrap();
            std::fs::set_permissions(path, PermissionsExt::from_mode(0o755)).unwrap();
        }
    }

    pub fn use_fake_locks(command: &mut Command, dir: &Path) {
        let path = std::env::var("PATH").unwrap();
        command
            .env("PATH", format!("{}:{path}", dir.display()))
            .env_remove("XDG_CURRENT_DESKTOP")
            .env_remove("SSH_CONNECTION");
    }

    impl Wake {
        #[track_caller]
        fn run_with(&self, env: &[(&str, &str)], args: &[&str], code: i32, expected: &str) {
            let mut command = self.command(args);
            command.envs(env.iter().copied());
            check(command.output().unwrap(), code, expected);
        }

        fn locks(&self) -> Vec<String> {
            let log = std::fs::read_to_string(self.dir.join("locks")).unwrap();
            log.lines().map(String::from).collect()
        }
    }

    #[test]
    fn the_worker_runs_inside_the_locks_that_were_granted() {
        let wake = Wake::new("locks");
        wake.run(&["--even-lid"], 0, "set to stay awake when closed");
        let lid = "systemd-inhibit idle:sleep:handle-lid-switch";
        assert_eq!(wake.locks(), [lid, lid]);
    }

    #[test]
    fn a_refused_lid_lock_fails_only_when_asked_for() {
        let wake = Wake::new("refused");
        let refuse = [("WAKE_REFUSE", "lid")];
        wake.run_with(
            &refuse,
            &["--even-lid"],
            1,
            "couldn't take the lock on the lid",
        );
        assert_eq!(wake.state(), None);
        wake.run_with(&refuse, &["--no-display"], 0, "closing the lid may still");
        assert_eq!(wake.locks().last().unwrap(), "systemd-inhibit sleep");
    }

    #[test]
    fn ssh_refusals_say_what_is_missing() {
        let wake = Wake::new("ssh");
        let ssh = [("WAKE_REFUSE", "sleep"), ("SSH_CONNECTION", "1 2 3 4")];
        wake.run_with(&ssh, &[], 1, "polkit rule");
    }

    #[test]
    fn gnome_gets_its_own_lock_too() {
        let wake = Wake::new("gnome");
        let gnome = [("XDG_CURRENT_DESKTOP", "ubuntu:GNOME")];
        wake.run_with(&gnome, &[], 0, "session active");
        assert_eq!(
            wake.locks()[2..],
            [
                "systemd-inhibit idle:sleep:handle-lid-switch",
                "gnome-session-inhibit suspend:idle"
            ]
        );
    }
}

/// Changes this machine's real lid setting for a moment, so it only runs with `--ignored`.
#[cfg(windows)]
#[test]
#[ignore]
fn the_lid_setting_is_changed_and_put_back() {
    fn powercfg(args: &str) -> String {
        let output = Command::new("powercfg").args(args.split(' ')).output();
        String::from_utf8_lossy(&output.unwrap().stdout).into_owned()
    }
    fn set(charger: &str, battery: &str) {
        for (rail, value) in [("ac", charger), ("dc", battery)] {
            powercfg(&format!(
                "/set{rail}valueindex SCHEME_CURRENT SUB_BUTTONS LIDACTION {value}"
            ));
        }
        powercfg("/setactive SCHEME_CURRENT");
    }
    fn lid() -> Vec<u32> {
        powercfg("/qh SCHEME_CURRENT SUB_BUTTONS LIDACTION")
            .lines()
            .filter(|line| line.contains("Current"))
            .map(|line| u32::from_str_radix(line.rsplit("0x").next().unwrap().trim(), 16).unwrap())
            .collect()
    }

    let original = lid();
    let wake = Wake::new("lid");
    let result = std::panic::catch_unwind(|| {
        set("1", "2");

        wake.run(&["--even-lid"], 0, "stays awake when closed");
        assert_eq!(lid(), [0, 0]);
        wake.run(&["stop"], 0, "stopped");
        assert_eq!(lid(), [1, 2], "after stop");

        wake.run(&["2s", "--even-lid"], 0, "session active");
        assert_eq!(lid(), [0, 0]);
        wake.wait_until_over();
        assert_eq!(lid(), [1, 2], "after ending by itself");

        wake.run(&["--even-lid"], 0, "session active");
        kill(&wake.pid());
        assert_eq!(lid(), [0, 0]);
        wake.run(&["status"], 0, "no active session");
        assert_eq!(lid(), [1, 2], "after a crash");

        wake.run(&["--even-lid"], 0, "session active");
        set("3", "0");
        wake.run(&["status"], 0, "may sleep when closed");
        wake.run(&["stop"], 0, "stopped");
        assert_eq!(lid(), [3, 2], "after someone chose another action");
    });
    drop(wake);
    set(&original[0].to_string(), &original[1].to_string());
    result.unwrap();
}
