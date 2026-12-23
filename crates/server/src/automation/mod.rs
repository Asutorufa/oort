//! Sessions that run without anyone watching: schedules (#53) and event triggers (#205).
//!
//! Both start a session (or go on in one), send one prompt through [`run`] and record how it
//! ended. While such a run lasts, [`guard`] answers everything that would need a person with a
//! refusal and ends the turn at the run's limits.

mod cron;
pub mod draft;
pub mod guard;
mod model;
mod run;
pub mod schedules;
pub mod triggers;

pub use cron::{Cron, parse_zone};
pub use run::{RunRequest, RunResult};
pub(crate) use schedules::merged;

use std::sync::{Arc, Weak};

use axum::Router;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::post;

use crate::api::ApiError;
use crate::manager::SessionManager;

pub fn routes() -> Router<Arc<SessionManager>> {
    Router::new()
        .route("/sessions/{id}/read", post(mark_read))
        .route("/sessions/{id}/draft-schedule", post(draft::draft_schedule))
        .merge(schedules::routes())
        .merge(triggers::routes())
}

/// `POST /api/sessions/{id}/read`: the user opened the session, its unread dot goes, and so do
/// its unread notifications (every tab hears of it; open approvals stay in their tab).
async fn mark_read(
    State(m): State<Arc<SessionManager>>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let reg = m.registry();
    reg.automation.mark_session_read(&id).await?;
    let read = reg
        .channels
        .notes
        .mark_session_notifications_read(&id)
        .await?;
    reg.channels.updated(read).await;
    Ok(StatusCode::NO_CONTENT)
}

/// Settles what an earlier process left running, then starts the scheduler and the pollers.
/// They end when the manager shuts down.
pub async fn start(manager: &Arc<SessionManager>) -> Result<(), ApiError> {
    let reg = manager.registry();
    let runs = reg.schedules.cancel_stale_schedule_runs().await?;
    let deliveries = reg.triggers.cancel_stale_deliveries().await?;
    reg.automation.cancel_stale_session_automation().await?;
    if runs + deliveries > 0 {
        tracing::info!(
            runs,
            deliveries,
            "autonomous runs of the last process cancelled"
        );
    }
    schedules::recompute_all(manager).await?;
    let me = Arc::downgrade(manager);
    tokio::spawn(every(me.clone(), 1, |m| async move {
        schedules::tick(&m).await;
    }));
    tokio::spawn(every(me, 5, |m| async move {
        triggers::poll_due(&m).await;
    }));
    Ok(())
}

pub(crate) async fn every<F, Fut>(manager: Weak<SessionManager>, secs: u64, f: F)
where
    F: Fn(Arc<SessionManager>) -> Fut,
    Fut: Future<Output = ()>,
{
    let Some(closing) = manager.upgrade().map(|m| m.closing()) else {
        return;
    };
    let mut timer = tokio::time::interval(std::time::Duration::from_secs(secs));
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            _ = closing.cancelled() => return,
            _ = timer.tick() => {}
        }
        let Some(m) = manager.upgrade() else { return };
        f(m).await;
    }
}

/// Allowed `tool_policy` values.
pub(crate) fn check_policy(policy: &str) -> Result<(), ApiError> {
    guard::ToolPolicy::parse(policy)
        .map(|_| ())
        .ok_or_else(|| ApiError::BadRequest(format!("unknown tool_policy `{policy}`")))
}

pub(crate) fn check_limits(max_turns: i64, budget: Option<f64>) -> Result<(), ApiError> {
    if !(1..=1000).contains(&max_turns) {
        return Err(ApiError::BadRequest("`max_turns` must be 1-1000".into()));
    }
    if budget.is_some_and(|b| !b.is_finite() || b <= 0.0) {
        return Err(ApiError::BadRequest(
            "`max_budget_usd` must be more than 0".into(),
        ));
    }
    Ok(())
}

pub(crate) fn nonempty(s: Option<String>) -> Option<String> {
    s.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}
