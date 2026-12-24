//! When a follow-up is due, and what becomes of one that cannot be sent then.

use chrono::{DateTime, Duration, NaiveDateTime, Utc};
use chrono_tz::Tz;

use crate::clock;

/// Follow-ups a bot may have pending.
pub const MAX_PENDING: u32 = 10;
/// Looked at this often at most: deciding costs tokens, and a second look is for a conversation
/// that went on or a provider that failed.
pub const MAX_ATTEMPTS: u32 = 2;
/// One that nobody looked at in time (the server was down) is dropped rather than sent late.
pub const GRACE: Duration = Duration::hours(2);

const MIN_AHEAD: Duration = Duration::minutes(5);
const MAX_AHEAD: Duration = Duration::days(60);
/// After its time, a follow-up waits at most this long for limits to let it through.
const MAX_WAIT: Duration = Duration::hours(24);
const MAX_JITTER: Duration = Duration::minutes(15);

/// Reads `at` (RFC 3339, or a local time without an offset) or `in_minutes`.
pub fn due(
    at: Option<&str>,
    in_minutes: Option<i64>,
    now: DateTime<Utc>,
    tz: Tz,
) -> Result<DateTime<Utc>, String> {
    let due = match (at, in_minutes) {
        (Some(s), None) => parse(s.trim(), tz)
            .ok_or_else(|| format!("`at` is not a time like 2026-12-24T18:30: `{s}`"))?,
        (None, Some(m)) => Duration::try_minutes(m)
            .and_then(|d| now.checked_add_signed(d))
            .ok_or("`in_minutes` is out of range")?,
        _ => return Err("give either `at` or `in_minutes`".into()),
    };
    if due < now + MIN_AHEAD {
        return Err(format!(
            "that is not at least {} minutes from now ({})",
            MIN_AHEAD.num_minutes(),
            now.with_timezone(&tz).format("%Y-%m-%dT%H:%M %Z")
        ));
    }
    if due > now + MAX_AHEAD {
        return Err(format!(
            "that is more than {} days from now",
            MAX_AHEAD.num_days()
        ));
    }
    Ok(due)
}

fn parse(s: &str, tz: Tz) -> Option<DateTime<Utc>> {
    if let Ok(t) = DateTime::parse_from_rfc3339(s) {
        return Some(t.to_utc());
    }
    [
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%d %H:%M",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M:%S",
    ]
    .iter()
    .find_map(|f| NaiveDateTime::parse_from_str(s, f).ok())
    .map(|t| clock::instant(t, tz))
}

/// A little later than asked, so that it does not come on the minute like an alarm. `random` is
/// any number.
pub fn jitter(due: DateTime<Utc>, now: DateTime<Utc>, random: u64) -> DateTime<Utc> {
    let most = ((due - now) / 10).min(MAX_JITTER).num_seconds().max(0) as u64;
    due + Duration::seconds((random % (most + 1)) as i64)
}

/// Whether one due at `due` may still wait until `next`.
pub fn may_wait(due: DateTime<Utc>, next: DateTime<Utc>) -> bool {
    next <= due + MAX_WAIT
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono_tz::Asia::Tokyo;

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().to_utc()
    }

    #[test]
    fn times_are_the_bots_unless_they_say_otherwise() {
        let now = at("2026-12-23T06:00:00Z");
        let due = |s| due(Some(s), None, now, Tokyo);
        assert_eq!(due("2026-12-24T18:30"), Ok(at("2026-12-24T09:30:00Z")));
        assert_eq!(due("2026-12-24 18:30:00"), Ok(at("2026-12-24T09:30:00Z")));
        assert_eq!(due("2026-12-24T18:30:00Z"), Ok(at("2026-12-24T18:30:00Z")));
        assert!(due("tomorrow").is_err());
        assert!(
            due("2026-12-23T15:02")
                .unwrap_err()
                .contains("2026-12-23T15:00 JST")
        );
        assert!(due("2027-12-23T15:02").is_err());
        let rel = |m| super::due(None, Some(m), now, Tokyo);
        assert_eq!(rel(90), Ok(at("2026-12-23T07:30:00Z")));
        assert!(rel(0).is_err() && rel(i64::MAX).is_err());
        assert!(super::due(Some("2026-12-24T18:30"), Some(5), now, Tokyo).is_err());
    }

    #[test]
    fn jitter_is_a_tenth_and_at_most_a_quarter_hour() {
        let now = at("2026-12-23T06:00:00Z");
        for r in [0, 1, 359, 360, 12_345_678_901] {
            let soon = jitter(now + Duration::hours(1), now, r) - now - Duration::hours(1);
            assert!((0..=360).contains(&soon.num_seconds()), "{soon}");
            let late = jitter(now + Duration::days(9), now, r) - now - Duration::days(9);
            assert!((0..=900).contains(&late.num_seconds()), "{late}");
        }
        assert!(may_wait(now, now + Duration::hours(24)));
        assert!(!may_wait(now, now + Duration::hours(25)));
    }
}
