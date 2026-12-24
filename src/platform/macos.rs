use super::{Lid, Setup};
use crate::battery::{Battery, Flow};
use crate::error::{AppError, Result};
use crate::session::Session;
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use std::process::{Child, Command, Stdio};
use std::ptr::null_mut;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::sleep;
use std::time::Duration;

pub fn prepare(_no_display: bool, even_lid: bool) -> Result<Setup> {
    let mut notes = Vec::new();
    if !even_lid {
        notes.push("closing the lid can still sleep the Mac; --even-lid prevents that".into());
    }
    Ok(Setup {
        wrapper: Vec::new(),
        lid: even_lid.then_some(Lid),
        notes,
    })
}

pub struct Awake {
    caffeinate: Child,
    stop: Arc<AtomicBool>,
    lid: bool,
}

impl Awake {
    pub fn hold(session: &Session) -> Result<Self> {
        // Ending cleanly matters here, because the lid switch outlives this process.
        let stop = Arc::new(AtomicBool::new(false));
        for signal in [SIGTERM, SIGINT, SIGHUP] {
            signal_hook::flag::register(signal, Arc::clone(&stop))?;
        }
        let lid = session.lid.is_some();
        let mut flags = String::from("-i");
        if !session.no_display {
            flags.push('d');
        }
        if lid {
            flags.push('s');
        }
        let caffeinate = Command::new("/usr/bin/caffeinate")
            .args([&flags, "-w", &std::process::id().to_string()])
            .spawn()?;
        Ok(Self {
            caffeinate,
            stop,
            lid,
        })
    }

    pub fn rest(&mut self, mut nap: Duration) -> bool {
        while !nap.is_zero() {
            if self.stop.load(Ordering::Relaxed) || !matches!(self.caffeinate.try_wait(), Ok(None))
            {
                return false;
            }
            if self.lid {
                // macOS turns the switch off by itself, for example a few seconds after waking up.
                let _ = set_lid_switch(true);
            }
            let step = nap.min(Duration::from_secs(1));
            sleep(step);
            nap -= step;
        }
        true
    }
}

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPMFindPowerManagement(main_port: u32) -> u32;
    fn IOServiceClose(connection: u32) -> i32;
    fn IOConnectCallScalarMethod(
        connection: u32,
        selector: u32,
        input: *const u64,
        input_count: u32,
        output: *mut u64,
        output_count: *mut u32,
    ) -> i32;
}

unsafe extern "C" {
    fn getuid() -> u32;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGGetOnlineDisplayList(max: u32, displays: *mut u32, count: *mut u32) -> i32;
    fn CGDisplayIsBuiltin(display: u32) -> u32;
}

/// Sets whether a closed lid is ignored. It needs no admin rights, and a restart turns it off.
fn set_lid_switch(ignore_lid: bool) -> Result<()> {
    const SET_CLAMSHELL_SLEEP_STATE: u32 = 12;
    let input = u64::from(ignore_lid);
    // SAFETY: `input` outlives the call, no output is asked for, and the connection is closed once.
    let code = unsafe {
        let connection = IOPMFindPowerManagement(0);
        let code = IOConnectCallScalarMethod(
            connection,
            SET_CLAMSHELL_SLEEP_STATE,
            &input,
            1,
            null_mut(),
            null_mut(),
        );
        IOServiceClose(connection);
        code
    };
    if code == 0 {
        Ok(())
    } else {
        Err(AppError::fail(format!(
            "macOS refused to change what closing the lid does (error {code:#x})"
        )))
    }
}

/// Plugging the charger in makes this helper play a sound, and macOS turns the lid switch off
/// after it. macOS starts it on demand, so it must be running before it can be paused.
fn pause_charging_sound() {
    // SAFETY: It has no preconditions and can't fail.
    let service = format!("gui/{}/com.apple.powerchime", unsafe { getuid() });
    if !succeeds("/bin/launchctl", &["kickstart", &service]) {
        return;
    }
    for _ in 0..20 {
        if signal_charging_sound("-STOP") {
            return;
        }
        sleep(Duration::from_millis(50));
    }
}

fn signal_charging_sound(signal: &str) -> bool {
    succeeds("/usr/bin/killall", &[signal, "PowerChime"])
}

fn succeeds(program: &str, args: &[&str]) -> bool {
    Command::new(program)
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

pub fn hold_lid(_: &Lid) -> Result<()> {
    pause_charging_sound();
    set_lid_switch(true)
}

pub fn release_lid(_: &Lid) -> Result<()> {
    signal_charging_sound("-CONT");
    // On a charger with an external display macOS keeps the switch on for itself, and turning it
    // off here could sleep a closed Mac that is in use.
    let on_charger = pmset_battery().is_ok_and(|text| text.contains("'AC Power'"));
    if on_charger && has_external_display() {
        return Ok(());
    }
    set_lid_switch(false)
}

fn has_external_display() -> bool {
    let mut displays = [0; 16];
    let mut count = 0;
    // SAFETY: The buffer holds the 16 entries it is said to, and `count` is writable.
    unsafe {
        CGGetOnlineDisplayList(16, displays.as_mut_ptr(), &mut count) == 0
            && displays[..count as usize]
                .iter()
                .any(|&display| CGDisplayIsBuiltin(display) == 0)
    }
}

pub fn lid_status(_: &Lid) -> Result<&'static str> {
    Ok("set to stay awake when closed")
}

fn pmset_battery() -> Result<String> {
    let output = Command::new("/usr/bin/pmset")
        .args(["-g", "batt"])
        .stderr(Stdio::null())
        .output()?;
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

pub fn read_battery() -> Result<Battery> {
    parse_battery(&pmset_battery()?).ok_or_else(|| AppError::fail("no usable battery found"))
}

fn parse_battery(pmset: &str) -> Option<Battery> {
    let line = pmset
        .lines()
        .find(|line| line.contains("InternalBattery"))?;
    let mut fields = line.split(';').map(str::trim);
    let percent = fields.next()?.split_whitespace().last()?;
    Some(Battery {
        percent: percent.strip_suffix('%')?.parse().ok()?,
        flow: match fields.next()? {
            "charging" | "finishing charge" => Flow::Charging,
            "discharging" => Flow::Discharging,
            _ => Flow::Idle,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pmset_output() {
        for (state, flow) in [
            ("charging", Flow::Charging),
            ("finishing charge", Flow::Charging),
            ("discharging", Flow::Discharging),
            ("charged", Flow::Idle),
            ("AC attached", Flow::Idle),
        ] {
            let text = format!(
                "Now drawing from 'AC Power'\n -InternalBattery-0 (id=123)\t72%; {state}; 1:23 remaining present: true\n"
            );
            assert_eq!(parse_battery(&text), Some(Battery { percent: 72, flow }));
        }
        assert_eq!(parse_battery("Now drawing from 'AC Power'\n"), None);
    }
}
