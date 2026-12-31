//! Epoch-based compaction.
//!
//! Compaction never deletes history. It appends a [`CompactionCheckpoint`] and the
//! [`crate::ContextManager`] then sends `[System, Tools, summary, messages[up_to_index..]]`.
//! Between compactions the request prefix is byte-stable; a compaction starts a new epoch.

use std::collections::BTreeSet;
use std::sync::Arc;

use async_trait::async_trait;
use futures_util::StreamExt;
use oort_llm::{
    ChatRequest, ContentPart, ImageSource, Message, Role, StreamCollector, StreamEvent, Usage,
};
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::error::AgentError;
use crate::io::{AgentEvent, CompactionDeltaKind, EventSink};
use crate::model::ModelClient;
use crate::state::{AgentState, CompactionCheckpoint, tool_call_ids, tool_result_ids};
use crate::tool::CoalescedOutput;

/// How provider usage maps to "tokens currently in context".
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsageAccounting {
    /// `input_tokens` already includes cached tokens (OpenAI, Gemini).
    #[default]
    Inclusive,
    /// `input_tokens` excludes cache reads/writes (Anthropic).
    Exclusive,
}

/// When and how much to compact.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompactionPolicy {
    pub max_context_tokens: u64,
    /// Fire when context usage reaches this fraction of `max_context_tokens` (e.g. `0.8`).
    pub trigger_ratio: f64,
    /// Never summarize the newest `keep_recent_messages` messages.
    pub keep_recent_messages: usize,
    pub accounting: UsageAccounting,
}

impl CompactionPolicy {
    pub fn new(max_context_tokens: u64) -> Self {
        Self {
            max_context_tokens,
            trigger_ratio: 0.8,
            keep_recent_messages: 4,
            accounting: UsageAccounting::default(),
        }
    }

    pub fn context_tokens(&self, usage: &Usage) -> u64 {
        match self.accounting {
            UsageAccounting::Inclusive => usage.input_tokens,
            UsageAccounting::Exclusive => {
                usage.input_tokens
                    + usage.cache_read_tokens.unwrap_or(0)
                    + usage.cache_creation_tokens.unwrap_or(0)
            }
        }
    }

    /// `true` if the last single-pass response of the current epoch crossed the threshold.
    pub fn is_over_threshold(&self, state: &AgentState) -> bool {
        let Some(last) = state.last_context_usage() else {
            return false;
        };
        let threshold = (self.max_context_tokens as f64 * self.trigger_ratio) as u64;
        self.context_tokens(last) >= threshold
    }
}

/// `true` if cutting before `messages[idx]` lands on a complete turn boundary: no tool exchange
/// is in flight (every earlier `ToolCall` has its `ToolResult`) and `messages[idx]` is a user or
/// assistant message, not a tool result. Cutting here never separates a `ToolUse` from its
/// `ToolResult`, and the view `[summary(User), messages[idx..]]` stays protocol-valid.
pub fn is_turn_boundary(messages: &[Message], idx: usize) -> bool {
    if !messages.get(idx).is_some_and(can_start_turn) {
        return false;
    }
    let mut open = BTreeSet::new();
    for m in &messages[..idx] {
        open.extend(tool_call_ids(m));
        for id in tool_result_ids(m) {
            open.remove(id);
        }
    }
    open.is_empty()
}

fn can_start_turn(msg: &Message) -> bool {
    msg.role != Role::Tool
        && msg.role != Role::System
        && !msg
            .content
            .iter()
            .any(|p| matches!(p, ContentPart::ToolResult(_)))
}

/// Latest turn boundary at or before `idx`, or 0. One pass over the history, so it suits
/// paging long conversations.
pub fn boundary_at_or_before(messages: &[Message], idx: usize) -> usize {
    let mut open = BTreeSet::new();
    let mut best = 0;
    for (i, m) in messages.iter().enumerate().take(idx.saturating_add(1)) {
        if open.is_empty() && can_start_turn(m) {
            best = i;
        }
        open.extend(tool_call_ids(m));
        for id in tool_result_ids(m) {
            open.remove(id);
        }
    }
    best
}

