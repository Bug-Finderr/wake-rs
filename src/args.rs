use crate::error::{AppError, Result};
use crate::process::{self, Process};
use crate::session::Until;
use crate::{battery, platform};
use chrono::{DateTime, Days, Duration, Local, LocalResult, NaiveDateTime, NaiveTime, TimeZone};

const MAX_SECONDS: u64 = 30 * 24 * 60 * 60;

pub struct Request {
    pub no_display: bool,
    pub even_lid: bool,
    pub until: Until,
    pub reason: String,
}

pub fn parse(args: &[&str]) -> Result<Request> {
    let mut request = Request {
        no_display: false,
        even_lid: false,
        until: Until::Stopped,
        reason: "until stopped".into(),
    };
    let mut trigger = None;
    let mut args = args.iter().copied();
    while let Some(arg) = args.next() {
        let mut value = || {
            args.next()
                .ok_or_else(|| AppError::usage(format!("missing value for {arg}")))
        };
        let (until, reason) = match arg {
            "--no-display" => {
                request.no_display = true;
                continue;
            }
            "--even-lid" => {
                request.even_lid = true;
                continue;
            }
            "forever" | "indefinite" => (Until::Stopped, "until stopped".into()),
            "-t" | "--for" => timed(value()?)?,
            "--until" => clock_time(value()?)?,
            "--until-charge" => charged(value()?)?,
            "--while-pid" => {
                let pid = value()?;
                let process = pid.parse().ok().and_then(Process::find).ok_or_else(|| {
                    AppError::usage(format!("no process you can watch has pid '{pid}'"))
                })?;
                (Until::Exit(process), format!("while pid {pid} runs"))
            }
            "--while-app" => {
                let name = value()?;
                let process = process::find_app(name)
                    .ok_or_else(|| AppError::usage(format!("no running app matches '{name}'")))?;
                (
                    Until::Exit(process),
                    format!("while '{name}' (pid {}) runs", process.pid),
                )
            }
            _ if arg.starts_with('-') => {
                return Err(AppError::usage(format!("unknown flag: {arg}")));
            }
            _ => timed(arg)?,
        };
        if let Some(first) = trigger.replace(arg) {
            return Err(AppError::usage(format!(
                "conflicting triggers: {first} and {arg}"
            )));
        }
        (request.until, request.reason) = (until, reason);
    }
    Ok(request)
}

fn timed(raw: &str) -> Result<(Until, String)> {
    let seconds = duration(raw).ok_or_else(|| {
        AppError::usage(format!(
            "unknown command or invalid duration: '{raw}' (try 90s or 1h30m, maximum 30d)"
        ))
    })?;
    let end = Local::now() + Duration::seconds(seconds as i64);
    Ok((Until::Time(end.to_utc()), format!("for {raw}")))
}

fn duration(raw: &str) -> Option<u64> {
    let text = raw.trim().to_lowercase();
    let number = |text: &str| text.parse::<u32>().ok().map(u64::from);
    let seconds = number(&text).or_else(|| {
        let mut rest = text.as_str();
        let mut total = 0;
        for (unit, seconds) in [('d', 86_400), ('h', 3_600), ('m', 60), ('s', 1)] {
            if let Some((count, tail)) = rest.split_once(unit) {
                total += number(count)? * seconds;
                rest = tail;
            }
        }
        rest.is_empty().then_some(total)
    })?;
    (1..=MAX_SECONDS).contains(&seconds).then_some(seconds)
}

fn charged(raw: &str) -> Result<(Until, String)> {
    let target = raw
        .parse()
        .ok()
        .filter(|target| (1..=100).contains(target))
        .ok_or_else(|| AppError::usage("--until-charge must be 1-100"))?;
    let battery = platform::read_battery()?;
    let up = battery::must_charge(target, &battery)?;
    Ok((
        Until::Charge { target, up },
        format!("until {target}% (was {}%)", battery.percent),
    ))
}

fn clock_time(raw: &str) -> Result<(Until, String)> {
    let end = NaiveTime::parse_from_str(raw, "%H:%M")
        .ok()
        .and_then(|time| next_time(&Local::now(), time, |wall| Local.from_local_datetime(&wall)))
        .ok_or_else(|| AppError::usage(format!("--until expects HH:MM, got '{raw}'")))?;
    Ok((Until::Time(end.to_utc()), format!("until {raw}")))
}

