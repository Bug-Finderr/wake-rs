use crate::error::{AppError, Result};
use crate::session::{self, Session};
use crate::worker;
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::Duration;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

/// A process id with its start time, so a reused id is never mistaken for the same process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Process {
    pub pid: u32,
    pub start: u64,
}

impl Process {
    pub fn find(pid: u32) -> Option<Self> {
        native::start_time(pid).map(|start| Self { pid, start })
    }

    pub fn current() -> Result<Self> {
        Self::find(std::process::id())
            .ok_or_else(|| AppError::fail("can't read this process's start time"))
    }

    pub fn is_running(self) -> bool {
        Self::find(self.pid) == Some(self)
    }

    pub fn kill(self) -> Result<()> {
        if !self.is_running() {
            return Ok(());
        }
        native::kill(self.pid);
        for _ in 0..100 {
            if !self.is_running() {
                return Ok(());
            }
            sleep(Duration::from_millis(50));
        }
        Err(AppError::fail(format!(
            "could not end process {}; if it runs as administrator or root, stop it from there",
            self.pid
        )))
    }
}

/// Finds an app by name, preferring an exact process name and then the lowest pid.
///
/// The shells and agents that launched wake often have the app's name in their command lines, so
/// they only count when their own name matches exactly.
pub fn find_app(name: &str) -> Option<Process> {
    let query = app_name(name.trim());
    if query.is_empty() {
        return None;
    }
    let mut system = System::new();
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing()
            .with_cmd(UpdateKind::Always)
            .with_exe(UpdateKind::Always)
            .without_tasks(),
    );
    let mut callers = vec![Pid::from_u32(std::process::id())];
    while let Some(parent) = callers
        .last()
        .and_then(|pid| system.process(*pid)?.parent())
        .filter(|parent| !callers.contains(parent))
    {
        callers.push(parent);
    }
    system
        .processes()
        .iter()
        .filter_map(|(pid, process)| {
            let exe = process.exe().and_then(|path| path.file_name());
            let names: Vec<_> = [Some(process.name()), exe]
                .into_iter()
                .flatten()
                .map(|name| app_name(&name.to_string_lossy()))
                .collect();
            let command = process.cmd().iter().map(|arg| arg.to_string_lossy());
            match_rank(&query, &names, command)
                .filter(|rank| *rank == EXACT || !callers.contains(pid))
                .map(|rank| (rank, pid.as_u32()))
        })
        .min()
        .and_then(|(_, pid)| Process::find(pid))
}

fn app_name(name: &str) -> String {
    let name = name.to_lowercase();
    name.strip_suffix(".exe").unwrap_or(&name).into()
}

const EXACT: u8 = 0;
const PARTIAL: u8 = 1;

fn match_rank<S: AsRef<str>>(
    query: &str,
    names: &[String],
    mut command: impl Iterator<Item = S>,
) -> Option<u8> {
    if names.iter().any(|name| name == "wake") {
        None
    } else if names.iter().any(|name| name == query) {
        Some(EXACT)
    } else if names.iter().any(|name| name.contains(query))
        || command.any(|arg| arg.as_ref().to_lowercase().contains(query))
    {
        Some(PARTIAL)
    } else {
        None
    }
}

/// Starts a detached worker for `session`, inside `wrapper` where the platform needs one.
pub fn spawn_worker(wrapper: &[String], session: &Session) -> Result<Child> {
    let exe = std::env::current_exe()?;
    let mut command = match wrapper {
        [] => Command::new(exe),
        [program, args @ ..] => {
            let mut command = Command::new(program);
            command.args(args).arg(exe);
            command
        }
    };
    command
        .args([worker::COMMAND, &session.to_string()])
        .env("WAKE_STATE_DIR", session::dir())
        // Windows won't delete a folder that a running process was started in.
        .current_dir(session::dir())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    native::spawn_detached(&mut command)
        .map_err(|error| AppError::fail(format!("can't start the background worker: {error}")))
}