/// Latest turn boundary `b` with `from < b <= len - keep_recent`.
pub fn select_boundary(messages: &[Message], from: usize, keep_recent: usize) -> Option<usize> {
    let upper = messages.len().saturating_sub(keep_recent);
    (from + 1..=upper)
        .rev()
        .find(|&b| is_turn_boundary(messages, b))
}

/// Input to a [`Compactor`].
pub struct CompactionInput<'a> {
    pub system_prompt: &'a str,
    /// The previous epoch's summary, which the new summary must subsume.
    pub previous: Option<&'a CompactionCheckpoint>,
    /// Raw messages being folded into the new summary.
    pub span: &'a [Message],
    /// Where a compactor may report live output ([`AgentEvent::CompactionDelta`]).
    pub events: &'a EventSink,
}

/// Pluggable summarization strategy.
#[async_trait]
pub trait Compactor: Send + Sync {
    /// Returns the summary message. It is placed right after the system prompt, so it should
    /// be a `Role::User` message (system messages would be merged into the system prompt).
    async fn summarize(
        &self,
        input: CompactionInput<'_>,
        cancel: CancellationToken,
    ) -> Result<Message, AgentError>;
}

/// Compactor that refuses to compact (compaction requests become a no-op error).
pub struct NoopCompactor;

#[async_trait]
impl Compactor for NoopCompactor {
    async fn summarize(
        &self,
        _input: CompactionInput<'_>,
        _cancel: CancellationToken,
    ) -> Result<Message, AgentError> {
        Err(AgentError::Compaction("compaction is disabled".into()))
    }
}

/// Deterministic rule-based compactor: keeps the first `max_chars_per_message` characters of
/// every message's text. Useful for tests and as an offline fallback.
pub struct RuleBasedCompactor {
    pub max_chars_per_message: usize,
}

#[async_trait]
impl Compactor for RuleBasedCompactor {
    async fn summarize(
        &self,
        input: CompactionInput<'_>,
        _cancel: CancellationToken,
    ) -> Result<Message, AgentError> {
        let mut out = String::from("<conversation_summary>\n");
        if let Some(prev) = input.previous {
            out.push_str(&prev.summary_message.text());
            out.push('\n');
        }
        out.push_str(&render_transcript(input.span, self.max_chars_per_message));
        out.push_str("</conversation_summary>");
        Ok(Message::user(out))
    }
}

/// Summarizes with a (typically cheaper/faster) LLM.
pub struct LlmCompactor {
    model: Arc<dyn ModelClient>,
    model_name: Option<String>,
    instructions: String,
}

impl LlmCompactor {
    pub fn new(model: Arc<dyn ModelClient>) -> Self {
        Self {
            model,
            model_name: None,
            instructions: "Summarize the conversation so far for an AI agent that will continue the task. \
                Write a concise, structured summary in plain prose or short bullet points covering: \
                1) user goals and requirements, 2) key decisions, constraints, and file paths, \
                3) important tool outcomes and created/updated artifacts, and 4) current state and open questions. \
                NEVER copy or emit raw `[tool_call ...]` / `[tool_result]` tags, raw JSON arguments, HTML/CSS/JS code, or large code/data dumps."
                .into(),
        }
    }

    pub fn with_model_name(mut self, name: impl Into<String>) -> Self {
        self.model_name = Some(name.into());
        self
    }

    pub fn with_instructions(mut self, instructions: impl Into<String>) -> Self {
        self.instructions = instructions.into();
        self
    }
}

const THINKING: &str = "thinking";
const TEXT: &str = "text";

/// Batches summary output into [`AgentEvent::CompactionDelta`]s. A preview may lose a chunk when
/// the event channel is full; it never holds up the summary.
fn live_output(events: &EventSink) -> Arc<CoalescedOutput> {
    let events = events.clone();
    CoalescedOutput::new(move |stream, delta| {
        events.try_emit(AgentEvent::CompactionDelta {
            kind: if stream == THINKING {
                CompactionDeltaKind::Thinking
            } else {
                CompactionDeltaKind::Text
            },
            delta: delta.to_string(),
        });
    })
}

