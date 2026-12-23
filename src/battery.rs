use crate::error::{AppError, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    Charging,
    Discharging,
    Idle,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Battery {
    pub percent: i32,
    pub flow: Flow,
}

/// Whether the battery has to charge, rather than run down, to reach `target`.
pub fn must_charge(target: i32, battery: &Battery) -> Result<bool> {
    let state = match battery.flow {
        Flow::Charging => return Ok(true),
        Flow::Discharging if battery.percent >= target => return Ok(false),
        Flow::Idle if battery.percent == target => return Ok(true),
        Flow::Discharging => "discharging",
        Flow::Idle => "not charging or discharging",
    };
    Err(AppError::usage(format!(
        "the battery is {state} at {}%, so it can't reach {target}%",
        battery.percent
    )))
}

pub fn reached(target: i32, up: bool, battery: &Battery) -> bool {
    if up {
        battery.percent >= target
    } else {
        battery.percent <= target
    }
}

#[cfg(test)]
mod tests {
    use super::Flow::{Charging, Discharging, Idle};
    use super::*;

    #[test]
    fn a_target_is_met_awaited_or_unreachable() {
        for (percent, flow, met) in [
            (60, Charging, Some(false)),
            (80, Charging, Some(true)),
            (90, Charging, Some(true)),
            (90, Discharging, Some(false)),
            (80, Discharging, Some(true)),
            (70, Discharging, None),
            (80, Idle, Some(true)),
            (70, Idle, None),
            (100, Idle, None),
        ] {
            let battery = Battery { percent, flow };
            let up = must_charge(80, &battery).ok();
            assert_eq!(up.map(|up| reached(80, up, &battery)), met, "{battery:?}");
        }
    }
}
