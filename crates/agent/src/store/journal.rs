//! Turns the progress of an [`AgentState`] into [`StepDelta`]s and commits them.

use std::sync::Arc;

use async_trait::async_trait;
use tokio::sync::Mutex;

use super::{SessionId, SessionSnapshot, SessionStore, StepDelta};
use crate::error::AgentError;
use crate::hook::LoopHook;
use crate::metrics::LlmCallStats;
use crate::state::AgentState;

/// Tracks how much of an [`AgentState`] is already persisted and produces [`StepDelta`]s.
#[derive(Debug, Clone)]
pub struct SessionJournal {
    messages: usize,
    checkpoints: usize,
    llm_calls: u64,
    last_snapshot: Option<SessionSnapshot>,
}

impl SessionJournal {
    /// A journal for a state that is fully persisted (just created or just loaded).
    pub fn new(state: &AgentState) -> Self {
        Self {
            messages: state.messages().len(),
            checkpoints: state.checkpoints().len(),
            llm_calls: state.usage.llm_calls,
            last_snapshot: Some(SessionSnapshot::from_state(state)),
        }
    }

    /// Everything that changed since the last [`Self::mark_committed`], or `None` if nothing did.
    pub fn delta(&self, state: &AgentState) -> Option<StepDelta> {
        let snapshot = SessionSnapshot::from_state(state);
        let new_msgs = &state.messages()[self.messages..];
        let new_cps = &state.checkpoints()[self.checkpoints..];
        if new_msgs.is_empty()
            && new_cps.is_empty()
            && self.last_snapshot.as_ref() == Some(&snapshot)
        {
            return None;
        }
        // One step makes at most one LLM call, so its usage belongs to the last new assistant message.
        let usage_owner = (state.usage.llm_calls > self.llm_calls)
            .then(|| {
                new_msgs
                    .iter()
                    .rposition(|m| m.role == oort_llm::Role::Assistant)
            })
            .flatten();
        let messages = new_msgs
            .iter()
            .enumerate()
            .map(|(i, m)| {
                let usage = (Some(i) == usage_owner)
                    .then(|| state.usage.last.clone())
                    .flatten();
                (m.clone(), usage)
            })
            .collect();
        Some(StepDelta {
            first_seq: self.messages as u64,
            messages,
            first_epoch: self.checkpoints as u32 + 1,
            checkpoints: new_cps.to_vec(),
            llm_calls: Vec::new(),
            snapshot,
        })
    }

    pub fn mark_committed(&mut self, state: &AgentState) {
        *self = Self::new(state);
    }
}

/// [`LoopHook`] that commits every step to a [`SessionStore`].
pub struct PersistenceHook {
    store: Arc<dyn SessionStore>,
    session_id: SessionId,
    journal: Mutex<SessionJournal>,
    /// LLM calls observed since the last commit (written with the step that made them).
    calls: Mutex<Vec<LlmCallStats>>,
}

impl PersistenceHook {
    /// `state` must match what is stored (freshly created or loaded).
    pub fn new(store: Arc<dyn SessionStore>, session_id: SessionId, state: &AgentState) -> Self {
        Self {
            store,
            session_id,
            journal: Mutex::new(SessionJournal::new(state)),
            calls: Mutex::default(),
        }
    }
}

#[async_trait]
impl LoopHook for PersistenceHook {
    async fn on_llm_call(&self, stats: &LlmCallStats) {
        self.calls.lock().await.push(stats.clone());
    }

    async fn after_step(&self, state: &AgentState) -> Result<(), AgentError> {
        let mut journal = self.journal.lock().await;
        if let Some(mut delta) = journal.delta(state) {
            let mut calls = self.calls.lock().await;
            delta.llm_calls = calls.clone();
            self.store.commit_step(&self.session_id, &delta).await?;
            calls.clear();
            journal.mark_committed(state);
        }
        Ok(())
    }
}
