//! Event-driven triggers (#205): webhooks and pollers that start or resume sessions.
//!
//! An event goes through: verification → normalization (the generic filter and template, or the
//! plugin's command) → deduplication → cooldown → the queue (concurrency cap, one run per entity)
//! → a session, usually in its own Git worktree → the plugin's write-back. With `auto_run`
//! off it stops at the session: the event is stored there and no model is called (#280).

pub mod api;
mod deferred;
mod dispatch;
mod expr;
mod queue;
mod routing;
mod verify;

pub use api::routes;
pub(super) use dispatch::poll_due;
pub use queue::Queue;

use crate::api::ApiError;
use crate::registry::Registry;

/// The provider of a run that names neither a provider nor a preset: the first one that is on.
pub(super) async fn default_provider(reg: &Registry) -> Result<Option<String>, ApiError> {
    Ok(reg
        .config
        .list_providers()
        .await?
        .into_iter()
        .find(|p| p.is_enabled)
        .map(|p| p.id))
}