#[async_trait]
impl Compactor for LlmCompactor {
    async fn summarize(
        &self,
        input: CompactionInput<'_>,
        cancel: CancellationToken,
    ) -> Result<Message, AgentError> {
        let mut transcript = String::new();
        if let Some(prev) = input.previous {
            transcript.push_str("Previous summary:\n");
            transcript.push_str(&prev.summary_message.text());
            transcript.push_str("\n\n");
        }
        transcript.push_str("Conversation:\n");
        transcript.push_str(&render_transcript(input.span, 4_000));

        // Render the span as plain text so the summarizer request carries no tool protocol.
        let mut req =
            ChatRequest::new(vec![Message::user(transcript)]).with_system(&self.instructions);
        req.model = self.model_name.clone();

        let output = live_output(input.events);
        let summary = tokio::select! {
            _ = cancel.cancelled() => return Err(AgentError::Cancelled),
            r = async {
                let mut stream = self.model.stream(req).await?;
                let mut collector = StreamCollector::new();
                while let Some(event) = stream.next().await {
                    let event = event?;
                    match &event {
                        StreamEvent::ThinkingDelta(delta) => output.push(THINKING, delta),
                        StreamEvent::TextDelta(delta) => output.push(TEXT, delta),
                        _ => {}
                    }
                    collector.push(&event);
                }
                collector.finish()
            } => r?,
        };
        // Before the caller announces `Compacted`.
        output.flush();
        Ok(Message::user(format!(
            "<conversation_summary>\n{}\n</conversation_summary>",
            summary.content
        )))
    }
}

/// Appends a deterministic recall footer to a compaction summary message so the model knows
/// exact pre-compaction turns remain archived and retrievable via `search_session_history` and
/// `read_session_messages`.
pub fn append_recall_hint(mut summary: Message, up_to_index: usize, epoch: usize) -> Message {
    let last_seq = up_to_index.saturating_sub(1);
    let hint = format!(
        "[Compacted messages seq 0..{last_seq} (epoch {epoch}). Exact details from earlier turns remain archived and can be retrieved with search_session_history or read_session_messages.]"
    );
    if summary.text().contains("search_session_history") {
        return summary;
    }
    if let Some(ContentPart::Text { text, .. }) = summary
        .content
        .iter_mut()
        .rev()
        .find(|p| matches!(p, ContentPart::Text { .. }))
    {
        if !text.ends_with('\n') {
            text.push('\n');
        }
        text.push('\n');
        text.push_str(&hint);
    } else {
        summary.content.push(ContentPart::text(hint));
    }
    summary
}

fn format_tool_call_summary(c: &oort_llm::ToolCall) -> String {
    if c.name == "render_widget" {
        let kind = c
            .arguments
            .get("widget_type")
            .and_then(|v| v.as_str())
            .unwrap_or("widget");
        let title = c
            .arguments
            .get("title")
            .or_else(|| c.arguments.get("data").and_then(|d| d.get("title")))
            .and_then(|v| v.as_str());
        let id = c.arguments.get("id").and_then(|v| v.as_str());
        return match (title, id) {
            (Some(t), Some(id)) => {
                format!("[tool_call render_widget] type={kind} id={id} title={t:?}")
            }
            (Some(t), None) => format!("[tool_call render_widget] type={kind} title={t:?}"),
            (None, Some(id)) => format!("[tool_call render_widget] type={kind} id={id}"),
            (None, None) => format!("[tool_call render_widget] type={kind}"),
        };
    }
    if c.name == "render_canvas" {
        let kind = c
            .arguments
            .get("kind")
            .and_then(|v| v.as_str())
            .unwrap_or("canvas");
        let title = c.arguments.get("title").and_then(|v| v.as_str());
        let id = c.arguments.get("id").and_then(|v| v.as_str());
        let patched = c.arguments.get("patches").is_some();
        return match (title, id) {
            (Some(t), Some(id)) => format!(
                "[tool_call render_canvas] kind={kind} id={id} title={t:?}{}",
                if patched { " (patched)" } else { "" }
            ),
            (Some(t), None) => format!("[tool_call render_canvas] kind={kind} title={t:?}"),
            (None, Some(id)) => format!(
                "[tool_call render_canvas] kind={kind} id={id}{}",
                if patched { " (patched)" } else { "" }
            ),
            (None, None) => format!("[tool_call render_canvas] kind={kind}"),
        };
    }
    format!("[tool_call {}] {}", c.name, c.arguments)
}