fn next_time<Tz: TimeZone>(
    now: &DateTime<Tz>,
    time: NaiveTime,
    localize: impl Fn(NaiveDateTime) -> LocalResult<DateTime<Tz>>,
) -> Option<DateTime<Tz>> {
    [0, 1]
        .into_iter()
        .filter_map(|days| {
            let wall = (now.date_naive() + Days::new(days)).and_time(time);
            // The time doesn't exist when clocks jump over it, so take the first one that does.
            (0..=180)
                .map(|minutes| localize(wall + Duration::minutes(minutes)))
                .find(|result| !matches!(result, LocalResult::None))
        })
        .flat_map(|result| [result.clone().earliest(), result.latest()])
        .flatten()
        .filter(|candidate| candidate > now)
        .min()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{FixedOffset, NaiveDate};

    #[test]
    fn durations() {
        for (raw, seconds) in [
            ("3600", 3_600),
            ("90s", 90),
            ("1h30m", 5_400),
            ("2h45m30s", 9_930),
            ("  1H30M  ", 5_400),
            ("30d", MAX_SECONDS),
        ] {
            assert_eq!(duration(raw), Some(seconds), "{raw:?}");
        }
        for raw in [
            "",
            " ",
            "0",
            "0s",
            "status",
            "1h30",
            "30m1h",
            "1h1h",
            "m",
            "1x",
            "-5",
            "31d",
            "2592001",
            "99999999999999999999s",
        ] {
            assert_eq!(duration(raw), None, "{raw:?}");
        }
    }

    #[test]
    fn options_combine_with_one_trigger() {
        let request = parse(&["--no-display", "1h", "--even-lid"]).ok().unwrap();
        assert!(request.no_display && request.even_lid);
        assert!(matches!(request.until, Until::Time(_)));
        assert_eq!(request.reason, "for 1h");
    }

    #[test]
    fn wrong_usage_is_explained() {
        for (args, message) in [
            (&["1h", "--until", "23:00"][..], "conflicting triggers"),
            (&["forever", "1h"], "conflicting triggers"),
            (&["1h", "--help"], "unknown flag"),
            (&["statsu"], "unknown command"),
            (&["--until"], "missing value"),
            (&["--until", "24:00"], "HH:MM"),
            (&["--until-charge", "101"], "1-100"),
            (&["--while-pid", "x"], "no process"),
            (&["--while-app", " "], "no running app"),
        ] {
            match parse(args) {
                Err(AppError::Usage(text)) => assert!(text.contains(message), "{args:?}: {text}"),
                _ => panic!("{args:?} was accepted"),
            }
        }
    }

    fn at(day: u32, hour: u32, minute: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2024, 3, day)
            .unwrap()
            .and_hms_opt(hour, minute, 0)
            .unwrap()
    }

    fn zoned(wall: NaiveDateTime, offset_hours: i32) -> DateTime<FixedOffset> {
        FixedOffset::east_opt(offset_hours * 3_600)
            .unwrap()
            .from_local_datetime(&wall)
            .unwrap()
    }

    #[test]
    fn a_time_already_past_means_tomorrow() {
        let localize = |wall| LocalResult::Single(zoned(wall, 0));
        let now = zoned(at(9, 23, 0), 0);
        let next = next_time(&now, at(9, 12, 0).time(), localize).unwrap();
        assert_eq!(next, zoned(at(10, 12, 0), 0));
    }

    #[test]
    fn a_time_skipped_by_clocks_going_forward_uses_the_next_real_one() {
        let localize = |wall: NaiveDateTime| {
            if (at(10, 2, 0)..at(10, 3, 0)).contains(&wall) {
                LocalResult::None
            } else {
                LocalResult::Single(zoned(wall, -4))
            }
        };
        let now = zoned(at(10, 1, 0), -5);
        let next = next_time(&now, at(10, 2, 30).time(), localize).unwrap();
        assert_eq!(next, zoned(at(10, 3, 0), -4));
    }

    #[test]
    fn a_time_repeated_by_clocks_going_back_uses_the_one_still_ahead() {
        let localize = |wall| LocalResult::Ambiguous(zoned(wall, -4), zoned(wall, -5));
        let now = zoned(at(3, 1, 45), -4);
        let next = next_time(&now, at(3, 1, 30).time(), localize).unwrap();
        assert_eq!(next, zoned(at(3, 1, 30), -5));
    }
}
