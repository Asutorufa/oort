//! Coming back to something a bot made a note of.

use std::sync::Arc;

use chrono::{DateTime, Duration, Utc};
use oort_agent::SessionStatus;
use oort_proactive::prompt::Why;
use oort_proactive::{check, when};
use oort_storage::notifications::WEB_CHANNEL;
use oort_storage::proactive::FollowUp;

use super::decide::{Decided, decide};
use super::gate::{Bot, standing};
use crate::api::ApiError;
use crate::channels::proactive::{self as chats, DirectChat};
use crate::manager::SessionManager;

const KIND: &str = "follow_up";

/// Until the chat's session is looked at again while it is busy.
const BUSY: Duration = Duration::minutes(10);
/// The same for a chat without a session (it was deleted): the next message starts one.
const UNBOUND: Duration = Duration::hours(1);

/// What to do with a follow-up.
enum Next {
    /// `sent`, `silent`, `cancelled` or `error`, and why.
    End(&'static str, Option<String>),
    At(DateTime<Utc>, String),
}

/// Goes through what is due for the bot, one after the other: each one sent changes what the
/// limits say about the next.
pub(super) async fn run_due(m: &Arc<SessionManager>, bot: &str) -> Result<(), ApiError> {
    let store = &m.registry().followups;
    let closing = m.closing();
    for f in store.pending_followups(bot).await? {
        let now = Utc::now();
        // Those left when the server stops are looked at by the next process.
        if f.next_at > now.timestamp_millis() || closing.is_cancelled() {
            break;
        }
        let next = match look(m, &f, now).await {
            Ok(n) => n,
            Err(e) => retry(&f, now, "error", e.to_string()),
        };
        let due = DateTime::from_timestamp_millis(f.due_at).unwrap_or(now);
        let next = match next {
            Next::At(at, why) if !when::may_wait(due, at) => Next::End("cancelled", Some(why)),
            n => n,
        };
        match next {
            Next::End(status, why) => {
                store.end_followup(&f.id, status, why.as_deref()).await?;
            }
            Next::At(at, why) => {
                let at = when::jitter(at, now, super::random());
                store
                    .postpone_followup(&f.id, at.timestamp_millis(), &why)
                    .await?;
            }
        }
    }
    Ok(())
}

/// Once more in a while, unless it was tried often enough.
fn retry(f: &FollowUp, now: DateTime<Utc>, status: &'static str, why: String) -> Next {
    // The row is as it was before this attempt.
    match f.attempts + 1 >= when::MAX_ATTEMPTS {
        true => Next::End(status, Some(why)),
        false => Next::At(now + Duration::minutes(15), why),
    }
}

async fn look(m: &Arc<SessionManager>, f: &FollowUp, now: DateTime<Utc>) -> Result<Next, ApiError> {
    let end = |why: &str| Ok(Next::End("cancelled", Some(why.to_string())));
    let next_at = DateTime::from_timestamp_millis(f.next_at).unwrap_or(now);
    if now > next_at + when::GRACE {
        return end("nobody was there at its time");
    }
    let bot = match Bot::load(m, &f.bot_id).await {
        Ok(b) => b,
        // Trying again changes nothing.
        Err(ApiError::NotFound(_) | ApiError::BadRequest(_)) => {
            return end("it is no bot any more");
        }
        Err(e) => return Err(e),
    };
    let Some(binding) = chats::find(m, &f.chat()).await? else {
        if f.channel_id == WEB_CHANNEL {
            // Its session is the chat: no other one will take its place.
            return end("the chat was archived, or goes on in a messaging app");
        }
        return Ok(Next::At(now + UNBOUND, "the chat has no session".into()));
    };
    // `/new` may have started another one, with another bot.
    let talks_to = Bot::of_session(m, &binding.session_id).await?;
    if talks_to.is_none_or(|b| b.id != bot.id) {
        return end("the chat talks to someone else now");
    }
    let chat = match DirectChat::of(m, binding).await {
        Ok(c) => c.binding,
        Err(e) => return end(&e.to_string()),
    };
    let standing = standing(m, &bot, &chat, now).await?;
    if let Err(b) = check(&bot.settings, bot.tz, &standing.facts, now) {
        return Ok(match b.retry_at {
            Some(at) => Next::At(at, b.reason.to_string()),
            None => Next::End("cancelled", Some(b.reason.to_string())),
        });
    }
    let session = m.store().load_state(&chat.session_id).await?;
    if session.meta.status != SessionStatus::Idle {
        return Ok(Next::At(now + BUSY, "the chat's session was busy".into()));
    }
    if !m.registry().followups.start_followup(&f.id).await? {
        // Cancelled a moment ago; ending it again changes nothing.
        return end("cancelled");
    }
    let why = Why::FollowUp {
        intent: f.intent.clone(),
        noted: DateTime::from_timestamp_millis(f.created_at).unwrap_or(now),
    };
    Ok(match decide(m, &bot, &chat, &standing, KIND, why).await? {
        Decided::Sent => Next::End("sent", None),
        Decided::Silent(why) => {
            Next::End("silent", Some(crate::plugins::clip(&why, 500).to_string()))
        }
        Decided::Cancelled(why) => Next::End("cancelled", Some(why)),
        Decided::Stopped(why) => retry(f, now, "cancelled", why),
        Decided::Failed(why) => retry(f, now, "error", why),
    })
}
