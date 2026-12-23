use crate::battery;
use crate::error::{AppError, Result};
use crate::platform::{self, Awake};
use crate::process::Process;
use crate::session::{self, Session, Until};
use chrono::Utc;
use std::time::Duration;

pub const COMMAND: &str = "__worker__";

const MAX_NAP: Duration = Duration::from_secs(30);
const MAX_BATTERY_FAILURES: u32 = 3;

/// Runs detached, and keeps the machine awake for as long as the session lasts.
pub fn run(session: &str) -> Result<()> {
    let mut session =
        Session::parse(session).ok_or_else(|| AppError::fail("the worker got a bad session"))?;
    session.process = Process::current()?;
    let mut awake = Awake::hold(&session)?;
    if session::read()?.is_some() {
        return Err(AppError::fail("another session started first"));
    }
    session.save()?;
    wait(session.until, &mut awake);

    let _lock = session::lock()?;
    if session::read()?.is_some_and(|saved| saved.process == session.process) {
        session.end()?;
    }
    Ok(())
}

fn wait(until: Until, awake: &mut Awake) {
    let mut battery_failures = 0;
    loop {
        let nap = match until {
            Until::Stopped => MAX_NAP,
            Until::Time(end) => match (end - Utc::now()).to_std() {
                Ok(left) if !left.is_zero() => left.min(MAX_NAP),
                _ => return,
            },
            Until::Exit(process) if process.is_running() => Duration::from_secs(1),
            Until::Exit(_) => return,
            Until::Charge { target, up } => {
                match platform::read_battery() {
                    Ok(battery) if battery::reached(target, up, &battery) => return,
                    Ok(_) => battery_failures = 0,
                    Err(_) => battery_failures += 1,
                }
                if battery_failures == MAX_BATTERY_FAILURES {
                    return;
                }
                MAX_NAP
            }
        };
        if !awake.rest(nap) {
            return;
        }
    }
}
