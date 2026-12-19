use std::collections::BTreeMap;

use oort_llm::{ContentPart, Message, Role, ToolCall, ToolResult};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use super::*;
use crate::error::AgentError;
use crate::io::{AgentEvent, Inbox, InterruptPoint};
use crate::output::READ_TOOL_OUTPUT;
use crate::state::{AgentState, Phase, ToolDecision};
use crate::tool::{CoalescedOutput, INVALID_ARGUMENTS_KEY, Resolution, ToolContext};

impl Agent {
    /// Runs approved calls (read-only runs concurrently, others sequentially), then commits
    /// exactly one result per call in the original order. Interrupted/unstarted calls get
    /// synthetic error results so every `tool_call_id` is answered before any user message.
    pub(super) async fn execute_tools(
        &self,
        state: &mut AgentState,
        inbox: &mut Inbox,
        calls: Vec<ToolCall>,
        decisions: BTreeMap<String, ToolDecision>,
        turn_cancel: &CancellationToken,
    ) -> Result<StepOutcome, AgentError> {
        let mut batch = Batch {
            results: vec![None; calls.len()],
            oversized: calls.iter().map(|_| None).collect(),
            call_budget: self.output_guard.call_budget(state.last_context_usage()),
        };
        let results = &mut batch.results;
        for (i, call) in calls.iter().enumerate() {
            if let Some(ToolDecision::Deny { reason }) = decisions.get(&call.id) {
                results[i] = Some(ToolResult::error(
                    &call.id,
                    Some(&call.name),
                    format!("Tool call denied: {reason}"),
                ));
            } else if let Some(ToolDecision::Answered { content }) = decisions.get(&call.id) {
                // The user's answer is the result; the tool itself never runs.
                results[i] = Some(ToolResult::ok(&call.id, Some(&call.name), content.clone()));
            } else if let Some(ToolDecision::Rejected { error }) = decisions.get(&call.id) {
                results[i] = Some(ToolResult::error(&call.id, Some(&call.name), error.clone()));
            } else if let Some(raw) = call.arguments.get(INVALID_ARGUMENTS_KEY) {
                results[i] = Some(ToolResult::error(
                    &call.id,
                    Some(&call.name),
                    format!("Invalid JSON arguments: {raw}. Retry with a valid JSON object."),
                ));
            }
        }

        for group in self.schedule(&calls, &batch.results) {
            if turn_cancel.is_cancelled() {
                break;
            }
            self.run_group(state, inbox, &calls, &group, &mut batch, turn_cancel)
                .await;
        }
        self.fit_turn_budget(&calls, &mut batch).await;

        let interrupted = turn_cancel.is_cancelled();
        for (call, result) in calls.iter().zip(batch.results) {
            let result = result.unwrap_or_else(|| {
                ToolResult::error(&call.id, Some(&call.name), INTERRUPTED_TOOL_RESULT)
            });
            self.commit_result(state, result).await;
        }
        self.set_phase(state, Phase::Ready).await;
        if self.session_cancel.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        if interrupted {
            self.events
                .emit(AgentEvent::Interrupted {
                    during: InterruptPoint::ToolExecution,
                })
                .await;
        }
        // Safe checkpoint: all results are in, so interrupts/steers may follow.
        let flushed = self.flush_user_inputs(state, inbox).await;
        if std::mem::take(&mut inbox.end_turn) && !flushed {
            self.set_phase(state, Phase::Idle).await;
            return Ok(StepOutcome::Completed);
        }
        Ok(StepOutcome::Continue)
    }

    /// Groups runnable call indices: consecutive read-only calls share a group.
    pub(super) fn schedule(
        &self,
        calls: &[ToolCall],
        results: &[Option<ToolResult>],
    ) -> Vec<Vec<usize>> {
        let mut groups: Vec<(bool, Vec<usize>)> = Vec::new();
        for (i, call) in calls.iter().enumerate() {
            if results[i].is_some() {
                continue;
            }
            let ro = match self.executor.resolve(call) {
                Some(Resolution::Proxy { read_only, .. }) => read_only,
                _ => self.tools.is_read_only(&call.name),
            };
            match groups.last_mut() {
                Some((true, g)) if ro => g.push(i),
                _ => groups.push((ro, vec![i])),
            }
        }
        groups.into_iter().map(|(_, g)| g).collect()
    }

    pub(super) async fn run_group(
        &self,
        state: &AgentState,
        inbox: &mut Inbox,
        calls: &[ToolCall],
        group: &[usize],
        batch: &mut Batch,
        turn_cancel: &CancellationToken,
    ) {
        let mut set = JoinSet::new();
        let mut index_of = BTreeMap::new();
        for &i in group {
            let call = calls[i].clone();
            self.events
                .emit(AgentEvent::ToolStarted { call: call.clone() })
                .await;
            let executor = Arc::clone(&self.executor);
            let ev_sink = self.events.clone();
            let ev_call_id = call.id.clone();
            // Live output is coalesced (≈120 ms / 4 KiB) so noisy builds do not flood clients.
            let output = CoalescedOutput::new(move |stream, delta| {
                ev_sink.try_emit(AgentEvent::ToolOutputDelta {
                    call_id: ev_call_id.clone(),
                    stream: stream.to_string(),
                    delta: delta.to_string(),
                });
            });
            let ctx = ToolContext::new(call.id.clone(), turn_cancel.child_token())
                .with_output(output.sink())
                .with_prompter(self.prompter.clone());
            let handle = set.spawn(async move {
                let res = executor.execute(&call, ctx).await;
                output.flush();
                res
            });
            index_of.insert(handle.id(), i);
        }

        while !set.is_empty() {
            let joined = tokio::select! {
                biased;
                _ = turn_cancel.cancelled() => {
                    set.abort_all();
                    // Keep results of tasks that already finished; aborted ones stay `None`.
                    while let Some(j) = set.join_next_with_id().await {
                        if let Ok(j) = j {
                            self.record_result(state, calls, &index_of, batch, Ok(j)).await;
                        }
                    }
                    return;
                }
                _ = self.pump(inbox) => continue,
                Some(j) = set.join_next_with_id() => j,
            };
            self.record_result(state, calls, &index_of, batch, joined)
                .await;
        }
    }

