//! The limits every message a bot sends by itself has to pass.

use std::fmt;

use chrono::{DateTime, Duration, Utc};
use chrono_tz::Tz;
use oort_channels::rules::parse_quiet_hours;
use oort_storage::proactive::ProactiveSettings;

use crate::clock;

/// After a message of the user's, the conversation counts as going on for so long.
pub const ACTIVE_FOR: Duration = Duration::minutes(10);

/// Each unanswered message doubles the wait, at most so many times.
const MAX_DOUBLINGS: u32 = 6;

/// What is known about the bot and the chat now.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Facts {
    /// `/proactive off` in the chat.
    pub muted: bool,
    /// By the bot, in all chats, since its local midnight.
    pub sent_today: u32,
    pub spent_today_usd: f64,
    /// The bot's last message to this chat by itself.
    pub last_sent_at: Option<DateTime<Utc>>,
    /// How many of those in a row nobody answered (see [`unanswered`]).
    pub unanswered: u32,
    /// The last thing the user wrote there, commands aside.
    pub last_user_at: Option<DateTime<Utc>>,
}

/// Why nothing may be sent now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    Disabled,
    Muted,
    Unanswered,
    Budget,
    DailyLimit,
    QuietHours,
    /// The user is in the middle of a conversation.
    Active,
    Cooldown,
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Disabled => "the bot's outreach is switched off",
            Self::Muted => "outreach was switched off in the chat",
            Self::Unanswered => "the last messages were not answered",
            Self::Budget => "today's budget for outreach is used up",
            Self::DailyLimit => "today's limit of messages is reached",
            Self::QuietHours => "it is within the quiet hours",
            Self::Active => "the user is in the middle of a conversation",
            Self::Cooldown => "the last message was too recent",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Block {
    pub reason: Reason,
    /// When to look again; `None`: only the user changes it.
    pub retry_at: Option<DateTime<Utc>>,
}

/// Messages in a row without an answer: none once the user wrote after the last one.
pub fn unanswered(
    stored: u32,
    last_sent_at: Option<DateTime<Utc>>,
    last_user_at: Option<DateTime<Utc>>,
) -> u32 {
    match (last_sent_at, last_user_at) {
        (Some(sent), Some(user)) if user > sent => 0,
        (None, _) => 0,
        _ => stored,
    }
}

fn block(reason: Reason, retry_at: Option<DateTime<Utc>>) -> Result<(), Block> {
    Err(Block { reason, retry_at })
}

pub fn check(s: &ProactiveSettings, tz: Tz, f: &Facts, now: DateTime<Utc>) -> Result<(), Block> {
    if !s.enabled {
        return block(Reason::Disabled, None);
    }
    if f.muted {
        return block(Reason::Muted, None);
    }
    if f.unanswered >= s.max_unanswered {
        return block(Reason::Unanswered, None);
    }
    if s.daily_budget_usd.is_some_and(|b| f.spent_today_usd >= b) {
        return block(Reason::Budget, Some(clock::next_day(now, tz)));
    }
    if f.sent_today >= s.daily_limit {
        return block(Reason::DailyLimit, Some(clock::next_day(now, tz)));
    }
    let quiet = s.quiet_hours.as_deref().and_then(parse_quiet_hours);
    if let Some(end) = quiet.and_then(|q| clock::quiet_until(now, tz, q)) {
        return block(Reason::QuietHours, Some(end));
    }
    if let Some(at) = f
        .last_user_at
        .map(|at| at + ACTIVE_FOR)
        .filter(|at| *at > now)
    {
        return block(Reason::Active, Some(at));
    }
    let wait = Duration::seconds(i64::from(s.cooldown_secs) << f.unanswered.min(MAX_DOUBLINGS));
    if let Some(at) = f.last_sent_at.map(|at| at + wait).filter(|at| *at > now) {
        return block(Reason::Cooldown, Some(at));
    }
    Ok(())
}

