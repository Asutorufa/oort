//! Deliveries of a trigger with `auto_run` off (#280): the event is stored in a session for the
//! user to follow up on, and nothing calls a model.

use oort_llm::Message;
use oort_storage::automation::Trigger;

use super::dispatch::{BUSY_RETRIES, Event, automation_start, framed};
use crate::api::ApiError;
use crate::manager::SessionManager;

/// The delivery's `run_status`: stored, never run.
pub(super) const CREATED: &str = "created";

impl SessionManager {
    /// Leaves the event in `session` as an unread message. `created`: the session was made with
    /// the message in it. A reused session keeps the model it has; the trigger's is for its runs.
    pub(super) async fn store_delivery(
        &self,
        t: &Trigger,
        e: &Event,
        delivery: &str,
        session: &str,
        created: bool,
    ) -> Result<(), ApiError> {
        if !created {
            let message = Message::user(framed(t, e, delivery));
            let mut tries = 0;
            loop {
                match self.append_idle(session, &message).await {
                    // The user is working in the entity's session: their turn goes first.
                    Err(ApiError::Conflict(_)) if tries < BUSY_RETRIES => tries += 1,
                    done => break done?,
                }
                self.wait_while_busy().await?;
            }
        }
        let automation = &self.registry().automation;
        automation
            .begin_session_automation(&automation_start(t, e, delivery, session))
            .await?;
        automation
            .finish_session_automation(session, "ok", 0, None, None)
            .await?;
        self.notify_updated(session).await;
        Ok(())
    }
}