    pub(super) async fn record_result(
        &self,
        state: &AgentState,
        calls: &[ToolCall],
        index_of: &BTreeMap<tokio::task::Id, usize>,
        batch: &mut Batch,
        joined: Result<
            (
                tokio::task::Id,
                Result<crate::tool::ToolOutput, crate::tool::ToolError>,
            ),
            tokio::task::JoinError,
        >,
    ) {
        let (id, outcome) = match joined {
            Ok((id, out)) => (id, Ok(out)),
            Err(e) if e.is_panic() => (e.id(), Err(())),
            Err(_) => return, // cancelled → synthetic result later
        };
        let Some(&i) = index_of.get(&id) else { return };
        let call = &calls[i];
        let mut result = match outcome {
            Ok(Ok(out)) => ToolResult {
                images: out.images,
                tool_call_id: call.id.clone(),
                name: Some(call.name.clone()),
                content: out.content,
                is_error: out.is_error,
                ui_call: None,
            },
            Ok(Err(err)) => ToolResult::error(&call.id, Some(&call.name), err.to_string()),
            Err(()) => ToolResult::error(
                &call.id,
                Some(&call.name),
                "Tool panicked during execution.",
            ),
        };
        self.hooks.after_tool(state, call, &mut result).await;
        // After the hooks, so that nothing they add escapes the cap.
        if let Some(capped) = self
            .output_guard
            .apply(
                &call.name,
                &result.content,
                batch.call_budget,
                None,
                self.can_read_outputs(),
            )
            .await
        {
            batch.oversized[i] = Some(Oversized {
                original: std::mem::replace(&mut result.content, capped.content),
                output_id: capped.output_id,
            });
        }
        self.events
            .emit(AgentEvent::ToolFinished {
                result: result.clone(),
            })
            .await;
        batch.results[i] = Some(result);
    }

    pub(super) fn can_read_outputs(&self) -> bool {
        self.tools
            .definitions()
            .iter()
            .any(|d| d.name == READ_TOOL_OUTPUT)
    }

    /// Shortens the largest results further if together they exceed the per-turn budget, and
    /// reports every result that was shortened.
    pub(super) async fn fit_turn_budget(&self, calls: &[ToolCall], batch: &mut Batch) {
        let sizes: Vec<usize> = batch
            .results
            .iter()
            .map(|r| r.as_ref().map_or(0, |r| r.content.len()))
            .collect();
        let budgets = self.output_guard.allocate(&sizes);
        for (i, call) in calls.iter().enumerate() {
            let Some(result) = &mut batch.results[i] else {
                continue;
            };
            let mut oversized = batch.oversized[i].take();
            if result.content.len() > budgets[i] {
                let original = oversized
                    .as_ref()
                    .map_or(result.content.as_str(), |o| o.original.as_str());
                let output_id = oversized.as_ref().and_then(|o| o.output_id.clone());
                if let Some(capped) = self
                    .output_guard
                    .apply(
                        &call.name,
                        original,
                        budgets[i],
                        output_id,
                        self.can_read_outputs(),
                    )
                    .await
                {
                    let previous = std::mem::replace(&mut result.content, capped.content);
                    oversized = Some(Oversized {
                        original: oversized.map_or(previous, |o| o.original),
                        output_id: capped.output_id,
                    });
                }
            }
            if let Some(o) = oversized {
                tracing::info!(
                    tool = %call.name,
                    original_bytes = o.original.len(),
                    sent_bytes = result.content.len(),
                    output_id = o.output_id.as_deref(),
                    "tool output truncated"
                );
                self.events
                    .emit(AgentEvent::ToolOutputTruncated {
                        call_id: call.id.clone(),
                        name: call.name.clone(),
                        original_bytes: o.original.len(),
                        sent_bytes: result.content.len(),
                        output_id: o.output_id,
                    })
                    .await;
            }
        }
    }

    pub(super) async fn abort_tools(
        &self,
        state: &mut AgentState,
        inbox: &mut Inbox,
        calls: &[ToolCall],
        during: InterruptPoint,
    ) -> StepOutcome {
        for call in calls {
            let r = ToolResult::error(&call.id, Some(&call.name), INTERRUPTED_TOOL_RESULT);
            self.commit_result(state, r).await;
        }
        self.set_phase(state, Phase::Ready).await;
        self.events.emit(AgentEvent::Interrupted { during }).await;
        self.flush_user_inputs(state, inbox).await;
        StepOutcome::Continue
    }

    pub(super) async fn commit_result(&self, state: &mut AgentState, result: ToolResult) {
        state.push_message(Message::new(
            Role::Tool,
            vec![ContentPart::ToolResult(result)],
        ));
    }
}
pub(super) fn unresolved(
    calls: &[ToolCall],
    decisions: &BTreeMap<String, ToolDecision>,
) -> Vec<ToolCall> {
    calls
        .iter()
        .filter(|c| decisions.get(&c.id).is_some_and(ToolDecision::is_pending))
        .cloned()
        .collect()
}
