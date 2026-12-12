//! Five-field cron expressions (`minute hour day-of-month month day-of-week`) in a time zone.
//!
//! Written here because the `cron` crate wants a seconds field and counts weekdays from 1:
//! `30 8 * * 1-5` from a crontab would run Sunday to Thursday.

use std::str::FromStr;

use chrono::{DateTime, Datelike, Days, NaiveDate, TimeZone, Utc};
use chrono_tz::Tz;

/// How far ahead a run is looked for: `0 0 29 2 *` can be eight years away.
const HORIZON_DAYS: u64 = 366 * 9;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cron {
    /// Bit `n` is set when the value `n` matches.
    minute: u64,
    hour: u64,
    day: u64,
    month: u64,
    weekday: u64,
    /// With both a day of month and a weekday given, either one is enough.
    either_day: bool,
}

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];
const WEEKDAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];

fn field(name: &str, text: &str, min: u32, max: u32, names: &[&str]) -> Result<u64, String> {
    let bad = |why: &str| format!("{name} `{text}`: {why}");
    let value = |v: &str| -> Result<u32, String> {
        let v = v.to_ascii_lowercase();
        if let Some(i) = names.iter().position(|n| *n == v) {
            // Month names start at 1, weekday names at 0.
            return Ok(i as u32 + min);
        }
        match v.parse::<u32>() {
            Ok(n) if v.chars().all(|c| c.is_ascii_digit()) && (min..=max).contains(&n) => Ok(n),
            _ => Err(bad(&format!("`{v}` is not {min}-{max}"))),
        }
    };
    let mut bits = 0u64;
    for part in text.split(',') {
        let (range, step) = match part.split_once('/') {
            Some((r, s)) => match s.parse::<u32>() {
                Ok(n) if n > 0 => (r, Some(n)),
                _ => return Err(bad("the step must be a number above 0")),
            },
            None => (part, None),
        };
        let (from, to) = if range == "*" {
            (min, max)
        } else if let Some((a, b)) = range.split_once('-') {
            (value(a)?, value(b)?)
        } else {
            let v = value(range)?;
            // `5/10` means from 5 on.
            (v, if step.is_some() { max } else { v })
        };
        if from > to {
            return Err(bad("the range is backwards"));
        }
        for v in (from..=to).step_by(step.unwrap_or(1) as usize) {
            bits |= 1 << v;
        }
    }
    Ok(bits)
}

impl FromStr for Cron {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let parts: Vec<&str> = s.split_whitespace().collect();
        let &[minute, hour, day, month, weekday] = parts.as_slice() else {
            return Err(format!(
                "a cron expression has 5 fields (minute hour day month weekday), not {}",
                parts.len()
            ));
        };
        let mut weekdays = field("weekday", weekday, 0, 7, &WEEKDAYS)?;
        // Sunday is 0 and 7.
        if weekdays & (1 << 7) != 0 {
            weekdays = (weekdays | 1) & 0x7f;
        }
        let cron = Self {
            minute: field("minute", minute, 0, 59, &[])?,
            hour: field("hour", hour, 0, 23, &[])?,
            day: field("day", day, 1, 31, &[])?,
            month: field("month", month, 1, 12, &MONTHS)?,
            weekday: weekdays,
            either_day: !day.starts_with('*') && !weekday.starts_with('*'),
        };
        // `0 0 31 2 *` is well-formed but never comes.
        if cron.next_after(Utc::now(), Tz::UTC).is_none() {
            return Err(format!("`{s}` never happens"));
        }
        Ok(cron)
    }
}

impl Cron {
    fn on(&self, d: NaiveDate) -> bool {
        let has = |bits: u64, v: u32| bits & (1 << v) != 0;
        let day = has(self.day, d.day());
        let weekday = has(self.weekday, d.weekday().num_days_from_sunday());
        has(self.month, d.month())
            && if self.either_day {
                day || weekday
            } else {
                day && weekday
            }
    }

