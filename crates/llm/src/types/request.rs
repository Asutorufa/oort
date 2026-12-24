use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Citation, ClientIdentity, ContentPart, Message, Role, ServerToolConfig, ToolCall};
use crate::Error;

/// JSON Schema definition of a callable tool/function.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolDefinition {
    pub name: String,
    pub description: String,
    /// JSON Schema object describing the tool's parameters.
    pub parameters: Value,
}

impl ToolDefinition {
    pub fn new(name: impl Into<String>, description: impl Into<String>, parameters: Value) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            parameters,
        }
    }

    /// This definition with the schema's keys sorted (#120): what is persisted as the frozen
    /// catalog and sent to providers.
    #[must_use]
    pub fn canonical(&self) -> Self {
        Self {
            name: self.name.clone(),
            description: self.description.clone(),
            parameters: crate::canonical::canonical(self.parameters.clone()),
        }
    }
}

/// Controls how the model chooses among provided tools.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToolChoice {
    Auto,
    None,
    Required,
    Tool { name: String },
}

/// Reasoning effort hint for thinking-capable models.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReasoningEffort {
    /// Hardly any; the least of models that cannot be told not to think.
    Minimal,
    Low,
    Medium,
    High,
    /// Above `High` where the vendor has it; otherwise its closest level.
    XHigh,
    /// The vendor's highest level.
    Max,
}

/// Configuration for extended thinking / reasoning models.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ThinkingConfig {
    pub enabled: bool,
    /// Token budget for thinking (used by Anthropic and Gemini `thinkingBudget`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub budget_tokens: Option<u32>,
    /// Qualitative reasoning effort (used by OpenAI and Gemini `thinkingLevel`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<ReasoningEffort>,
    /// Keep earlier turns' reasoning in context (Z.ai `clear_thinking: false`, Kimi
    /// `thinking.keep: "all"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preserve_history: Option<bool>,
    /// Return reasoning apart from the answer (MiniMax OpenAI `reasoning_split`, default on).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub split_reasoning: Option<bool>,
}

impl ThinkingConfig {
    pub fn enabled() -> Self {
        Self {
            enabled: true,
            ..Default::default()
        }
    }

    pub fn with_budget(budget_tokens: u32) -> Self {
        Self {
            enabled: true,
            budget_tokens: Some(budget_tokens),
            ..Default::default()
        }
    }

    pub fn with_effort(effort: ReasoningEffort) -> Self {
        Self {
            enabled: true,
            effort: Some(effort),
            ..Default::default()
        }
    }

    pub fn disabled() -> Self {
        Self::default()
    }
}

/// Cache lifetime hint for prompt/prefix caching.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CacheTtl {
    /// Short-lived cache (Anthropic default 5m ephemeral, OpenAI in-memory).
    FiveMinutes,
    /// Extended 1-hour cache (Anthropic `ttl: "1h"`).
    OneHour,
    /// Extended 24-hour cache (OpenAI `prompt_cache_retention: "24h"`).
    TwentyFourHours,
}

/// Prompt / prefix caching configuration applied across providers.
///
/// - **Anthropic**: attaches `cache_control` breakpoints to the last tool, the system prompt,
///   and the last block of the latest message (never exceeding Anthropic's 4-breakpoint limit).
/// - **OpenAI / OpenAI Responses**: forwards `prompt_cache_key` (for sticky cache routing)
///   and `prompt_cache_retention` when `ttl` is `TwentyFourHours`.
/// - **Gemini**: forwards explicit `cached_content` resource name when provided; otherwise relies
///   on deterministic `systemInstruction` + `tools` + `contents` ordering for implicit caching.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PromptCacheConfig {
    /// Enables provider cache hints (e.g. Anthropic `cache_control` breakpoints).
    pub enabled: bool,
    /// Optional cache routing key (OpenAI `prompt_cache_key`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// Optional cache TTL hint.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ttl: Option<CacheTtl>,
    /// Optional explicit cached content resource name (Gemini `cachedContents/...`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cached_content: Option<String>,
}

impl PromptCacheConfig {
    pub fn enabled() -> Self {
        Self {
            enabled: true,
            ..Default::default()
        }
    }

    pub fn with_key(mut self, key: impl Into<String>) -> Self {
        self.enabled = true;
        self.key = Some(key.into());
        self
    }

    pub fn with_ttl(mut self, ttl: CacheTtl) -> Self {
        self.enabled = true;
        self.ttl = Some(ttl);
        self
    }

    pub fn with_cached_content(mut self, resource_name: impl Into<String>) -> Self {
        self.enabled = true;
        self.cached_content = Some(resource_name.into());
        self
    }
}

/// Provider-agnostic prompt cache boundary.
///
/// Adapters that support explicit breakpoints (Anthropic `cache_control`) translate these into
/// provider markers; adapters with implicit/automatic prefix caching (OpenAI, Gemini) ignore them.
/// When [`ChatRequest::cache_breakpoints`] is empty, adapters fall back to their default placement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CacheBreakpoint {
    /// End of the static prefix: tool definitions and the system prompt.
    ToolsAndSystem,
    /// End of `messages[index]` (index into [`ChatRequest::messages`]).
    AfterMessage { index: usize },
}

