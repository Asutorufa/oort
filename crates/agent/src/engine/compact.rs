use tokio_util::sync::CancellationToken;

use super::*;
use crate::compact::CompactionInput;
use crate::error::AgentError;
use crate::io::{AgentEvent, Inbox, PhaseKind};
use crate::state::{AgentState, CompactionCheckpoint, Phase};

impl Agent {
    /// Runs an epoch compaction if due. Returns `true` if it was interrupted.
    pub(super) async fn maybe_compact(
        &self,
        state: &mut AgentState,
        inbox: &mut Inbox,
        turn_cancel: &CancellationToken,
    ) -> Result<bool, AgentError> {
        let forced = std::mem::take(&mut state.compaction_requested);
        let Some(compactor) = &self.compactor else {
            if forced {
                tracing::warn!("compaction requested but no compactor configured");
                self.events.emit(AgentEvent::CompactionSkipped).await;
            }
            return Ok(false);
        };
        let Some(up_to_index) = self.context.plan_compaction(state, forced) else {
            if forced {
                self.events.emit(AgentEvent::CompactionSkipped).await;
            }
            return Ok(false);
        };
        self.events.emit(AgentEvent::CompactionStarted).await;

        let summary = {
            let from = state.latest_checkpoint().map_or(0, |c| c.up_to_index);
            let input = CompactionInput {
                system_prompt: state.system_prompt(),
                previous: state.latest_checkpoint(),
                span: &state.messages()[from..up_to_index],
                events: &self.events,
            };
            let fut = compactor.summarize(input, turn_cancel.clone());
            tokio::pin!(fut);
            loop {
                tokio::select! {
                    biased;
                    _ = turn_cancel.cancelled() => break None,
                    _ = self.pump(inbox) => {}
                    r = &mut fut => break Some(r),
                }
            }
        };
        let summary_message = match summary {
            Some(Ok(m)) => m,
            Some(Err(AgentError::Cancelled)) | None => {
                if self.session_cancel.is_cancelled() {
                    return Err(AgentError::Cancelled);
                }
                state.compaction_requested = forced; // retry later
                self.events
                    .emit(AgentEvent::Interrupted {
                        during: InterruptPoint::Compaction,
                    })
                    .await;
                return Ok(true);
            }
            Some(Err(e)) => return Err(e),
        };

        // Loaded skill bodies may be summarized away: the next invocation loads them again.
        state.loaded_skills.clear();
        let next_epoch = state.checkpoints().len() + 1;
        let summary_message =
            crate::compact::append_recall_hint(summary_message, up_to_index, next_epoch);
        state.push_checkpoint(CompactionCheckpoint {
            up_to_index,
            summary_message,
        });
        // The old epoch's usage no longer describes the context; wait for a fresh measurement.
        state.usage.last = None;
        self.events
            .emit(AgentEvent::Compacted {
                up_to_index,
                epoch: state.checkpoints().len(),
            })
            .await;
        Ok(false)
    }

    /// Applies a pending [`crate::LoopInput::Reset`]: a new epoch whose summary the host wrote.
    pub(super) async fn apply_reset(&self, state: &mut AgentState, inbox: &mut Inbox) {
        let Some((summary_message, message)) = inbox.reset.take() else {
            return;
        };
        state.push_message(message);
        state.loaded_skills.clear();
        let up_to_index = state.messages().len() - 1;
        let next_epoch = state.checkpoints().len() + 1;
        state.push_checkpoint(CompactionCheckpoint {
            up_to_index,
            summary_message: crate::compact::append_recall_hint(
                summary_message,
                up_to_index,
                next_epoch,
            ),
        });
        state.usage.last = None;
        self.events
            .emit(AgentEvent::Compacted {
                up_to_index,
                epoch: next_epoch,
            })
            .await;
    }

    // ----- helpers ---------------------------------------------------------------------

    /// Appends buffered interrupt messages, then queued steers, to the tail.
    /// Must only be called at a safe checkpoint (no unresolved tool calls).
    pub(super) async fn flush_user_inputs(
        &self,
        state: &mut AgentState,
        inbox: &mut Inbox,
    ) -> bool {
        absorb_controls(state, inbox);
        let interrupts = std::mem::take(&mut inbox.interrupts);
        let had_interrupts = !interrupts.is_empty();
        // Explicitly invoked skills are deduplicated here, when the message enters the
        // history (queued steers are not history yet): a body already loaded in this epoch
        // becomes a short marker.
        for mut m in interrupts {
            crate::skill_inject::dedupe(&mut m, &mut state.loaded_skills);
            state.push_message(m);
        }
        let steers = state.pending_steers.len();
        while let Some(mut m) = state.pending_steers.pop_front() {
            crate::skill_inject::dedupe(&mut m, &mut state.loaded_skills);
            state.push_message(m);
        }
        if steers > 0 {
            self.events
                .emit(AgentEvent::SteerApplied { count: steers })
                .await;
        }
        had_interrupts || steers > 0
    }

    pub(super) async fn set_phase(&self, state: &mut AgentState, phase: Phase) {
        let kind = match &phase {
            Phase::Ready => PhaseKind::Ready,
            Phase::ToolsPending { .. } => PhaseKind::ToolsPending,
            Phase::AwaitingApproval { .. } => PhaseKind::AwaitingApproval,
            Phase::Idle => PhaseKind::Idle,
            Phase::Halted { .. } => PhaseKind::Halted,
        };
        state.phase = phase;
        self.events
            .emit(AgentEvent::PhaseChanged { phase: kind })
            .await;
    }

    pub(super) async fn halt(&self, state: &mut AgentState, reason: String) -> StepOutcome {
        self.set_phase(
            state,
            Phase::Halted {
                reason: reason.clone(),
            },
        )
        .await;
        StepOutcome::Halted(reason)
    }
}

pub(super) fn absorb_controls(state: &mut AgentState, inbox: &mut Inbox) {
    state.pending_steers.extend(inbox.take_steers());
    if std::mem::take(&mut inbox.compact) {
        state.compaction_requested = true;
    }
}