    /// The first run after `after`. A local time that a clock change skips runs when the clocks
    /// have moved on; one that happens twice runs the first time.
    pub fn next_after(&self, after: DateTime<Utc>, tz: Tz) -> Option<DateTime<Utc>> {
        let first = after.with_timezone(&tz).date_naive();
        for offset in 0..HORIZON_DAYS {
            let date = first.checked_add_days(Days::new(offset))?;
            if !self.on(date) {
                continue;
            }
            for hour in (0..24).filter(|h| self.hour & (1 << h) != 0) {
                for minute in (0..60).filter(|m| self.minute & (1 << m) != 0) {
                    let local = date.and_hms_opt(hour, minute, 0)?;
                    let at = tz.from_local_datetime(&local).earliest().or_else(|| {
                        // Inside a gap: the offset of an hour or so earlier still applies.
                        let before = local.checked_sub_signed(chrono::Duration::hours(3))?;
                        let known = tz.from_local_datetime(&before).earliest()?;
                        Some(known + chrono::Duration::hours(3))
                    });
                    if let Some(at) = at.map(|a| a.with_timezone(&Utc))
                        && at > after
                    {
                        return Some(at);
                    }
                }
            }
        }
        None
    }

    /// The next `n` runs.
    pub fn upcoming(&self, after: DateTime<Utc>, tz: Tz, n: usize) -> Vec<DateTime<Utc>> {
        std::iter::successors(self.next_after(after, tz), |at| self.next_after(*at, tz))
            .take(n)
            .collect()
    }
}

/// An IANA time zone name.
pub fn parse_zone(name: &str) -> Result<Tz, String> {
    name.trim()
        .parse()
        .map_err(|_| format!("unknown time zone `{name}`"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runs(expr: &str, zone: &str, after: &str, n: usize) -> Vec<String> {
        let after = DateTime::parse_from_rfc3339(after).unwrap().to_utc();
        let tz = parse_zone(zone).unwrap();
        expr.parse::<Cron>()
            .unwrap()
            .upcoming(after, tz, n)
            .into_iter()
            .map(|t| t.with_timezone(&tz).format("%a %m-%d %H:%M").to_string())
            .collect()
    }

    #[test]
    fn weekdays_count_like_a_crontab() {
        // 2026-03-06 is a Friday.
        let after = "2026-03-06T00:00:00Z";
        assert_eq!(
            runs("30 8 * * 1-5", "Asia/Tokyo", after, 3),
            ["Mon 03-09 08:30", "Tue 03-10 08:30", "Wed 03-11 08:30"]
        );
        assert_eq!(runs("0 9 * * 7", "UTC", after, 1), ["Sun 03-08 09:00"]);
        assert_eq!(runs("0 9 * * sun", "UTC", after, 1), ["Sun 03-08 09:00"]);
        assert_eq!(runs("0 9 * * 5-7", "UTC", after, 3).len(), 3);
    }

    #[test]
    fn lists_steps_and_names() {
        let after = "2026-01-01T00:00:00Z";
        assert_eq!(
            runs("*/20 6,18 * feb *", "UTC", after, 4),
            [
                "Sun 02-01 06:00",
                "Sun 02-01 06:20",
                "Sun 02-01 06:40",
                "Sun 02-01 18:00"
            ]
        );
        assert_eq!(runs("5/30 0 * * *", "UTC", after, 2)[1], "Thu 01-01 00:35");
        // Either the 13th or a Friday.
        assert_eq!(
            runs("0 0 13 * 5", "UTC", after, 3),
            ["Fri 01-02 00:00", "Fri 01-09 00:00", "Tue 01-13 00:00"]
        );
        assert_eq!(runs("0 0 29 2 *", "UTC", after, 1), ["Tue 02-29 00:00"]);
    }

    #[test]
    fn clock_changes() {
        // New York skips 02:30 on 2026-03-08 and has 01:30 twice on 2026-11-01.
        let ny = "America/New_York";
        assert_eq!(
            runs("30 2 * * *", ny, "2026-03-08T05:00:00Z", 2),
            ["Sun 03-08 03:30", "Mon 03-09 02:30"]
        );
        assert_eq!(
            runs("30 1 * * *", ny, "2026-11-01T04:00:00Z", 2),
            ["Sun 11-01 01:30", "Mon 11-02 01:30"]
        );
    }

    #[test]
    fn refuses_nonsense() {
        for bad in [
            "",
            "* * * *",
            "0 0 8 * * *",
            "60 * * * *",
            "* 24 * * *",
            "* * 0 * *",
            "*/0 * * * *",
            "5-1 * * * *",
            "+5 * * * *",
            "0 0 31 2 *",
            "* * * * 8",
            "a * * * *",
        ] {
            assert!(bad.parse::<Cron>().is_err(), "{bad}");
        }
        assert!(parse_zone("Mars/Base").is_err());
    }
}