/// What a person may set.
pub fn validate(s: &ProactiveSettings) -> Result<(), String> {
    if let Some(q) = &s.quiet_hours
        && parse_quiet_hours(q).is_none()
    {
        return Err(format!("quiet hours `{q}` are not HH:MM-HH:MM"));
    }
    if !(1..=24).contains(&s.daily_limit) {
        return Err("`daily_limit` must be 1-24".into());
    }
    if s.cooldown_secs > 7 * 86400 {
        return Err("`cooldown_secs` is at most a week".into());
    }
    if !(1..=20).contains(&s.max_unanswered) {
        return Err("`max_unanswered` must be 1-20".into());
    }
    if s.heartbeats_per_day > crate::heartbeat::MAX_PER_DAY {
        return Err("`heartbeats_per_day` must be 0-3".into());
    }
    let pin = (&s.heartbeat_channel_id, &s.heartbeat_chat_id);
    if pin.0.is_some() != pin.1.is_some() || (pin.0.is_none() && s.heartbeat_thread_id.is_some()) {
        return Err("`heartbeat_channel_id` and `heartbeat_chat_id` go together".into());
    }
    if s.daily_budget_usd
        .is_some_and(|b| !b.is_finite() || b <= 0.0)
    {
        return Err("`daily_budget_usd` must be more than 0".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono_tz::Asia::Tokyo;

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().to_utc()
    }

    fn on() -> ProactiveSettings {
        ProactiveSettings {
            enabled: true,
            timezone: "Asia/Tokyo".into(),
            quiet_hours: Some("22:00-08:00".into()),
            daily_limit: 2,
            cooldown_secs: 3600,
            max_unanswered: 3,
            daily_budget_usd: Some(0.5),
            ..Default::default()
        }
    }

    #[test]
    fn each_limit_says_when_to_look_again() {
        // 15:00 in Tokyo.
        let now = at("2026-12-23T06:00:00Z");
        let midnight = Some(at("2026-12-23T15:00:00Z"));
        let is = |s: &ProactiveSettings, f: Facts, now| {
            check(s, Tokyo, &f, now).map_err(|b| (b.reason, b.retry_at))
        };
        assert_eq!(is(&on(), Facts::default(), now), Ok(()));
        let off = ProactiveSettings {
            enabled: false,
            ..on()
        };
        assert_eq!(
            is(&off, Facts::default(), now),
            Err((Reason::Disabled, None))
        );
        let f = Facts {
            muted: true,
            ..Default::default()
        };
        assert_eq!(is(&on(), f, now), Err((Reason::Muted, None)));
        let f = Facts {
            sent_today: 2,
            ..Default::default()
        };
        assert_eq!(is(&on(), f, now), Err((Reason::DailyLimit, midnight)));
        let f = Facts {
            spent_today_usd: 0.5,
            ..Default::default()
        };
        assert_eq!(is(&on(), f, now), Err((Reason::Budget, midnight)));
        let late = at("2026-12-23T14:00:00Z");
        assert_eq!(
            is(&on(), Facts::default(), late),
            Err((Reason::QuietHours, Some(at("2026-12-23T23:00:00Z"))))
        );
        let f = Facts {
            last_user_at: Some(at("2026-12-23T05:55:00Z")),
            ..Default::default()
        };
        assert_eq!(
            is(&on(), f, now),
            Err((Reason::Active, Some(at("2026-12-23T06:05:00Z"))))
        );
    }

    #[test]
    fn silence_backs_off_and_an_answer_resets_it() {
        let now = at("2026-12-23T06:00:00Z");
        let sent = Some(at("2026-12-23T04:30:00Z"));
        let facts = |n| Facts {
            last_sent_at: sent,
            unanswered: n,
            ..Default::default()
        };
        assert_eq!(check(&on(), Tokyo, &facts(0), now), Ok(()));
        // One unanswered message: two hours instead of one.
        let b = check(&on(), Tokyo, &facts(1), now).unwrap_err();
        assert_eq!(
            (b.reason, b.retry_at),
            (Reason::Cooldown, Some(at("2026-12-23T06:30:00Z")))
        );
        let b = check(&on(), Tokyo, &facts(3), now).unwrap_err();
        assert_eq!((b.reason, b.retry_at), (Reason::Unanswered, None));

        assert_eq!(unanswered(2, sent, None), 2);
        assert_eq!(unanswered(2, sent, Some(at("2026-12-23T04:00:00Z"))), 2);
        assert_eq!(unanswered(2, sent, Some(now)), 0);
        assert_eq!(unanswered(0, None, None), 0);
    }

    #[test]
    fn settings_out_of_range_are_refused() {
        assert_eq!(validate(&on()), Ok(()));
        let bad = |f: fn(&mut ProactiveSettings)| {
            let mut s = on();
            f(&mut s);
            validate(&s).is_err()
        };
        assert!(bad(|s| s.quiet_hours = Some("night".into())));
        assert!(bad(|s| s.daily_limit = 0));
        assert!(bad(|s| s.heartbeats_per_day = 4));
        assert!(bad(|s| s.max_unanswered = 0));
        assert!(bad(|s| s.heartbeat_chat_id = Some("c".into())));
        assert!(bad(|s| s.heartbeat_thread_id = Some("t".into())));
        assert!(bad(|s| s.daily_budget_usd = Some(0.0)));
        assert!(bad(|s| s.cooldown_secs = 8 * 86400));
    }
}