fn render_transcript(messages: &[Message], max_chars: usize) -> String {
    let mut out = String::new();
    for m in messages {
        for part in &m.content {
            let line = match part {
                ContentPart::Image {
                    source: ImageSource::Attachment { filename, .. },
                } => format!(
                    "[{:?}] [image: {}]",
                    m.role,
                    filename.as_deref().unwrap_or("attached")
                ),
                ContentPart::Text { text, .. } => format!("[{:?}] {text}", m.role),
                ContentPart::ToolCall(c) => format_tool_call_summary(c),
                ContentPart::ToolResult(r) => {
                    // The summarizer cannot see the pictures: name them so the summary can.
                    let images = r
                        .images
                        .iter()
                        .map(|i| match i {
                            ImageSource::Attachment { filename, .. } => {
                                format!(" [image: {}]", filename.as_deref().unwrap_or("shown"))
                            }
                            _ => " [image]".to_string(),
                        })
                        .collect::<String>();
                    format!(
                        "[tool_result{}] {}{images}",
                        if r.is_error { " error" } else { "" },
                        r.content
                    )
                }
                _ => continue,
            };
            out.extend(line.chars().take(max_chars));
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use oort_llm::ToolCall;
    use serde_json::json;

    #[test]
    fn boundary_never_splits_tool_pairs() {
        let msgs = vec![
            Message::user("a"),
            Message::assistant_parts(vec![ContentPart::ToolCall(ToolCall::new(
                "1",
                "t",
                json!({}),
            ))]),
            Message::tool_result("1", Some("t"), "r", false),
            Message::user("b"),
        ];
        assert!(is_turn_boundary(&msgs, 0));
        assert!(
            is_turn_boundary(&msgs, 1),
            "assistant after resolved history"
        );
        assert!(
            !is_turn_boundary(&msgs, 2),
            "tool result is never a cut point"
        );
        assert!(is_turn_boundary(&msgs, 3));
        assert!(!is_turn_boundary(&msgs, 4), "out of range");
        assert_eq!(select_boundary(&msgs, 0, 0), Some(3));
        assert_eq!(select_boundary(&msgs, 0, 2), Some(1));
        assert_eq!(select_boundary(&msgs, 0, 4), None);
        assert_eq!(select_boundary(&msgs, 3, 0), None);

        // A pending (unresolved) call blocks every later boundary.
        let mut open = msgs.clone();
        open.push(Message::assistant_parts(vec![ContentPart::ToolCall(
            ToolCall::new("2", "t", json!({})),
        )]));
        open.push(Message::user("steer?"));
        assert!(!is_turn_boundary(&open, 5));

        // Paging moves back to a boundary, never between a call and its result.
        assert_eq!(boundary_at_or_before(&msgs, 2), 1);
        assert_eq!(boundary_at_or_before(&msgs, 3), 3);
        assert_eq!(boundary_at_or_before(&msgs, 99), 3);
        assert_eq!(boundary_at_or_before(&open, 5), 4);
        assert_eq!(boundary_at_or_before(&msgs, 0), 0);
    }

    #[test]
    fn server_tool_turn_usage_does_not_trigger_compaction() {
        let mut state = AgentState::new("sys", vec![Message::user("search prices")]);
        state.push_message(Message::assistant_parts(vec![
            ContentPart::ServerToolUse {
                id: "srv_1".into(),
                name: "web_search_call".into(),
                action: Some("search".into()),
                input: json!({ "queries": ["deepseek flash price"] }),
                raw_provider_payload: None,
            },
            ContentPart::text("Found it."),
        ]));
        state.usage.record(&Usage {
            input_tokens: 192_000,
            output_tokens: 500,
            ..Usage::default()
        });

        let policy = CompactionPolicy::new(200_000);
        assert!(state.last_context_usage().is_none());
        assert!(
            !policy.is_over_threshold(&state),
            "cumulative server-tool input tokens must not trigger compaction"
        );

        // Once a subsequent single-pass assistant turn completes, its usage is trusted again.
        state.push_message(Message::user("thanks"));
        state.push_message(Message::assistant("you're welcome"));
        state.usage.record(&Usage {
            input_tokens: 170_000,
            output_tokens: 20,
            ..Usage::default()
        });
        assert!(state.last_context_usage().is_some());
        assert!(policy.is_over_threshold(&state));
    }

    #[test]
    fn gemini_server_tool_turn_usage_still_calibrates_compaction() {
        let mut state = AgentState::new("sys", vec![Message::user("search rust")]);
        state.push_message(Message::assistant_parts(vec![
            ContentPart::ServerToolUse {
                id: "st_1".into(),
                name: "GOOGLE_SEARCH_WEB".into(),
                action: Some("GOOGLE_SEARCH_WEB".into()),
                input: json!({ "queries": ["rust"] }),
                raw_provider_payload: Some(json!({
                    "toolCall": {
                        "id": "st_1",
                        "toolType": "GOOGLE_SEARCH_WEB",
                        "args": { "queries": ["rust"] }
                    }
                })),
            },
            ContentPart::text("Found it."),
        ]));
        state.usage.record(&Usage {
            input_tokens: 170_000,
            output_tokens: 500,
            ..Usage::default()
        });

        let policy = CompactionPolicy::new(200_000);
        assert!(
            state.last_context_usage().is_some(),
            "Gemini promptTokenCount is single-request and should remain a valid calibration point"
        );
        assert!(policy.is_over_threshold(&state));
    }

    #[test]
    fn render_transcript_strips_inline_html_payloads_from_widget_calls() {
        let msgs = vec![Message::assistant_parts(vec![ContentPart::ToolCall(
            ToolCall::new(
                "w1",
                "render_widget",
                json!({
                    "widget_type": "inline_html",
                    "id": "matter-demo",
                    "data": {
                        "title": "Matter.js Demo",
                        "html": "<style>#mg8{}</style><script>console.log('big')</script>"
                    }
                }),
            ),
        )])];
        let rendered = render_transcript(&msgs, 4_000);
        assert!(rendered.contains("type=inline_html"));
        assert!(rendered.contains("id=matter-demo"));
        assert!(rendered.contains("Matter.js Demo"));
        assert!(!rendered.contains("<style>"));
        assert!(!rendered.contains("<script>"));
    }

    #[test]
    fn render_transcript_names_tool_result_images() {
        let result = oort_llm::ToolResult {
            images: vec![ImageSource::Attachment {
                attachment_id: "a".into(),
                media_type: "image/png".into(),
                filename: Some("chart.png".into()),
                width: None,
                height: None,
            }],
            ..oort_llm::ToolResult::ok("v", Some("view_image"), "chart.png, 800×600")
        };
        let msgs = vec![Message::new(
            Role::Tool,
            vec![ContentPart::ToolResult(result)],
        )];
        let rendered = render_transcript(&msgs, 4_000);
        assert!(
            rendered.contains("chart.png, 800×600 [image: chart.png]"),
            "{rendered}"
        );
    }

    #[test]
    fn append_recall_hint_includes_seq_range_and_tools() {
        let msg = Message::user("<conversation_summary>\nSummary body\n</conversation_summary>");
        let out = append_recall_hint(msg, 48, 1);
        let text = out.text();
        assert!(text.contains("seq 0..47 (epoch 1)"));
        assert!(text.contains("search_session_history"));
        assert!(text.contains("read_session_messages"));
        // Calling twice is idempotent.
        let out2 = append_recall_hint(out.clone(), 48, 1);
        assert_eq!(out2.text(), text);
    }
}
