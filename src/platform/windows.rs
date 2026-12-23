use super::Setup;
use crate::battery::{Battery, Flow};
use crate::error::{AppError, Result};
use crate::session::Session;
use std::fmt;
use std::ptr::{null, null_mut};
use std::time::Duration;
use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_ACCESS_DISABLED_BY_POLICY, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS,
    LocalFree,
};
use windows_sys::Win32::System::Power::{
    ACCESS_AC_POWER_SETTING_INDEX, ACCESS_ACTIVE_SCHEME, ACCESS_DC_POWER_SETTING_INDEX,
    ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, GetSystemPowerStatus,
    PowerGetActiveScheme, PowerReadACValueIndex, PowerReadDCValueIndex, PowerSetActiveScheme,
    PowerSettingAccessCheckEx, PowerWriteACValueIndex, PowerWriteDCValueIndex, SYSTEM_POWER_STATUS,
    SetThreadExecutionState,
};
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, KEY_WRITE, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW,
};
use windows_sys::core::{GUID, PCWSTR, w};

const SUB_BUTTONS: GUID = GUID::from_u128(0x4f971e89_eebd_4455_a8de_9e59040e7347);
static LID_ACTION: GUID = GUID::from_u128(0x5ca83367_6e45_459f_a27b_476b1d01c936);
const DO_NOTHING: u32 = 0;

const RUN_ONCE: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\RunOnce");
const RUN_ONCE_NAME: PCWSTR = w!("wake");

pub fn prepare(_no_display: bool, even_lid: bool) -> Result<Setup> {
    Ok(Setup {
        wrapper: Vec::new(),
        lid: even_lid.then(Lid::current).transpose()?,
        notes: Vec::new(),
    })
}

pub struct Awake;

impl Awake {
    /// Lasts until the calling thread ends, so only the worker's main thread may call it.
    pub fn hold(session: &Session) -> Result<Self> {
        let display = if session.no_display {
            0
        } else {
            ES_DISPLAY_REQUIRED
        };
        // SAFETY: This only changes the calling thread's execution state.
        if unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED | display) } == 0 {
            return Err(AppError::fail("Windows refused to stay awake"));
        }
        Ok(Self)
    }

    pub fn rest(&mut self, nap: Duration) -> bool {
        std::thread::sleep(nap);
        true
    }
}

/// What closing the lid did in a power plan before wake changed it.
#[derive(Debug, PartialEq, Eq)]
pub struct Lid {
    plan: u128,
    on_charger: u32,
    on_battery: u32,
}

impl fmt::Display for Lid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:032x} {} {}",
            self.plan, self.on_charger, self.on_battery
        )
    }
}

impl Lid {
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split(' ');
        let lid = Self {
            plan: u128::from_str_radix(parts.next()?, 16).ok()?,
            on_charger: parts.next()?.parse().ok()?,
            on_battery: parts.next()?.parse().ok()?,
        };
        parts.next().is_none().then_some(lid)
    }

    fn current() -> Result<Self> {
        for (access, setting) in [
            (ACCESS_AC_POWER_SETTING_INDEX, &raw const LID_ACTION),
            (ACCESS_DC_POWER_SETTING_INDEX, &raw const LID_ACTION),
            (ACCESS_ACTIVE_SCHEME, null()),
        ] {
            // SAFETY: `setting` is null or points at a static.
            check(unsafe { PowerSettingAccessCheckEx(access, setting, KEY_WRITE) })?;
        }
        let plan = active_plan()?;
        let [on_charger, on_battery] = read_lid(plan)?;
        Ok(Self {
            plan,
            on_charger,
            on_battery,
        })
    }
}

fn plan_exists(plan: u128) -> bool {
    let (guid, mut value) = (GUID::from_u128(plan), 0);
    // SAFETY: Every pointer refers to a live local or static.
    let code =
        unsafe { PowerReadACValueIndex(null_mut(), &guid, &SUB_BUTTONS, &LID_ACTION, &mut value) };
    code != ERROR_FILE_NOT_FOUND
}

fn check(code: u32) -> Result<()> {
    let hint = match code {
        ERROR_SUCCESS => return Ok(()),
        ERROR_ACCESS_DISABLED_BY_POLICY => "; your organization manages this setting",
        ERROR_ACCESS_DENIED => "; run wake from an administrator terminal",
        _ => "",
    };
    Err(AppError::fail(format!(
        "can't change what closing the lid does (error {code}){hint}"
    )))
}

fn active_plan() -> Result<u128> {
    let mut plan = null_mut();
    // SAFETY: On success Windows allocates the GUID, which is copied before LocalFree releases it.
    let guid: GUID = unsafe {
        check(PowerGetActiveScheme(null_mut(), &mut plan))?;
        let guid = *plan;
        LocalFree(plan.cast());
        guid
    };
    Ok(u128::from(guid.data1) << 96
        | u128::from(guid.data2) << 80
        | u128::from(guid.data3) << 64
        | u128::from(u64::from_be_bytes(guid.data4)))
}

