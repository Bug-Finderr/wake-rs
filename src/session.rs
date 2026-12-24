use crate::error::{AppError, Result};
use crate::platform::{self, Lid};
use crate::process::Process;
use chrono::{DateTime, Utc};
use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::PathBuf;
use std::{env, fmt};

const VERSION: &str = "3";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Until {
    Stopped,
    Time(DateTime<Utc>),
    Exit(Process),
    Charge { target: i32, up: bool },
}

impl fmt::Display for Until {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stopped => f.write_str("stopped"),
            Self::Time(end) => write!(f, "time {}", end.to_rfc3339()),
            Self::Exit(process) => write!(f, "exit {} {}", process.pid, process.start),
            Self::Charge { target, up } => write!(f, "charge {target} {up}"),
        }
    }
}

impl Until {
    fn parse(text: &str) -> Option<Self> {
        Some(match text.split(' ').collect::<Vec<_>>()[..] {
            ["stopped"] => Self::Stopped,
            ["time", end] => Self::Time(end.parse().ok()?),
            ["exit", pid, start] => Self::Exit(Process {
                pid: pid.parse().ok()?,
                start: start.parse().ok()?,
            }),
            ["charge", target, up] => Self::Charge {
                target: target.parse().ok()?,
                up: up.parse().ok()?,
            },
            _ => return None,
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Session {
    pub process: Process,
    pub no_display: bool,
    pub until: Until,
    pub reason: String,
    pub started_at: DateTime<Utc>,
    pub lid: Option<Lid>,
}

impl fmt::Display for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "version={VERSION}")?;
        writeln!(f, "pid={}", self.process.pid)?;
        writeln!(f, "processStart={}", self.process.start)?;
        writeln!(f, "noDisplay={}", self.no_display)?;
        writeln!(f, "until={}", self.until)?;
        writeln!(f, "reason={}", self.reason.replace(['\r', '\n'], " "))?;
        writeln!(f, "startedAt={}", self.started_at.to_rfc3339())?;
        match &self.lid {
            Some(lid) => writeln!(f, "lid={lid}"),
            None => writeln!(f, "lid=none"),
        }
    }
}

impl Session {
    pub fn parse(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        let mut next = |key: &str| lines.next()?.strip_prefix(key)?.strip_prefix('=');
        if next("version")? != VERSION {
            return None;
        }
        let session = Self {
            process: Process {
                pid: next("pid")?.parse().ok()?,
                start: next("processStart")?.parse().ok()?,
            },
            no_display: next("noDisplay")?.parse().ok()?,
            until: Until::parse(next("until")?)?,
            reason: next("reason")?.into(),
            started_at: next("startedAt")?.parse().ok()?,
            lid: match next("lid")? {
                "none" => None,
                lid => Some(Lid::parse(lid)?),
            },
        };
        lines.next().is_none().then_some(session)
    }

    pub fn save(&self) -> Result<()> {
        let temporary = dir().join(format!("session.properties.tmp-{}", self.process.pid));
        File::create(&temporary)
            .and_then(|mut file| {
                file.write_all(self.to_string().as_bytes())?;
                file.sync_all()
            })
            .and_then(|()| fs::rename(&temporary, state_file()))
            .map_err(state_error)
    }

    /// Puts the lid setting back and forgets the session. The caller holds the lock.
    pub fn end(&self) -> Result<()> {
        if let Some(lid) = &self.lid {
            platform::release_lid(lid)?;
        }
        fs::remove_file(state_file()).map_err(state_error)
    }
}

pub fn dir() -> PathBuf {
    let variable = |name| {
        env::var_os(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    let home = || env::home_dir().unwrap_or_default();
    let dir = variable("WAKE_STATE_DIR").unwrap_or_else(|| {
        let parent = if cfg!(windows) {
            variable("LOCALAPPDATA").unwrap_or_else(|| home().join("AppData/Local"))
        } else {
            variable("XDG_STATE_HOME")
                .filter(|path| path.is_absolute())
                .unwrap_or_else(|| home().join(".local/state"))
        };
        parent.join("wake")
    });
    std::path::absolute(&dir).unwrap_or(dir)
}

fn state_file() -> PathBuf {
    dir().join("session.properties")
}

fn state_error(error: std::io::Error) -> AppError {
    AppError::fail(format!(
        "can't use the session state in {}: {error}; set WAKE_STATE_DIR to a writable folder",
        dir().display()
    ))
}

/// Makes other wake commands wait until the returned file is dropped.
pub fn lock() -> Result<File> {
    fs::create_dir_all(dir())
        .and_then(|()| File::create(dir().join("wake.lock")))
        .and_then(|file| file.lock().map(|()| file))
        .map_err(state_error)
}

pub fn read() -> Result<Option<Session>> {
    match fs::read_to_string(state_file()) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(state_error(error)),
        Ok(text) => Session::parse(&text).map(Some).ok_or_else(|| {
            AppError::fail(format!(
                "{} is damaged or from another wake version; end any running wake process, check your lid-close setting, then delete that file",
                state_file().display()
            ))
        }),
    }
}

/// The running session, after cleaning up one whose process is gone. The caller holds the lock.
pub fn active() -> Result<Option<Session>> {
    let Some(session) = read()? else {
        return Ok(None);
    };
    if session.process.is_running() {
        return Ok(Some(session));
    }
    session.end()?;
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sessions_round_trip_and_reject_damage() {
        let lid = if cfg!(windows) {
            "381b4222f69441f09685ff5bb260df2e 4294967295 2"
        } else {
            "held"
        };
        for (until, lid) in [
            ("stopped", "none"),
            ("time 2024-01-02T04:04:05.250+00:00", lid),
            ("exit 42 1700000000", "none"),
            ("charge 80 true", lid),
        ] {
            let text = format!(
                "version=3\npid=7\nprocessStart=9\nnoDisplay=true\nuntil={until}\nreason=for 1h\nstartedAt=2024-01-02T03:04:05+00:00\nlid={lid}\n"
            );
            assert_eq!(Session::parse(&text).expect(until).to_string(), text);
            for damaged in [
                text.replace("version=3", "version=2"),
                text.replace("reason=for 1h\n", ""),
                text.replace("until=", "until=x"),
                text.replace("lid=", "lid=x"),
                format!("{text}extra=1\n"),
            ] {
                assert_eq!(Session::parse(&damaged), None, "{damaged}");
            }
        }
    }

    #[test]
    fn a_line_break_in_the_reason_keeps_the_state_readable() {
        let session = Session {
            process: Process { pid: 7, start: 9 },
            no_display: false,
            until: Until::Stopped,
            reason: "while 'a\nb' runs".into(),
            started_at: DateTime::UNIX_EPOCH,
            lid: None,
        };
        let saved = Session::parse(&session.to_string()).unwrap();
        assert_eq!(saved.reason, "while 'a b' runs");
    }
}