#[cfg(unix)]
mod native {
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command};
    #[cfg(target_os = "macos")]
    use sysinfo::ProcessStatus;
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

    fn refreshed(pid: u32) -> System {
        let mut system = System::new();
        system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[Pid::from_u32(pid)]),
            true,
            ProcessRefreshKind::nothing(),
        );
        system
    }

    /// In clock ticks since boot, because the kernel shifts wall-clock start times when the clock
    /// is corrected.
    #[cfg(target_os = "linux")]
    pub fn start_time(pid: u32) -> Option<u64> {
        let stat = std::fs::read(format!("/proc/{pid}/stat")).ok()?;
        let stat = String::from_utf8_lossy(&stat);
        let mut fields = stat.rsplit_once(") ")?.1.split(' ');
        let state = fields.next()?;
        (state != "Z").then(|| fields.nth(18)?.parse().ok())?
    }

    #[cfg(target_os = "macos")]
    pub fn start_time(pid: u32) -> Option<u64> {
        refreshed(pid)
            .process(Pid::from_u32(pid))
            .filter(|process| process.status() != ProcessStatus::Zombie)
            .map(|process| process.start_time())
    }

    pub fn kill(pid: u32) {
        if let Some(process) = refreshed(pid).process(Pid::from_u32(pid)) {
            process.kill();
        }
    }

    pub fn spawn_detached(command: &mut Command) -> std::io::Result<Child> {
        command.process_group(0).spawn()
    }
}

#[cfg(windows)]
mod native {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command};
    use windows_sys::Win32::Foundation::{
        FILETIME, GetHandleInformation, HANDLE, HANDLE_FLAG_INHERIT, STILL_ACTIVE,
        SetHandleInformation,
    };
    use windows_sys::Win32::System::Threading::{
        DETACHED_PROCESS, GetExitCodeProcess, GetProcessTimes, OpenProcess,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, TerminateProcess,
    };

    fn open(pid: u32, access: u32) -> Option<OwnedHandle> {
        // SAFETY: OpenProcess takes no pointers, and a non-null result is a handle we own.
        unsafe {
            let handle = OpenProcess(access, 0, pid);
            (!handle.is_null()).then(|| OwnedHandle::from_raw_handle(handle))
        }
    }

    pub fn start_time(pid: u32) -> Option<u64> {
        let process = open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
        let mut exit_code = 0;
        let mut start = FILETIME::default();
        let [mut exit, mut kernel, mut user] = [FILETIME::default(); 3];
        // SAFETY: The handle stays open and every output pointer is valid for both calls.
        let read = unsafe {
            GetExitCodeProcess(process.as_raw_handle(), &mut exit_code) != 0
                && GetProcessTimes(
                    process.as_raw_handle(),
                    &mut start,
                    &mut exit,
                    &mut kernel,
                    &mut user,
                ) != 0
        };
        (read && exit_code == STILL_ACTIVE as u32)
            .then(|| u64::from(start.dwHighDateTime) << 32 | u64::from(start.dwLowDateTime))
    }

    pub fn kill(pid: u32) {
        if let Some(process) = open(pid, PROCESS_TERMINATE) {
            // SAFETY: The handle is open with terminate access.
            unsafe { TerminateProcess(process.as_raw_handle(), 1) };
        }
    }

    /// An inherited copy of our output would keep a caller that captures it waiting for the worker.
    pub fn spawn_detached(command: &mut Command) -> std::io::Result<Child> {
        let handles: [HANDLE; 3] = [
            std::io::stdin().as_raw_handle(),
            std::io::stdout().as_raw_handle(),
            std::io::stderr().as_raw_handle(),
        ];
        let inherited = handles.map(|handle| {
            let mut flags = 0;
            // SAFETY: Standard handles stay open for the life of this process.
            unsafe {
                GetHandleInformation(handle, &mut flags);
                SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0);
            }
            flags & HANDLE_FLAG_INHERIT
        });
        let child = command.creation_flags(DETACHED_PROCESS).spawn();
        for (handle, flag) in handles.into_iter().zip(inherited) {
            // SAFETY: As above.
            unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, flag) };
        }
        child
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_names_match_exactly_before_partly_and_never_wake_itself() {
        let rank = |query: &str, name: &str, command: &[&str]| {
            match_rank(&app_name(query), &[app_name(name)], command.iter())
        };
        assert_eq!(rank("slack", "slack", &[]), Some(EXACT));
        assert_eq!(rank("Slack", "slack.exe", &[]), Some(EXACT));
        assert_eq!(rank("slack.exe", "Slack", &[]), Some(EXACT));
        assert_eq!(rank("slack", "slack helper", &[]), Some(PARTIAL));
        assert_eq!(
            rank("app[1]", "node", &["--workspace=C:\\APP[1]"]),
            Some(PARTIAL)
        );
        assert_eq!(rank("app.", "appx", &["--app=x"]), None);
        assert_eq!(rank("slack", "wake.exe", &["--while-app", "slack"]), None);
    }

    #[test]
    fn a_reused_pid_is_a_different_process() {
        let current = Process::current().unwrap();
        assert!(current.is_running());
        let reused = Process {
            start: current.start + 1,
            ..current
        };
        assert!(!reused.is_running());
        reused.kill().unwrap();
    }
}
