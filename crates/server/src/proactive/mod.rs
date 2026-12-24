//! Proactive outreach (#293): bots that write to a chat first.
//!
//! - [`tools`] lets a bot make notes to come back to something, [`followups`] looks at them when
//!   they are due;
//! - [`heartbeat`] has it look a few times a day whether there is something to say;
//! - [`decide`] asks the bot, in a session of its own, whether to write and what;
//! - [`dream`] goes over the day's conversations at night;
//! - [`gate`] says from stored facts whether a bot may write to a chat now, and sends under the
//!   same check;
//! - [`api`] serves a bot's settings and what it did.
//!
//! The limits, times and prompts are the `oort-proactive` crate; the way into the chat and its
//! session is [`crate::channels::proactive`].

mod apart;
pub mod api;
mod decide;
mod dream;
mod followups;
pub mod gate;
mod heartbeat;
pub mod tools;

use std::collections::BTreeSet;
use std::sync::Arc;

use chrono::Utc;
use oort_storage::proactive::ChatKey;
use tokio::task::JoinHandle;

pub use api::routes;
pub(crate) use decide::Decisions;

use crate::api::ApiError;
use crate::manager::SessionManager;

/// Seconds between two looks at what is due.
const EVERY: u64 = 20;

/// Settles what an earlier process left, then looks at what is due until the manager shuts down.
pub async fn start(m: &Arc<SessionManager>) -> Result<(), ApiError> {
    let reg = m.registry();
    let runs = reg.outreach.cancel_stale_outreach().await?;
    let followups = reg.followups.cancel_stale_followups().await?;
    if runs + followups > 0 {
        tracing::info!(runs, followups, "outreach of the last process cancelled");
    }
    let me = Arc::downgrade(m);
    tokio::spawn(crate::automation::every(me, EVERY, |m| async move {
        tick(&m).await;
    }));
    Ok(())
}

/// Starts what is due, each bot in a task of its own.
pub async fn tick(m: &Arc<SessionManager>) -> Vec<JoinHandle<()>> {
    let reg = m.registry();
    let now = Utc::now().timestamp_millis();
    let mut bots = BTreeSet::new();
    for due in [
        reg.followups.bots_with_due_followups(now).await,
        reg.bot_state.bots_with_due_heartbeat(now).await,
        reg.dreams.bots_with_due_dream(now).await,
    ] {
        match due {
            Ok(b) => bots.extend(b),
            Err(e) => tracing::warn!(error = %e, "due outreach not read"),
        }
    }
    let mut tasks = vec![];
    for bot in bots {
        let Some(turn) = reg.decisions.take(&bot) else {
            continue;
        };
        let m = m.clone();
        tasks.push(tokio::spawn(async move {
            let _turn = turn;
            let closing = m.closing();
            if let Err(e) = followups::run_due(&m, &bot).await {
                tracing::warn!(%bot, error = %e, "follow-ups not looked at");
            }
            if closing.is_cancelled() {
                return;
            }
            if let Err(e) = heartbeat::run_due(&m, &bot).await {
                tracing::warn!(%bot, error = %e, "heartbeat failed");
            }
            if closing.is_cancelled() {
                return;
            }
            if let Err(e) = dream::run_due(&m, &bot).await {
                tracing::warn!(%bot, error = %e, "the day was not gone over");
            }
        }));
    }
    tasks
}

/// Any number.
fn random() -> u64 {
    uuid::Uuid::now_v7().as_u128() as u64
}

/// Switches outreach off or on in a chat. Off, what was planned there is dropped for good.
pub(crate) async fn set_muted(
    m: &SessionManager,
    chat: &ChatKey,
    muted: bool,
) -> Result<(), ApiError> {
    let reg = m.registry();
    reg.outreach.set_chat_muted(chat, muted).await?;
    if muted {
        for f in reg.followups.chat_followups(chat).await? {
            let why = Some("outreach was switched off in the chat");
            reg.followups.end_followup(&f.id, "cancelled", why).await?;
        }
    }
    Ok(())
}
