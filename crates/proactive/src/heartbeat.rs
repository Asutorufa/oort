//! When a bot looks by itself whether there is something to say: a few times a day, never at the
//! same time.

use chrono::{DateTime, Days, Duration, NaiveTime, Utc};
use chrono_tz::Tz;

use crate::clock;

pub const MAX_PER_DAY: u32 = 3;
/// One found later than this (the server was down) is left out.
pub const GRACE: Duration = Duration::minutes(30);

/// The next time after `now`. The hours that are not `quiet` (minutes after local midnight, as in
/// [`clock::quiet_until`]) are cut into `per_day` equal parts, and each gets one time somewhere in
/// it. `started` is the first planning: what is left of the current part counts then too.
/// `random` is any number.
pub fn next(
    now: DateTime<Utc>,
    tz: Tz,
    quiet: Option<(u32, u32)>,
    per_day: u32,
    started: bool,
    random: u64,
) -> DateTime<Utc> {
    const DAY: u32 = 24 * 60;
    let per_day = per_day.clamp(1, MAX_PER_DAY);
    let (from, len) = match quiet {
        Some((start, end)) if start != end => (end, (start + DAY - end) % DAY),
        _ => (0, DAY),
    };
    let today = now.with_timezone(&tz).date_naive();
    // The part going on may belong to yesterday.
    let parts = (0..4).flat_map(|d| (0..per_day).map(move |i| (d, i)));
    for (d, i) in parts {
        let first = (today + Days::new(d) - Days::new(1)).and_time(NaiveTime::MIN);
        let at = |i| {
            let minute = from + len * i / per_day;
            clock::instant(first + Duration::minutes(i64::from(minute)), tz)
        };
        let (mut begin, end) = (at(i), at(i + 1));
        if begin <= now {
            if !started {
                continue;
            }
            begin = now + Duration::minutes(5);
        }
        // Over already, or lost to a clock change: 02:15-03:00 when 02:00 becomes 03:00.
        if begin >= end {
            continue;
        }
        let secs = (end - begin).num_seconds().max(1) as u64;
        return begin + Duration::seconds((random % secs) as i64);
    }
    // Every part of the next days is in the past only for a clock that is off.
    now + Duration::days(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono_tz::Asia::Tokyo;

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().to_utc()
    }

    #[test]
    fn each_part_of_the_day_gets_one() {
        let night = Some((22 * 60, 8 * 60));
        // 08:00-15:00 and 15:00-22:00 in Tokyo; it is 10:00.
        let now = at("2026-12-23T01:00:00Z");
        for random in [0, 1, 7 * 3600 - 1, 7 * 3600, u64::MAX] {
            let one = next(now, Tokyo, night, 2, false, random);
            assert!(
                (at("2026-12-23T06:00:00Z")..at("2026-12-23T13:00:00Z")).contains(&one),
                "{one}"
            );
            // From there on the next day.
            let two = next(one, Tokyo, night, 2, false, random);
            assert!(
                (at("2026-12-23T23:00:00Z")..at("2026-12-24T06:00:00Z")).contains(&two),
                "{two}"
            );
            assert_eq!(clock::quiet_until(two, Tokyo, (22 * 60, 8 * 60)), None);
            let first = next(now, Tokyo, night, 2, true, random);
            assert!(
                (now..at("2026-12-23T06:00:00Z")).contains(&first),
                "{first}"
            );
        }
        assert_ne!(
            next(now, Tokyo, night, 2, false, 100),
            next(now, Tokyo, night, 2, false, 5000)
        );
    }

    #[test]
    fn a_part_the_clocks_skip_is_left_out() {
        use chrono_tz::America::New_York;
        // Awake from 02:15 to 03:00 only; that night 02:00 becomes 03:00.
        let quiet = (3 * 60, 2 * 60 + 15);
        let t = next(
            at("2026-03-08T05:00:00Z"),
            New_York,
            Some(quiet),
            1,
            false,
            0,
        );
        assert_eq!(t, at("2026-03-09T06:15:00Z"));
        assert_eq!(clock::quiet_until(t, New_York, quiet), None);
    }

    #[test]
    fn any_quiet_hours_leave_a_time() {
        let now = at("2026-12-23T18:30:00Z");
        for quiet in [
            None,
            Some((0, 0)),
            Some((720, 780)),
            Some((60, 59)),
            Some((1320, 480)),
        ] {
            for n in 1..=3 {
                let t = next(now, Tokyo, quiet, n, false, 12345);
                assert!(t > now && t < now + Duration::days(2), "{quiet:?} {n}: {t}");
                if let Some(q) = quiet {
                    assert_eq!(clock::quiet_until(t, Tokyo, q), None, "{quiet:?} {n}: {t}");
                }
            }
        }
    }
}