/// Provider-agnostic chat completion request.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ChatRequest {
    /// Optional model override; if `None`, the client's configured default model is used.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Optional top-level system instruction (merged with any `Role::System` messages).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system: Option<String>,
    pub messages: Vec<Message>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<ToolDefinition>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_choice: Option<ToolChoice>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top_p: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top_k: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stop_sequences: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking: Option<ThinkingConfig>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt_cache: Option<PromptCacheConfig>,
    /// Explicit, provider-agnostic cache boundaries (only honored when `prompt_cache` is enabled).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cache_breakpoints: Vec<CacheBreakpoint>,
    /// Provider-hosted server tools (web search, URL context, code execution, file search).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_tools: Option<ServerToolConfig>,
    /// Ask the provider to also return a conversation title (DeepSeek `title.enabled`; adapters
    /// send nothing for other vendors). A top-level parameter outside the cached prefix.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub generate_title: bool,
    /// Optional top-level JSON fields merged into the request body (escape hatch for custom vendors).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_body: Option<Value>,
    /// Overrides the client's [`ClientIdentity`] for this request (headers only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_identity: Option<ClientIdentity>,
}

impl ChatRequest {
    pub fn new(messages: Vec<Message>) -> Self {
        Self {
            messages,
            ..Default::default()
        }
    }

    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = Some(model.into());
        self
    }

    pub fn with_system(mut self, system: impl Into<String>) -> Self {
        self.system = Some(system.into());
        self
    }

    pub fn with_tools(mut self, tools: Vec<ToolDefinition>) -> Self {
        self.tools = tools;
        self
    }

    pub fn with_tool_choice(mut self, tool_choice: ToolChoice) -> Self {
        self.tool_choice = Some(tool_choice);
        self
    }

    pub fn with_max_tokens(mut self, max_tokens: u32) -> Self {
        self.max_tokens = Some(max_tokens);
        self
    }

    pub fn with_temperature(mut self, temperature: f32) -> Self {
        self.temperature = Some(temperature);
        self
    }

    pub fn with_top_p(mut self, top_p: f32) -> Self {
        self.top_p = Some(top_p);
        self
    }

    pub fn with_top_k(mut self, top_k: u32) -> Self {
        self.top_k = Some(top_k);
        self
    }

    pub fn with_stop_sequences(mut self, stop_sequences: Vec<String>) -> Self {
        self.stop_sequences = stop_sequences;
        self
    }

    pub fn with_thinking(mut self, thinking: ThinkingConfig) -> Self {
        self.thinking = Some(thinking);
        self
    }

    pub fn with_prompt_cache(mut self, prompt_cache: PromptCacheConfig) -> Self {
        self.prompt_cache = Some(prompt_cache);
        self
    }

    pub fn with_cache_breakpoints(mut self, breakpoints: Vec<CacheBreakpoint>) -> Self {
        self.cache_breakpoints = breakpoints;
        self
    }

    pub fn with_server_tools(mut self, server_tools: ServerToolConfig) -> Self {
        self.server_tools = Some(server_tools);
        self
    }

    pub fn with_extra_body(mut self, extra_body: Value) -> Self {
        self.extra_body = Some(extra_body);
        self
    }

    pub fn with_client_identity(mut self, identity: ClientIdentity) -> Self {
        self.client_identity = Some(identity);
        self
    }

    /// Resolves the effective model name or returns `Error::InvalidConfig` if empty.
    pub(crate) fn resolve_model<'a>(&'a self, default_model: &'a str) -> Result<&'a str, Error> {
        let model = self
            .model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| default_model.trim());
        if model.is_empty() {
            return Err(Error::InvalidConfig(
                "model name must not be empty".to_string(),
            ));
        }
        Ok(model)
    }

    /// Combines `self.system` and any `Role::System` messages into a single system prompt,
    /// returning `(combined_system, non_system_messages)`.
    pub(crate) fn split_system_messages(&self) -> (Option<String>, Vec<&Message>) {
        let mut system_parts = Vec::new();
        if let Some(sys) = &self.system
            && !sys.is_empty()
        {
            system_parts.push(sys.clone());
        }

        let mut non_system = Vec::with_capacity(self.messages.len());
        for message in &self.messages {
            if message.role == Role::System {
                let text = message.text();
                if !text.is_empty() {
                    system_parts.push(text);
                }
            } else {
                non_system.push(message);
            }
        }

        let system = if system_parts.is_empty() {
            None
        } else {
            Some(system_parts.join("\n\n"))
        };
        (system, non_system)
    }
}

/// Token usage statistics reported by the model.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_read_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_creation_tokens: Option<u64>,
    /// Provider's own accounting of server tool calls (xAI `server_side_tool_usage_details`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_side_tool_usage: Option<Value>,
}

/// Normalized reason why generation stopped.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    EndTurn,
    MaxTokens,
    ToolUse,
    StopSequence,
    ContentFilter,
    Other(String),
}

/// Complete non-streaming (or collected streaming) chat response.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ChatResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking_signature: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
    /// Chronological provider-hosted server tool uses and results (never executed locally).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub server_tool_blocks: Vec<ContentPart>,
    /// Unified citations extracted from provider-hosted search/grounding.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub citations: Vec<Citation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<StopReason>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
    /// Conversation title the provider generated (see [`ChatRequest::generate_title`]). Never
    /// part of the history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

impl ChatResponse {
    /// Converts this response into an assistant [`Message`] suitable for appending to
    /// conversation history in a multi-turn agent loop.
    pub fn into_assistant_message(self) -> Message {
        let mut parts = Vec::new();
        if let Some(thinking) = self.thinking {
            if !thinking.is_empty() || self.thinking_signature.is_some() {
                parts.push(ContentPart::Thinking {
                    thinking,
                    signature: self.thinking_signature,
                });
            }
        } else if let Some(signature) = self.thinking_signature {
            parts.push(ContentPart::Thinking {
                thinking: String::new(),
                signature: Some(signature),
            });
        }
        parts.extend(self.server_tool_blocks);
        if !self.content.is_empty() || !self.citations.is_empty() {
            parts.push(ContentPart::Text {
                text: self.content,
                citations: self.citations,
            });
        }
        for call in self.tool_calls {
            parts.push(ContentPart::ToolCall(call));
        }
        Message::assistant_parts(parts)
    }
}
