use std::time::Duration;

use futures_util::StreamExt;
use oort_llm::{ChatRequest, ChatResponse, StreamEvent};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::*;
use crate::error::AgentError;
use crate::io::{AgentEvent, Inbox};
use crate::stream::TurnAccumulator;

impl Agent {
    /// Streams one turn. Returns `Ok(None)` if `turn_cancel` fired (partial output discarded).
    pub(super) async fn stream_turn(
        &self,
        request: ChatRequest,
        blocks: BlockIds,
        inbox: &mut Inbox,
        turn_cancel: &CancellationToken,
    ) -> Result<Option<(ChatResponse, StreamTiming)>, AgentError> {
        let started = Instant::now();
        let mut first_content: Option<Duration> = None;
        let open = self.model.stream(request);
        tokio::pin!(open);
        let mut stream = loop {
            tokio::select! {
                biased;
                _ = turn_cancel.cancelled() => return Ok(None),
                _ = self.pump(inbox) => {}
                r = &mut open => break r?,
            }
        };

        let mut acc = TurnAccumulator::default();
        let mut thinking_since: Option<Instant> = None;
        let mut thinking_ms: Option<u64> = None;
        let mut drafts: BTreeMap<usize, ArgsDraft> = BTreeMap::new();
        loop {
            tokio::select! {
                biased;
                _ = turn_cancel.cancelled() => return Ok(None),
                _ = self.pump(inbox) => {}
                item = stream.next() => match item {
                    None => break,
                    Some(Err(e)) => return Err(e.into()),
                    Some(Ok(event)) => {
                        if first_content.is_none() && matches!(
                            event,
                            StreamEvent::TextDelta(_)
                                | StreamEvent::ThinkingDelta(_)
                                | StreamEvent::ToolCallStart { .. }
                                | StreamEvent::ServerToolUse { .. }
                        ) {
                            first_content = Some(started.elapsed());
                        }
                        if matches!(
                            event,
                            StreamEvent::TextDelta(_)
                                | StreamEvent::ToolCallStart { .. }
                                | StreamEvent::ServerToolUse { .. }
                                | StreamEvent::Done { .. }
                        ) {
                            self.end_thinking(blocks, &mut thinking_since, &mut thinking_ms).await;
                        }
                        match &event {
                            StreamEvent::TextDelta(d) => {
                                self.events.emit(AgentEvent::TextDelta {
                                    step_index: blocks.step,
                                    block_id: blocks.text(),
                                    delta: d.clone(),
                                }).await
                            }
                            StreamEvent::ThinkingDelta(d) => {
                                thinking_since.get_or_insert_with(Instant::now);
                                self.events.emit(AgentEvent::ThinkingDelta {
                                    step_index: blocks.step,
                                    block_id: blocks.thinking(),
                                    delta: d.clone(),
                                }).await
                            }
                            StreamEvent::ThinkingAdjusted { asked, sent } => {
                                self.events.emit(AgentEvent::ThinkingAdjusted {
                                    asked: asked.clone(),
                                    sent: sent.clone(),
                                    after_seq: blocks.seq as i64 - 1,
                                }).await
                            }
                            StreamEvent::ServerToolUse { id, name, action, input, .. } => {
                                self.events.emit(AgentEvent::ServerToolUse {
                                    block_id: blocks.text(),
                                    id: id.clone(),
                                    name: name.clone(),
                                    action: action.clone(),
                                    input: input.clone(),
                                }).await
                            }
                            StreamEvent::ServerToolResult { tool_use_id, name, summary, is_error, .. } => {
                                self.events.emit(AgentEvent::ServerToolResult {
                                    block_id: blocks.text(),
                                    tool_use_id: tool_use_id.clone(),
                                    name: name.clone(),
                                    summary: summary.clone(),
                                    is_error: *is_error,
                                }).await
                            }
                            StreamEvent::Citation(citation) => {
                                self.events.emit(AgentEvent::Citation {
                                    block_id: blocks.text(),
                                    citation: citation.clone(),
                                }).await
                            }
                            StreamEvent::ToolCallStart { index, id, name } => {
                                let draft = drafts.entry(*index).or_default();
                                if !id.is_empty() {
                                    draft.id = id.clone();
                                }
                                if !name.is_empty() {
                                    draft.name = name.clone();
                                }
                                self.relay_args(blocks, draft).await;
                                self.draft_beat(blocks, draft).await;
                            }
                            StreamEvent::ToolCallDelta { index, arguments_delta } => {
                                let draft = drafts.entry(*index).or_default();
                                // Streamed tools (and calls not yet named) keep their text;
                                // any other call keeps only a short head to name its target.
                                if draft.name.is_empty() || self.streamed_args.contains(&draft.name) {
                                    if !self.streamed_args.is_empty() {
                                        draft.pending.push_str(arguments_delta);
                                    }
                                    self.relay_args(blocks, draft).await;
                                }
                                draft.grow(arguments_delta);
                                self.draft_beat(blocks, draft).await;
                            }
                            _ => {}
                        }
                        acc.push(&event);
                    }
                },
            }
        }
        self.end_thinking(blocks, &mut thinking_since, &mut thinking_ms)
            .await;
        let timing = StreamTiming {
            ttft_ms: first_content.map(|d| d.as_millis() as u64),
            latency_ms: started.elapsed().as_millis() as u64,
            thinking_ms,
        };
        Ok(Some((acc.finish(), timing)))
    }

    pub(super) async fn relay_args(&self, blocks: BlockIds, draft: &mut ArgsDraft) {
        if draft.id.is_empty()
            || draft.pending.is_empty()
            || !self.streamed_args.contains(&draft.name)
        {
            return;
        }
        self.events
            .emit(AgentEvent::ToolArgsDelta {
                block_id: blocks.tool(),
                call_id: draft.id.clone(),
                name: draft.name.clone(),
                delta: std::mem::take(&mut draft.pending),
            })
            .await;
    }

    /// Closes the open reasoning span, if any. A provider that resumes reasoning within the
    /// same call opens another span of the same block; the durations add up.
    pub(super) async fn end_thinking(
        &self,
        blocks: BlockIds,
        since: &mut Option<Instant>,
        total_ms: &mut Option<u64>,
    ) {
        let Some(since) = since.take() else {
            return;
        };
        let duration_ms = total_ms.unwrap_or(0) + since.elapsed().as_millis() as u64;
        *total_ms = Some(duration_ms);
        self.events
            .emit(AgentEvent::ThinkingEnd {
                block_id: blocks.thinking(),
                duration_ms,
            })
            .await;
    }
}
