use super::{Lid, Setup};
use crate::battery::{Battery, Flow};
use crate::error::{AppError, Result};
use crate::session::Session;
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

pub fn prepare(no_display: bool, even_lid: bool) -> Result<Setup> {
    let kernel = fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    if kernel.to_lowercase().contains("microsoft") {
        return Err(AppError::fail(
            "WSL can't keep Windows awake; run wake.exe on Windows instead",
        ));
    }

    let mut notes = Vec::new();
    let scope = if no_display { "sleep" } else { "idle:sleep" };
    let mut wrapper = inhibit(&format!("{scope}:handle-lid-switch"));
    if !works(&wrapper)? {
        if even_lid {
            return Err(refused("the lock on the lid switch"));
        }
        wrapper = inhibit(scope);
        if !works(&wrapper)? {
            return Err(refused("the sleep lock"));
        }
        notes.push("closing the lid may still suspend this machine".into());
    }

    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    if desktop.contains("GNOME") {
        // GNOME blanks the screen without checking logind's locks, and before systemd 257 logind
        // lets it suspend despite a lock from the same user.
        let flags = if no_display {
            "suspend"
        } else {
            "suspend:idle"
        };
        let gnome = [
            "gnome-session-inhibit",
            "--app-id",
            "wake",
            "--reason",
            "wake CLI",
            "--inhibit",
            flags,
        ]
        .map(String::from);
        if works(&gnome).unwrap_or(false) {
            wrapper.extend(gnome);
        } else {
            notes.push(
                "GNOME's own lock failed, so it may still blank the screen or suspend".into(),
            );
        }
    }
    if even_lid && desktop.contains("KDE") && systemd_version().is_some_and(|v| v < 257) {
        notes.push(
            "KDE handles the lid itself; set its lid action to 'Do nothing' in Power Management"
                .into(),
        );
    }
    Ok(Setup {
        wrapper,
        lid: even_lid.then_some(Lid),
        notes,
    })
}

fn inhibit(scope: &str) -> Vec<String> {
    vec![
        "systemd-inhibit".into(),
        format!("--what={scope}"),
        "--who=wake".into(),
        "--why=wake CLI".into(),
    ]
}

fn works(wrapper: &[String]) -> Result<bool> {
    Command::new(&wrapper[0])
        .args(&wrapper[1..])
        .arg("true")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .map_err(|error| AppError::fail(format!("wake needs {}: {error}", wrapper[0])))
}

fn refused(what: &str) -> AppError {
    let hint = if std::env::var_os("SSH_CONNECTION").is_some() {
        "; over SSH it needs a polkit rule allowing org.freedesktop.login1.inhibit-* actions"
    } else {
        ""
    };
    AppError::fail(format!("systemd-inhibit couldn't take {what}{hint}"))
}

fn systemd_version() -> Option<u32> {
    let output = Command::new("systemd-inhibit")
        .arg("--version")
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    text.split_whitespace().nth(1)?.parse().ok()
}

/// The wrapper holds the locks. If it is ended the worker ends too, except on GNOME 48 and older.
pub struct Awake;

impl Awake {
    pub fn hold(_: &Session) -> Result<Self> {
        Ok(Self)
    }

    pub fn rest(&mut self, nap: Duration) -> bool {
        std::thread::sleep(nap);
        true
    }
}

pub fn hold_lid(_: &Lid) -> Result<()> {
    Ok(())
}

pub fn release_lid(_: &Lid) -> Result<()> {
    Ok(())
}

pub fn lid_status(_: &Lid) -> Result<&'static str> {
    Ok("set to stay awake when closed")
}

pub fn read_battery() -> Result<Battery> {
    combined_battery(Path::new("/sys/class/power_supply"))
        .ok_or_else(|| AppError::fail("no usable battery found"))
}

fn combined_battery(base: &Path) -> Option<Battery> {
    let read = |dir: &Path, name: &str| {
        let text = fs::read_to_string(dir.join(name)).ok()?;
        Some(text.trim().to_string())
    };
    let number = |dir: &Path, name: &str| read(dir, name)?.parse::<f64>().ok();
    let level = |dir: &Path| {
        ["energy", "charge"]
            .into_iter()
            .find_map(|unit| {
                let now = number(dir, &format!("{unit}_now"))?;
                let full = number(dir, &format!("{unit}_full")).filter(|full| *full > 0.0)?;
                Some((unit, now, full))
            })
            .or_else(|| Some(("capacity", number(dir, "capacity")?, 100.0)))
    };
    let batteries: Vec<_> = fs::read_dir(base)
        .ok()?
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|dir| read(dir, "type").as_deref() == Some("Battery"))
        // Wireless mice and keyboards report their batteries here too.
        .filter(|dir| read(dir, "scope").as_deref() != Some("Device"))
        .filter_map(|dir| Some((level(&dir)?, read(&dir, "status"))))
        .collect();
    let ((unit, ..), _) = batteries.first()?;
    // Batteries of different sizes only add up when they report the same unit.
    let fraction = if batteries.iter().all(|((other, ..), _)| other == unit) {
        let total = |pick: fn(&(&str, f64, f64)) -> f64| {
            batteries.iter().map(|(level, _)| pick(level)).sum::<f64>()
        };
        total(|level| level.1) / total(|level| level.2)
    } else {
        let fractions = batteries.iter().map(|((_, now, full), _)| now / full);
        fractions.sum::<f64>() / batteries.len() as f64
    };
    let any = |wanted: &str| {
        batteries
            .iter()
            .any(|(_, status)| status.as_deref() == Some(wanted))
    };
    Some(Battery {
        percent: (100.0 * fraction).round().min(100.0) as i32,
        flow: if any("Charging") {
            Flow::Charging
        } else if any("Discharging") {
            Flow::Discharging
        } else {
            Flow::Idle
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn several_batteries_are_combined() {
        for (name, files, expected) in [
            (
                "weighted",
                "0/type=Battery 0/status=Discharging 0/energy_now=90 0/energy_full=100 1/type=Battery 1/status=Charging 1/energy_now=100 1/energy_full=900",
                Some((19, Flow::Charging)),
            ),
            (
                "mixed-units",
                "0/type=Battery 0/status=Discharging 0/energy_now=90 0/energy_full=100 1/type=Battery 1/status=Full 1/charge_now=10 1/charge_full=100 2/type=Battery 2/status=Unknown",
                Some((50, Flow::Discharging)),
            ),
            (
                "charger-and-mouse-ignored",
                "0/type=Battery 0/status=Full 0/capacity=100 1/type=Mains 2/type=Battery 2/scope=Device 2/status=Discharging 2/capacity=5",
                Some((100, Flow::Idle)),
            ),
            ("no-battery", "0/type=Mains", None),
        ] {
            let base = std::env::temp_dir().join(format!("wake-{name}-{}", std::process::id()));
            for file in files.split(' ') {
                let (path, value) = file.split_once('=').unwrap();
                let path = base.join(path);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, format!("{value}\n")).unwrap();
            }
            let battery = combined_battery(&base);
            fs::remove_dir_all(base).unwrap();
            assert_eq!(battery.map(|b| (b.percent, b.flow)), expected, "{name}");
        }
    }
}
