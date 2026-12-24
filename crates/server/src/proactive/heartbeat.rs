//! Looking by itself, a few times a day, whether there is something to say.

use std::sync::Arc;

use chrono::{DateTime, Utc};
use oort_agent::SessionStatus;
use oort_channels::rules::parse_quiet_hours;
use oort_proactive::prompt::Why;
use oort_proactive::{check, heartbeat};

use super::decide::decide;
use super::gate::{Bot, heartbeat_chat, standing};
use crate::api::ApiError;
use crate::manager::SessionManager;

const KIND: &str = "heartbeat";

/// Plans the next look, and looks if one is due. A look that the limits stand against is left out:
/// there is always another one.
pub(super) async fn run_due(m: &Arc<SessionManager>, bot: &str) -> Result<(), ApiError> {
    let store = &m.registry().bot_state;
    let bot = match Bot::load(m, bot).await {
        Ok(b) => b,
        Err(ApiError::NotFound(_) | ApiError::BadRequest(_)) => return Ok(()),
        Err(e) => return Err(e),
    };
    let s = &bot.settings;
    let now = Utc::now();
    let planned = store.next_heartbeat(&bot.id).await?;
    let planned = planned.and_then(DateTime::from_timestamp_millis);
    if !s.enabled || s.heartbeats_per_day == 0 || planned.is_some_and(|at| at > now) {
        return Ok(());
    }
    let quiet = s.quiet_hours.as_deref().and_then(parse_quiet_hours);
    let next = heartbeat::next(
        now,
        bot.tz,
        quiet,
        s.heartbeats_per_day,
        planned.is_none(),
        super::random(),
    );
    // First, so that one that goes wrong is not tried every few seconds.
    store
        .plan_heartbeat(&bot.id, Some(next.timestamp_millis()))
        .await?;
    match planned {
        Some(at) if now <= at + heartbeat::GRACE => look(m, &bot, now).await,
        _ => Ok(()),
    }
}

async fn look(m: &Arc<SessionManager>, bot: &Bot, now: DateTime<Utc>) -> Result<(), ApiError> {
    let Some(chat) = heartbeat_chat(m, bot).await? else {
        return Ok(());
    };
    let chat = chat.binding;
    let standing = standing(m, bot, &chat, now).await?;
    // Someone who never wrote is not written to.
    if standing.facts.last_user_at.is_none()
        || check(&bot.settings, bot.tz, &standing.facts, now).is_err()
        || m.store().load_state(&chat.session_id).await?.meta.status != SessionStatus::Idle
    {
        return Ok(());
    }
    decide(m, bot, &chat, &standing, KIND, Why::Heartbeat).await?;
    Ok(())
}
