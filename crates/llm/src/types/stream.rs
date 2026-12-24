use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{
    ChatRequest, ChatResponse, Citation, ContentPart, StopReason, ToolCall, Usage, Vendor,
};
use crate::Error;

/// Incremental event emitted by [`crate::LlmClient::chat_stream`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StreamEvent {
    /// Initial response metadata (id, model).
    MessageStart {
        #[serde(skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
    /// The provider refused the thinking setting; the answer is to a request with another one.
    /// Each is `default`, `off`, `on` or a level. Comes first, and only once per model: later
    /// requests are sent with what it takes.
    ThinkingAdjusted { asked: String, sent: String },
    /// Incremental assistant text output.
    TextDelta(String),
    /// Incremental reasoning / chain-of-thought text.
    ThinkingDelta(String),
    /// Incremental cryptographic/opaque thinking signature (Anthropic / Gemini).
    ThinkingSignatureDelta(String),
    /// Start of a streamed tool call at `index`.
    ToolCallStart {
        index: usize,
        id: String,
        name: String,
    },
    /// Incremental JSON arguments fragment for the tool call at `index`.
    ToolCallDelta {
        index: usize,
        arguments_delta: String,
    },
    /// Marks completion of the tool call at `index`.
    ToolCallEnd { index: usize },
    /// Reasoning signature attached to the tool call at `index` (Gemini).
    ToolCallSignature { index: usize, signature: String },
    /// Provider-hosted server tool invocation observed in stream.
    ServerToolUse {
        id: String,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        action: Option<String>,
        #[serde(default)]
        input: Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        raw_provider_payload: Option<Value>,
    },
    /// Provider-hosted server tool result observed in stream.
    ServerToolResult {
        tool_use_id: String,
        name: String,
        #[serde(default)]
        summary: String,
        #[serde(default)]
        is_error: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        raw_provider_payload: Option<Value>,
    },
    /// Citation source observed in stream.
    Citation(Citation),
    /// Token usage update.
    Usage(Usage),
    /// Provider-generated conversation title.
    Title(String),
    /// Stream completion marker with optional stop reason.
    Done {
        #[serde(skip_serializing_if = "Option::is_none")]
        stop_reason: Option<StopReason>,
    },
}

#[derive(Debug, Default)]
struct PendingToolCall {
    id: String,
    name: String,
    signature: Option<String>,
    arguments_buf: String,
}

/// Accumulates [`StreamEvent`] items into a complete [`ChatResponse`].
#[derive(Debug, Default)]
pub struct StreamCollector {
    id: Option<String>,
    model: Option<String>,
    content: String,
    thinking: Option<String>,
    thinking_signature: Option<String>,
    tool_calls: BTreeMap<usize, PendingToolCall>,
    server_tool_blocks: Vec<ContentPart>,
    citations: Vec<Citation>,
    stop_reason: Option<StopReason>,
    usage: Option<Usage>,
    title: Option<String>,
}

impl StreamCollector {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, event: &StreamEvent) {
        match event {
            StreamEvent::MessageStart { id, model } => {
                if id.is_some() {
                    self.id = id.clone();
                }
                if model.is_some() {
                    self.model = model.clone();
                }
            }
            StreamEvent::ThinkingAdjusted { .. } => {}
            StreamEvent::TextDelta(text) => {
                self.content.push_str(text);
            }
            StreamEvent::ThinkingDelta(delta) => {
                if !delta.is_empty() {
                    self.thinking
                        .get_or_insert_with(String::new)
                        .push_str(delta);
                }
            }
            StreamEvent::ThinkingSignatureDelta(sig) => {
                if !sig.is_empty() {
                    self.thinking_signature
                        .get_or_insert_with(String::new)
                        .push_str(sig);
                }
            }
            StreamEvent::ToolCallStart { index, id, name } => {
                let entry = self.tool_calls.entry(*index).or_default();
                if !id.is_empty() {
                    entry.id = id.clone();
                }
                if !name.is_empty() {
                    entry.name = name.clone();
                }
            }
            StreamEvent::ToolCallDelta {
                index,
                arguments_delta,
            } => {
                let entry = self.tool_calls.entry(*index).or_default();
                entry.arguments_buf.push_str(arguments_delta);
            }
            StreamEvent::ToolCallEnd { .. } => {}
            StreamEvent::ToolCallSignature { index, signature } => {
                if !signature.is_empty() {
                    self.tool_calls.entry(*index).or_default().signature = Some(signature.clone());
                }
            }
            StreamEvent::ServerToolUse {
                id,
                name,
                action,
                input,
                raw_provider_payload,
            } => {
                self.server_tool_blocks.push(ContentPart::ServerToolUse {
                    id: id.clone(),
                    name: name.clone(),
                    action: action.clone(),
                    input: input.clone(),
                    raw_provider_payload: raw_provider_payload.clone(),
                });
            }
            StreamEvent::ServerToolResult {
                tool_use_id,
                name,
                summary,
                is_error,
                raw_provider_payload,
            } => {
                self.server_tool_blocks.push(ContentPart::ServerToolResult {
                    tool_use_id: tool_use_id.clone(),
                    name: name.clone(),
                    summary: summary.clone(),
                    is_error: *is_error,
                    raw_provider_payload: raw_provider_payload.clone(),
                });
            }
            StreamEvent::Citation(c) => {
                if !self.citations.iter().any(|existing| existing.url == c.url) {
                    self.citations.push(c.clone());
                }
            }
            StreamEvent::Usage(usage) => {
                self.usage = Some(usage.clone());
            }
            StreamEvent::Title(title) => {
                self.title = Some(title.clone());
            }
            StreamEvent::Done { stop_reason } => {
                if stop_reason.is_some() {
                    self.stop_reason = stop_reason.clone();
                }
            }
        }
    }

    /// Finalizes collection and parses accumulated tool call argument strings as JSON.
    pub fn finish(self) -> Result<ChatResponse, Error> {
        let mut tool_calls = Vec::with_capacity(self.tool_calls.len());
        for (_, pending) in self.tool_calls {
            let arguments = parse_tool_arguments(&pending.arguments_buf)?;
            tool_calls.push(ToolCall {
                id: pending.id,
                name: pending.name,
                arguments,
                signature: pending.signature,
            });
        }

        Ok(ChatResponse {
            id: self.id,
            model: self.model,
            content: self.content,
            thinking: self.thinking,
            thinking_signature: self.thinking_signature,
            tool_calls,
            server_tool_blocks: self.server_tool_blocks,
            citations: self.citations,
            stop_reason: self.stop_reason,
            usage: self.usage,
            title: self.title,
        })
    }
}

/// Adds DeepSeek's native title request to a request body. Other vendors reject the field.
pub(crate) fn apply_title_request(vendor: Vendor, request: &ChatRequest, body: &mut Value) {
    if vendor == Vendor::Deepseek
        && request.generate_title
        && let Some(obj) = body.as_object_mut()
    {
        obj.insert("title".to_string(), json!({ "enabled": true }));
    }
}

/// A non-empty title string from a response field of any JSON type.
pub(crate) fn title_of(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(ToString::to_string)
}

/// Parses a tool call JSON arguments string into a [`serde_json::Value`].
/// Empty or whitespace-only strings default to `{}`.
pub(crate) fn parse_tool_arguments(raw: &str) -> Result<Value, Error> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(json!({}));
    }
    Ok(serde_json::from_str(trimmed)?)
}
