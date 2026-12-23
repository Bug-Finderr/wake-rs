use crate::error::{AppError, Result};
use crate::process::{self, Process};
use crate::session::{self, Session, Until};
use crate::{args, battery, platform};
use chrono::{DateTime, Local, Utc};
use std::process::Child;
use std::thread::sleep;
use std::time::Duration;

pub fn start(args: &[&str]) -> Result<()> {
    let request = args::parse(args)?;
    let _lock = session::lock()?;
    if let Some(active) = session::active()? {
        return Err(AppError::fail(format!(
            "session already active (pid {}, {}); run 'wake stop' first",
            active.process.pid, active.reason
        )));
    }
    if let Until::Charge { target, up } = request.until {
        let battery = platform::read_battery()?;
        if battery::reached(target, up, &battery) {
            println!("wake: the battery is already at {}%", battery.percent);
            return Ok(());
        }
    }

    let setup = platform::prepare(request.no_display, request.even_lid)?;
    let session = Session {
        process: Process { pid: 0, start: 0 },
        no_display: request.no_display,
        until: request.until,
        reason: request.reason,
        started_at: Utc::now(),
        lid: setup.lid,
    };
    let mut worker = process::spawn_worker(&setup.wrapper, &session)?;
    let session = wait_for_worker(&mut worker)?;
    if let Some(lid) = &session.lid
        && let Err(error) = platform::hold_lid(lid)
    {
        session.process.kill()?;
        session.end()?;
        return Err(error);
    }
    print(&session)?;
    for note in setup.notes {
        println!("note: {note}");
    }
    if session.lid.is_some() {
        println!("caution: a closed laptop on battery can run hot and drain quickly");
    }
    Ok(())
}

fn wait_for_worker(worker: &mut Child) -> Result<Session> {
    for _ in 0..200 {
        if let Some(session) = session::read()? {
            return Ok(session);
        }
        if worker.try_wait()?.is_some() {
            break;
        }
        sleep(Duration::from_millis(50));
    }
    let _ = worker.kill();
    let _ = worker.wait();
    Err(AppError::fail("the background worker did not start"))
}

pub fn status() -> Result<()> {
    let _lock = session::lock()?;
    match session::active()? {
        Some(session) => print(&session),
        None => {
            println!("wake: no active session");
            Ok(())
        }
    }
}

pub fn stop() -> Result<()> {
    let _lock = session::lock()?;
    let Some(session) = session::active()? else {
        println!("wake: no active session");
        return Ok(());
    };
    session.process.kill()?;
    session.end()?;
    println!("wake: stopped (pid {})", session.process.pid);
    Ok(())
}

fn print(session: &Session) -> Result<()> {
    let clock = |time: DateTime<Utc>| time.with_timezone(&Local).format("%H:%M:%S");
    let now = Utc::now();
    println!("wake: session active (pid {})", session.process.pid);
    println!("  lasts   : {}", session.reason);
    println!(
        "  started : {} ({} ago)",
        clock(session.started_at),
        pretty((now - session.started_at).num_seconds())
    );
    if let Until::Time(end) = session.until {
        let left = pretty((end - now).num_seconds());
        println!("  ends    : {} ({left} left)", clock(end));
    }
    let display = if session.no_display {
        "may sleep"
    } else {
        "stays on"
    };
    println!("  display : {display}");
    if let Some(lid) = &session.lid {
        println!("  lid     : {}", platform::lid_status(lid)?);
    }
    Ok(())
}

fn pretty(seconds: i64) -> String {
    let seconds = seconds.max(0);
    match (seconds / 3600, seconds / 60 % 60, seconds % 60) {
        (0, 0, s) => format!("{s}s"),
        (0, m, s) => format!("{m}m{s:02}s"),
        (h, m, _) => format!("{h}h{m:02}m"),
    }
}
