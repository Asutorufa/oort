//! Days and quiet hours in a bot's own time zone.

use chrono::{
    DateTime, Days, Duration, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Timelike, Utc,
};
use chrono_tz::Tz;

/// The instant a local time stands for. One that a clock change skips is when the clocks have
/// moved on, one that happens twice is the first.
pub fn instant(local: NaiveDateTime, tz: Tz) -> DateTime<Utc> {
    let at = tz.from_local_datetime(&local).earliest().or_else(|| {
        let before = tz
            .from_local_datetime(&(local - Duration::hours(3)))
            .earliest()?;
        Some(before + Duration::hours(3))
    });
    at.map_or_else(|| local.and_utc(), |a| a.to_utc())
}

fn at_minute(day: NaiveDate, minute: u32) -> NaiveDateTime {
    day.and_time(NaiveTime::MIN) + Duration::minutes(i64::from(minute))
}

/// When the local day of `now` began.
pub fn day_start(now: DateTime<Utc>, tz: Tz) -> DateTime<Utc> {
    instant(at_minute(now.with_timezone(&tz).date_naive(), 0), tz)
}

/// When the next local day begins.
pub fn next_day(now: DateTime<Utc>, tz: Tz) -> DateTime<Utc> {
    let day = now.with_timezone(&tz).date_naive() + Days::new(1);
    instant(at_minute(day, 0), tz)
}

/// When the quiet hours `now` falls into end; `None` outside of them. `hours` are minutes after
/// midnight and may wrap around it; equal ones mean no quiet hours.
pub fn quiet_until(now: DateTime<Utc>, tz: Tz, hours: (u32, u32)) -> Option<DateTime<Utc>> {
    let (start, end) = hours;
    let local = now.with_timezone(&tz);
    let minute = local.hour() * 60 + local.minute();
    let (quiet, tomorrow) = if start <= end {
        ((start..end).contains(&minute), false)
    } else {
        (minute >= start || minute < end, minute >= start)
    };
    quiet.then(|| {
        let day = local.date_naive() + Days::new(u64::from(tomorrow));
        // Clocks that go back can leave the end behind.
        instant(at_minute(day, end), tz).max(now + Duration::minutes(1))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono_tz::{America::New_York, Asia::Tokyo};

    fn utc(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().to_utc()
    }

    #[test]
    fn quiet_hours_are_the_bots_own() {
        let night = (23 * 60, 7 * 60 + 30);
        // 23:30 and 03:00 in Tokyo.
        let end = Some(utc("2026-12-23T22:30:00Z"));
        assert_eq!(quiet_until(utc("2026-12-23T14:30:00Z"), Tokyo, night), end);
        assert_eq!(quiet_until(utc("2026-12-23T18:00:00Z"), Tokyo, night), end);
        assert_eq!(quiet_until(utc("2026-12-23T22:30:00Z"), Tokyo, night), None);
        // The same instants are day time in New York.
        assert_eq!(
            quiet_until(utc("2026-12-23T14:30:00Z"), New_York, night),
            None
        );
        let noon = (12 * 60, 13 * 60);
        assert_eq!(
            quiet_until(utc("2026-12-23T03:10:00Z"), Tokyo, noon),
            Some(utc("2026-12-23T04:00:00Z"))
        );
        assert_eq!(
            quiet_until(utc("2026-12-23T03:10:00Z"), Tokyo, (720, 720)),
            None
        );
    }

    #[test]
    fn days_begin_at_local_midnight() {
        let now = utc("2026-12-23T16:00:00Z");
        assert_eq!(day_start(now, Tokyo), utc("2026-12-23T15:00:00Z"));
        assert_eq!(next_day(now, Tokyo), utc("2026-12-24T15:00:00Z"));
        // The clocks go forward at 02:00: that day has 23 hours, and 02:30 does not happen.
        let spring = utc("2026-03-08T12:00:00Z");
        assert_eq!(
            next_day(spring, New_York) - day_start(spring, New_York),
            Duration::hours(23)
        );
        let gap = quiet_until(utc("2026-03-08T06:30:00Z"), New_York, (0, 150));
        assert_eq!(gap, Some(utc("2026-03-08T07:30:00Z")));
    }
}