fn read_lid(plan: u128) -> Result<[u32; 2]> {
    let plan = GUID::from_u128(plan);
    let mut values = [0; 2];
    for (read, value) in [PowerReadACValueIndex, PowerReadDCValueIndex]
        .into_iter()
        .zip(&mut values)
    {
        // SAFETY: Every pointer refers to a live local or constant.
        check(unsafe { read(null_mut(), &plan, &SUB_BUTTONS, &LID_ACTION, value) })?;
    }
    Ok(values)
}

fn write_lid(plan: u128, values: [u32; 2]) -> Result<()> {
    let guid = GUID::from_u128(plan);
    for (write, value) in [PowerWriteACValueIndex, PowerWriteDCValueIndex]
        .into_iter()
        .zip(values)
    {
        // SAFETY: Every pointer refers to a live local or constant.
        check(unsafe { write(null_mut(), &guid, &SUB_BUTTONS, &LID_ACTION, value) })?;
    }
    // Windows applies changed values only when their plan is activated again.
    if active_plan()? == plan {
        // SAFETY: `guid` outlives the call.
        check(unsafe { PowerSetActiveScheme(null_mut(), &guid) })?;
    }
    Ok(())
}

/// The saved session must already contain `lid`, so that a crash after this can be undone.
pub fn hold_lid(lid: &Lid) -> Result<()> {
    restore_at_next_sign_in()?;
    write_lid(lid.plan, [DO_NOTHING; 2])
}

pub fn release_lid(lid: &Lid) -> Result<()> {
    // A plan deleted during the session has nothing left to put back.
    if plan_exists(lid.plan) {
        let current = read_lid(lid.plan)?;
        write_lid(
            lid.plan,
            restored(current, [lid.on_charger, lid.on_battery]),
        )?;
    }
    // SAFETY: Both names are static and NUL-terminated.
    unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_ONCE, RUN_ONCE_NAME) };
    Ok(())
}

/// Puts back only what wake changed, and keeps a value someone chose during the session.
fn restored(current: [u32; 2], original: [u32; 2]) -> [u32; 2] {
    [0, 1].map(|i| {
        if current[i] == DO_NOTHING {
            original[i]
        } else {
            current[i]
        }
    })
}

/// Signing out or restarting ends the worker at once, so `wake status` cleans up afterwards.
fn restore_at_next_sign_in() -> Result<()> {
    let command: Vec<u16> = format!("\"{}\" status\0", std::env::current_exe()?.display())
        .encode_utf16()
        .collect();
    // SAFETY: The names are static, and `command` is NUL-terminated and as long as stated.
    check(unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            RUN_ONCE,
            RUN_ONCE_NAME,
            REG_SZ,
            command.as_ptr().cast(),
            size_of_val(&command[..]) as u32,
        )
    })
}

pub fn lid_status(lid: &Lid) -> Result<&'static str> {
    let held = active_plan()? == lid.plan && read_lid(lid.plan)? == [DO_NOTHING; 2];
    Ok(if held {
        "stays awake when closed"
    } else {
        "may sleep when closed, because the power settings changed; stop and start again"
    })
}

pub fn read_battery() -> Result<Battery> {
    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: `status` is writable for the call.
    if unsafe { GetSystemPowerStatus(&mut status) } == 0 {
        return Err(AppError::fail("can't read the battery"));
    }
    parse_battery(&status).ok_or_else(|| AppError::fail("no usable battery found"))
}

fn parse_battery(status: &SYSTEM_POWER_STATUS) -> Option<Battery> {
    const CHARGING: u8 = 8;
    const NONE_OR_UNKNOWN: u8 = 128;
    if status.BatteryFlag & NONE_OR_UNKNOWN != 0 || status.BatteryLifePercent > 100 {
        return None;
    }
    Some(Battery {
        percent: status.BatteryLifePercent.into(),
        flow: if status.BatteryFlag & CHARGING != 0 {
            Flow::Charging
        } else if status.ACLineStatus == 0 {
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
    fn battery_status() {
        for (charger, flag, percent, flow) in [
            (1, 8, 72, Some(Flow::Charging)),
            (0, 1, 41, Some(Flow::Discharging)),
            (1, 1, 100, Some(Flow::Idle)),
            (1, 128, 50, None),
            (1, 0, 255, None),
        ] {
            let status = SYSTEM_POWER_STATUS {
                ACLineStatus: charger,
                BatteryFlag: flag,
                BatteryLifePercent: percent,
                ..Default::default()
            };
            assert_eq!(parse_battery(&status).map(|battery| battery.flow), flow);
        }
    }

    #[test]
    fn restoring_keeps_a_lid_action_chosen_during_the_session() {
        assert_eq!(restored([0, 0], [1, 2]), [1, 2]);
        assert_eq!(restored([3, 0], [1, 2]), [3, 2]);
        assert_eq!(restored([1, 2], [1, 2]), [1, 2]);
    }
}
