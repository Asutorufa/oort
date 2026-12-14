//! Mid-turn steering: a user's message sent while the agent works goes into its running turn.
//! One the agent cannot take yet (Codex before `turn/start` reports the turn's id, or while it
//! compacts) waits in `pending_steers` and is tried again during the turn, oldest first, so a
//! later message never overtakes an earlier one.

use oort_agent::{AgentEvent, AgentState};
use oort_llm::Message;

use super::*;
use crate::external_agent::driver::{ExternalPromptCapabilities, ExternalSession};

/// When the queued steers of a turn are tried again.
#[derive(Debug, Default)]
pub(super) struct SteerRetry {
    next_at: Option<tokio::time::Instant>,
    failures: u8,
    waits: u8,
    /// The agent said it cannot steer: everything waits for the next turn.
    unsupported: bool,
}

impl SteerRetry {
    /// When the next try is due, if one is.
    pub(super) fn due(&self) -> Option<tokio::time::Instant> {
        self.next_at
    }

    /// Starts over with a full budget and tries again shortly: the agent's state changed (a turn
    /// started, a compaction ended) or the user sent another message.
    pub(super) fn arm_soon(&mut self) {
        if self.unsupported {
            return;
        }
        self.failures = 0;
        self.waits = 0;
        self.next_at = Some(tokio::time::Instant::now() + STEER_RETRY_BASE);
    }

    fn clear(&mut self) {
        self.next_at = None;
        self.failures = 0;
        self.waits = 0;
    }

    fn record(&mut self, outcome: Result<ExternalSteerOutcome, &ExternalDriverError>) {
        let now = tokio::time::Instant::now();
        match outcome {
            Ok(ExternalSteerOutcome::Injected | ExternalSteerOutcome::StartedNewTurn) => {
                self.clear()
            }
            Ok(ExternalSteerOutcome::Unsupported) => {
                self.unsupported = true;
                self.clear();
            }
            // No turn to steer yet: poll for a while, then wait for `TurnStarted`.
            Ok(ExternalSteerOutcome::PromptRequired) => {
                self.waits = self.waits.saturating_add(1);
                self.next_at = (self.waits <= STEER_MAX_WAITS).then(|| now + STEER_RETRY_BASE);
            }
            // Rejected (compacting, say): back off, then wait for `Compacted` or a new message.
            Ok(ExternalSteerOutcome::Failed) | Err(_) => {
                self.failures = self.failures.saturating_add(1);
                self.next_at = (self.failures <= STEER_MAX_FAILURES).then(|| {
                    let shift = (self.failures - 1).min(3);
                    now + STEER_RETRY_BASE * (1u32 << shift)
                });
            }
        }
    }
}

impl Runner {
    /// A user's message that came during the turn: steered into it behind any still queued, or
    /// queued itself.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn steer_or_queue(
        &self,
        m: Message,
        session: &dyn ExternalSession,
        prompt_caps: ExternalPromptCapabilities,
        steering: bool,
        state: &mut AgentState,
        journal: &mut SessionJournal,
        tb: &mut TurnState,
        retry: &mut SteerRetry,
    ) -> Result<(), RunError> {
        let queued_before = state.pending_steers.len();
        state.pending_steers.push_back(m);
        if steering && !retry.unsupported {
            // A new message gets a fresh budget for the queue it joins.
            retry.arm_soon();
            let applied = self
                .drain_steers(session, prompt_caps, state, journal, tb, retry)
                .await?;
            // Only messages announced as queued are reported as applied.
            let from_queue = applied.min(queued_before);
            if from_queue > 0 {
                self.emit(AgentEvent::SteerApplied { count: from_queue })
                    .await;
            }
        }
        // The queue drains in order: if anything is left, this message is.
        if let Some(text) = state.pending_steers.back().map(Message::text) {
            self.commit(journal, state).await?;
            self.emit(AgentEvent::SteerQueued { text }).await;
        }
        Ok(())
    }

    /// Tries the queued steers again (the retry's time came).
    pub(super) async fn retry_steers(
        &self,
        session: &dyn ExternalSession,
        prompt_caps: ExternalPromptCapabilities,
        state: &mut AgentState,
        journal: &mut SessionJournal,
        tb: &mut TurnState,
        retry: &mut SteerRetry,
    ) -> Result<(), RunError> {
        let applied = self
            .drain_steers(session, prompt_caps, state, journal, tb, retry)
            .await?;
        if applied > 0 {
            self.emit(AgentEvent::SteerApplied { count: applied }).await;
        }
        Ok(())
    }

    /// Steers `pending_steers` into the running turn oldest first, stopping at the first the
    /// agent does not take. Returns how many it took; those are in the history already.
    async fn drain_steers(
        &self,
        session: &dyn ExternalSession,
        prompt_caps: ExternalPromptCapabilities,
        state: &mut AgentState,
        journal: &mut SessionJournal,
        tb: &mut TurnState,
        retry: &mut SteerRetry,
    ) -> Result<usize, RunError> {
        let mut applied = 0;
        while let Some(front) = state.pending_steers.front() {
            let blocks = self.to_blocks(front, prompt_caps).await;
            let outcome = session.steer(blocks).await;
            if let Err(e) = &outcome {
                tracing::debug!(session = %self.session_id, error = %e, "steering failed; kept queued");
            }
            retry.record(outcome.as_ref().copied());
            match outcome {
                Ok(ExternalSteerOutcome::Injected | ExternalSteerOutcome::StartedNewTurn) => {
                    let m = state.pending_steers.pop_front().expect("checked");
                    tb.steered.push(m);
                    applied += 1;
                }
                _ => break,
            }
        }
        if applied > 0 {
            self.land_steers(tb, state, journal).await?;
        }
        if state.pending_steers.is_empty() {
            retry.clear();
        }
        Ok(applied)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_for_a_turn_then_gives_up_until_it_starts() {
        let mut r = SteerRetry::default();
        for _ in 0..STEER_MAX_WAITS {
            r.record(Ok(ExternalSteerOutcome::PromptRequired));
            assert!(r.due().is_some());
        }
        r.record(Ok(ExternalSteerOutcome::PromptRequired));
        assert!(r.due().is_none());
        r.arm_soon();
        assert!(r.due().is_some());
    }

    #[test]
    fn failures_back_off_and_stop() {
        let mut r = SteerRetry::default();
        for n in 0..STEER_MAX_FAILURES {
            let before = tokio::time::Instant::now();
            r.record(Ok(ExternalSteerOutcome::Failed));
            let delay = r.due().expect("retried") - before;
            let want = STEER_RETRY_BASE * (1u32 << n.min(3));
            assert!(
                delay >= want && delay < want + STEER_RETRY_BASE,
                "{n}: {delay:?}"
            );
        }
        r.record(Ok(ExternalSteerOutcome::Failed));
        assert!(r.due().is_none());
    }

    #[test]
    fn unsupported_is_never_retried() {
        let mut r = SteerRetry::default();
        r.record(Ok(ExternalSteerOutcome::Unsupported));
        r.arm_soon();
        assert!(r.due().is_none());
    }
}
