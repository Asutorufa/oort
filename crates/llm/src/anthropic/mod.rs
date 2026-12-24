use std::collections::BTreeMap;

use oort_catalog::Level;
use reqwest::Client as HttpClient;
use reqwest::header::HeaderMap;
use serde::Serialize;
use serde_json::{Value, json};

use crate::Error;
use crate::client::{ChatStream, LlmClient};
use crate::error::extract_error_message_from_value;
use crate::gateway::{AiGatewayMode, Attach, GatewayState, GatewayTarget};
use crate::http::{apply_headers, bytes_stream, insert_header, normalize_base_url, send};
use crate::models::WireProtocol;
use crate::openai::cache_key;
use crate::openai_responses::{compat_needs_chat, merge_extra_body};
use crate::sse::parse_sse_stream;
use crate::thinking::{Choice, Endpoint, Plan, Sent, ThinkingOptions};
use crate::types::{
    CacheBreakpoint, CacheTtl, ChatRequest, ChatResponse, Citation, ClientIdentity, ContentPart,
    DocumentSource, ImageSource, Message, PromptCacheConfig, Role, StopReason, StreamEvent,
    ToolCall, ToolChoice, ToolDefinition, Usage, Vendor, apply_title_request, extract_domain,
    title_of,
};
use crate::vendor::{ProviderOptions, ServiceTier, is_minimax_flash, minimax_top_p};

pub const DEFAULT_ANTHROPIC_BASE_URL: &str = "https://api.anthropic.com";
pub const DEFAULT_ANTHROPIC_VERSION: &str = "2023-06-01";
pub(super) const DEFAULT_MAX_TOKENS: u32 = 4096;
pub(super) const DEFAULT_THINKING_BUDGET_TOKENS: u32 = 1024;
/// Hard upper bound on `cache_control` blocks per Anthropic request.
pub(super) const ANTHROPIC_MAX_CACHE_BREAKPOINTS: usize = 4;

/// HTTP client for the Anthropic Messages API (`/v1/messages`, `/v1/models`).
#[derive(Debug, Clone)]
pub struct AnthropicClient {
    http: HttpClient,
    base_url: String,
    api_key: String,
    model: String,
    vendor: Vendor,
    extra_body: Option<Value>,
    anthropic_version: String,
    extra_headers: HeaderMap,
    options: ProviderOptions,
}

impl AnthropicClient {
    pub fn new(api_key: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            http: HttpClient::new(),
            base_url: DEFAULT_ANTHROPIC_BASE_URL.to_string(),
            api_key: api_key.into(),
            model: model.into(),
            vendor: Vendor::Anthropic,
            extra_body: None,
            anthropic_version: DEFAULT_ANTHROPIC_VERSION.to_string(),
            extra_headers: HeaderMap::new(),
            options: ProviderOptions::default(),
        }
    }

    pub fn with_vendor(mut self, vendor: Vendor) -> Self {
        self.vendor = vendor;
        self
    }

    pub fn with_extra_body(mut self, extra_body: Option<Value>) -> Self {
        self.extra_body = extra_body;
        self
    }

    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }

    pub fn with_version(mut self, version: impl Into<String>) -> Self {
        self.anthropic_version = version.into();
        self
    }

    pub fn with_http_client(mut self, http: HttpClient) -> Self {
        self.http = http;
        self
    }

    pub fn with_header(mut self, name: &str, value: &str) -> Result<Self, Error> {
        insert_header(&mut self.extra_headers, name, value)?;
        Ok(self)
    }

    pub fn with_options(mut self, options: ProviderOptions) -> Self {
        // A gateway attached earlier stays: its base URL rewrite already happened.
        let gateway = self.options.gateway.take();
        self.options = options;
        self.options.gateway = self.options.gateway.take().or(gateway);
        self
    }

    pub fn with_identity(mut self, identity: ClientIdentity) -> Self {
        self.options.identity = identity;
        self
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    pub fn set_model(&mut self, model: impl Into<String>) {
        self.model = model.into();
    }

    fn messages_url(&self) -> String {
        let base = normalize_base_url(&self.base_url, DEFAULT_ANTHROPIC_BASE_URL);
        if base.ends_with("/messages") {
            base.to_string()
        } else if base.ends_with("/v1") {
            format!("{base}/messages")
        } else {
            format!("{base}/v1/messages")
        }
    }

    fn models_url(&self) -> String {
        let base = normalize_base_url(&self.base_url, DEFAULT_ANTHROPIC_BASE_URL);
        if base.ends_with("/models") {
            base.to_string()
        } else if let Some(stripped) = base.strip_suffix("/messages") {
            format!("{stripped}/models")
        } else if base.ends_with("/v1") {
            format!("{base}/models")
        } else {
            format!("{base}/v1/models")
        }
    }

    /// Adds authentication, version and vendor headers.
    fn prepare(
        &self,
        builder: reqwest::RequestBuilder,
        identity: Option<&ClientIdentity>,
        cache_key: Option<&str>,
    ) -> Result<reqwest::RequestBuilder, Error> {
        let headers =
            self.options
                .headers(self.vendor, identity, cache_key, &self.extra_headers)?;
        let builder = self
            .options
            .authorize(builder, self.vendor, &self.api_key, true)
            .header("anthropic-version", &self.anthropic_version);
        Ok(apply_headers(builder, &headers))
    }

    fn post(&self, request: &ChatRequest) -> Result<reqwest::RequestBuilder, Error> {
        let builder = self
            .http
            .post(self.messages_url())
            .header("Content-Type", "application/json");
        self.prepare(
            builder,
            request.client_identity.as_ref(),
            cache_key(request),
        )
    }

    fn thinks_at<'a>(&'a self, model: &'a str) -> Endpoint<'a> {
        Endpoint {
            protocol: WireProtocol::AnthropicMessages,
            vendor: self.vendor,
            options: &self.options,
            base_url: normalize_base_url(&self.base_url, DEFAULT_ANTHROPIC_BASE_URL),
            model,
        }
    }

    fn thinking(&self, request: &ChatRequest) -> Result<Plan, Error> {
        let model = request.resolve_model(&self.model)?;
        Ok(self.thinks_at(model).plan(request.thinking.as_ref()))
    }

    #[cfg(test)]
    pub(crate) fn build_request_body(
        &self,
        request: &ChatRequest,
        stream: bool,
    ) -> Result<AnthropicMessagesRequest, Error> {
        self.request_body(request, stream, self.thinking(request)?.choice())
    }

    fn request_body(
        &self,
        request: &ChatRequest,
        stream: bool,
        choice: Choice,
    ) -> Result<AnthropicMessagesRequest, Error> {
        let model = request.resolve_model(&self.model)?.to_string();
        let (system_text, _) = request.split_system_messages();
        let cache_control = build_cache_control(request.prompt_cache.as_ref());

        // Tools: preserve exact order; append server tools; attach cache_control to the last tool when caching is enabled.
        self.options
            .check_server_tools(self.vendor, request.server_tools.as_ref())?;
        if self
            .options
            .gateway
            .as_ref()
            .is_some_and(|g| g.config.mode == AiGatewayMode::Compat)
        {
            return Err(compat_needs_chat());
        }
        let mut tool_list: Vec<Value> = request.tools.iter().map(encode_anthropic_tool).collect();
        if let Some(st) = &request.server_tools {
            append_anthropic_server_tools(self.vendor, st, &mut tool_list);
        }
        let mut tools = if tool_list.is_empty() {
            None
        } else {
            Some(tool_list)
        };
        // Explicit breakpoints override the default placement (last tool + system + latest tail).
        let explicit = !request.cache_breakpoints.is_empty();
        let static_breakpoint = !explicit
            || request
                .cache_breakpoints
                .contains(&CacheBreakpoint::ToolsAndSystem);

        if static_breakpoint
            && let (Some(cc), Some(tool_list)) = (&cache_control, tools.as_mut())
            && let Some(last_tool) = tool_list.last_mut()
            && let Some(obj) = last_tool.as_object_mut()
        {
            obj.insert("cache_control".to_string(), cc.clone());
        }

        // System: use block array with cache_control when caching is enabled; otherwise plain string.
        let system_has_breakpoint = static_breakpoint && system_text.is_some();
        let system = system_text.map(|text| {
            if let (Some(cc), true) = (&cache_control, static_breakpoint) {
                json!([{
                    "type": "text",
                    "text": text,
                    "cache_control": cc
                }])
            } else {
                Value::String(text)
            }
        });

        // Messages: merge consecutive same-role turns (Anthropic requires alternating user/assistant).
        // `block_pos[i]` records where `request.messages[i]` ends: (merged message index, block index).
        let mut messages: Vec<AnthropicMessage> = Vec::new();
        let mut block_pos: Vec<Option<(usize, usize)>> = vec![None; request.messages.len()];
        for (orig_idx, msg) in request.messages.iter().enumerate() {
            if msg.role == Role::System {
                continue;
            }
            let (role, blocks) = encode_anthropic_message(msg, self.vendor);
            if blocks.is_empty() {
                continue;
            }
            if let Some(last) = messages.last_mut()
                && last.role == role
            {
                last.content.extend(blocks);
            } else {
                messages.push(AnthropicMessage {
                    role,
                    content: blocks,
                });
            }
            let m = messages.len() - 1;
            block_pos[orig_idx] = Some((m, messages[m].content.len() - 1));
        }

        if let Some(cc) = &cache_control {
            let targets: Vec<(usize, usize)> = if explicit {
                // Anthropic allows at most 4 breakpoints; keep the latest message boundaries.
                let used = if static_breakpoint {
                    usize::from(tools.is_some()) + usize::from(system_has_breakpoint)
                } else {
                    0
                };
                let mut idxs: Vec<usize> = request
                    .cache_breakpoints
                    .iter()
                    .filter_map(|bp| match bp {
                        CacheBreakpoint::AfterMessage { index } => Some(*index),
                        CacheBreakpoint::ToolsAndSystem => None,
                    })
                    .collect();
                idxs.sort_unstable();
                idxs.dedup();
                let mut pos: Vec<(usize, usize)> = idxs
                    .into_iter()
                    .filter_map(|i| block_pos.get(i).copied().flatten())
                    .collect();
                pos.dedup();
                let keep = ANTHROPIC_MAX_CACHE_BREAKPOINTS.saturating_sub(used);
                let skip = pos.len().saturating_sub(keep);
                pos.into_iter().skip(skip).collect()
            } else {
                // Rolling conversation prefix breakpoint on the last block of the latest message.
                // Total: at most 3 (last tool + system + latest tail) <= Anthropic's limit of 4.
                messages
                    .last()
                    .map(|m| (messages.len() - 1, m.content.len() - 1))
                    .into_iter()
                    .collect()
            };
            for (m, b) in targets {
                if let Some(obj) = messages[m].content[b].as_object_mut() {
                    obj.insert("cache_control".to_string(), cc.clone());
                }
            }
        }

        let tool_choice = if tools.is_some() {
            request.tool_choice.as_ref().and_then(|c| {
                if self.vendor == Vendor::Deepseek
                    && matches!(
                        c,
                        ToolChoice::Tool { name }
                            if name == "deepseek_web_search" || name == "deepseek_read_url"
                    )
                {
                    None
                } else {
                    Some(encode_anthropic_tool_choice(c))
                }
            })
        } else {
            None
        };

        let minimax = self.vendor == Vendor::Minimax;
        let adaptive = claude::is_adaptive(&model);
        let mut output_config = None;
        // Thinking counts towards `max_tokens`.
        let mut headroom = None;
        let thinking = request.thinking.as_ref().and_then(|t| {
            match choice {
                Choice::Omit => None,
                Choice::Off | Choice::None => Some(AnthropicThinkingConfig::Disabled),
                Choice::On | Choice::Level(_) if minimax || adaptive => {
                    output_config = choice.effort().map(|e| json!({ "effort": e }));
                    if let (Choice::Level(level), true) = (choice, adaptive) {
                        headroom = Some(anthropic_budget(level));
                    }
                    Some(AnthropicThinkingConfig::Adaptive {
                        // Left out by default from Claude 4.7 on.
                        display: adaptive.then_some("summarized"),
                    })
                }
                Choice::On | Choice::Level(_) if self.vendor == Vendor::Deepseek => {
                    Some(AnthropicThinkingConfig::EnabledNoBudget)
                }
                Choice::On | Choice::Level(_) => {
                    let level = match choice {
                        Choice::Level(level) => Some(level),
                        _ => t.effort.map(Level::from),
                    };
                    Some(AnthropicThinkingConfig::Enabled {
                        budget_tokens: (t.budget_tokens.filter(|_| t.enabled))
                            .or(level.map(anthropic_budget))
                            .unwrap_or(DEFAULT_THINKING_BUDGET_TOKENS),
                    })
                }
            }
        });
        let thinking_on = matches!(
            thinking,
            Some(
                AnthropicThinkingConfig::Enabled { .. }
                    | AnthropicThinkingConfig::EnabledNoBudget
                    | AnthropicThinkingConfig::Adaptive { .. }
            )
        );

        // `max_tokens` must exceed the thinking budget.
        let max_tokens = match (request.max_tokens, &thinking) {
            (Some(mt), Some(AnthropicThinkingConfig::Enabled { budget_tokens }))
                if mt <= *budget_tokens =>
            {
                budget_tokens.saturating_add(DEFAULT_MAX_TOKENS)
            }
            (Some(mt), _) => mt,
            (None, Some(AnthropicThinkingConfig::Enabled { budget_tokens })) => (*budget_tokens)
                .saturating_add(DEFAULT_MAX_TOKENS)
                .max(16384),
            (None, _) => match headroom {
                Some(h) => DEFAULT_MAX_TOKENS.saturating_add(h).max(16384),
                None => DEFAULT_MAX_TOKENS,
            },
        };

        let stop_sequences = if request.stop_sequences.is_empty() {
            None
        } else {
            Some(request.stop_sequences.clone())
        };

        // Extended thinking rejects a custom temperature / top_k (and top_p below 0.95);
        // MiniMax accepts them but only takes top_p in (0, 1].
        let strict = thinking_on && !minimax;
        let top_p = if minimax {
            minimax_top_p(request.top_p)
        } else {
            // The adaptive ones do not take it at all.
            (request.top_p).filter(|p| !thinking_on || (!adaptive && *p >= 0.95))
        };
        let service_tier = self
            .options
            .service_tier
            .filter(|_| minimax && !is_minimax_flash(&model))
            .map(ServiceTier::as_str);

        Ok(AnthropicMessagesRequest {
            model,
            max_tokens,
            system,
            messages,
            tools,
            tool_choice,
            temperature: request.temperature.filter(|_| !strict),
            top_p,
            top_k: request.top_k.filter(|_| !strict),
            stop_sequences,
            thinking,
            output_config,
            service_tier,
            stream: Some(stream),
        })
    }

    #[cfg(test)]
    pub(crate) fn build_request_json(
        &self,
        request: &ChatRequest,
        stream: bool,
    ) -> Result<Value, Error> {
        self.request_json(request, stream, self.thinking(request)?.choice())
    }

    fn request_json(
        &self,
        request: &ChatRequest,
        stream: bool,
        thinking: Choice,
    ) -> Result<Value, Error> {
        let body = self.request_body(request, stream, thinking)?;
        let mut val = serde_json::to_value(body)?;
        apply_title_request(self.vendor, request, &mut val);
        merge_extra_body(&mut val, self.extra_body.as_ref());
        merge_extra_body(&mut val, request.extra_body.as_ref());
        // Sorted keys whatever `serde_json` features the build unified (#120).
        crate::canonical::canonicalize(&mut val);
        Ok(val)
    }
}

/// Thinking budget for a level.
fn anthropic_budget(level: Level) -> u32 {
    match level {
        Level::Minimal | Level::Low => 4_096,
        Level::Medium => 10_240,
        Level::High => 24_576,
        Level::XHigh => 32_768,
        Level::Max => 48_000,
    }
}

impl GatewayTarget for AnthropicClient {}

impl Attach for AnthropicClient {
    fn attach(&mut self, gateway: GatewayState) -> Result<(), Error> {
        if gateway.config.mode == AiGatewayMode::Compat {
            return Err(compat_needs_chat());
        }
        let current = normalize_base_url(&self.base_url, DEFAULT_ANTHROPIC_BASE_URL);
        self.base_url = gateway.config.base_url(self.vendor, current, true)?;
        self.options.gateway = Some(gateway);
        Ok(())
    }
}

impl LlmClient for AnthropicClient {
    async fn chat(&self, request: ChatRequest) -> Result<ChatResponse, Error> {
        let resp = self
            .thinking(&request)?
            .send(
                &self.options,
                |thinking| self.request_json(&request, false, thinking),
                |body| Ok(self.post(&request)?.json(body)),
            )
            .await?;
        let api_resp: AnthropicMessagesResponse = resp.response.json().await?;
        Ok(parse_anthropic_response(api_resp))
    }

    async fn chat_stream(&self, request: ChatRequest) -> Result<ChatStream, Error> {
        let resp = self
            .thinking(&request)?
            .send(
                &self.options,
                |thinking| self.request_json(&request, true, thinking),
                |body| {
                    let post = self.post(&request)?;
                    Ok(post.header("Accept", "text/event-stream").json(body))
                },
            )
            .await?;
        let adjusted = resp.adjusted();
        let sse = parse_sse_stream(bytes_stream(resp.response));
        Ok(Sent::stream(adjusted, anthropic_sse_to_events(sse)))
    }

    fn thinking_options(&self) -> ThinkingOptions {
        self.thinks_at(&self.model).thinking_options()
    }

    async fn list_models(&self) -> Result<Vec<String>, Error> {
        let models_url = self.models_url();
        let mut models = Vec::new();
        let mut after_id: Option<String> = None;

        loop {
            let mut request = self.http.get(&models_url).query(&[("limit", "1000")]);
            if let Some(cursor) = &after_id {
                request = request.query(&[("after_id", cursor.as_str())]);
            }
            request = self.prepare(request, None, None)?;

            let response = send(request, &self.options).await?;
            let page: AnthropicModelsResponse = response.json().await?;

            let next_after_id = page
                .last_id
                .clone()
                .or_else(|| page.data.last().map(|m| m.id.trim().to_string()));

            models.extend(
                page.data
                    .into_iter()
                    .map(|m| m.id.trim().to_string())
                    .filter(|id| !id.is_empty()),
            );

            if !page.has_more {
                break;
            }
            let Some(next) = next_after_id.filter(|id| !id.is_empty()) else {
                break;
            };
            if after_id.as_deref() == Some(next.as_str()) {
                break;
            }
            after_id = Some(next);
        }

        Ok(models)
    }
}

// --- Wire types ---

#[derive(Debug, Serialize)]
pub(crate) struct AnthropicMessagesRequest {
    model: String,
    max_tokens: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    system: Option<Value>,
    messages: Vec<AnthropicMessage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tools: Option<Vec<Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_choice: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    top_p: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    top_k: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stop_sequences: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    thinking: Option<AnthropicThinkingConfig>,
    #[serde(skip_serializing_if = "Option::is_none")]
    output_config: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    service_tier: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream: Option<bool>,
}

pub(crate) mod claude;
mod codec;
mod stream;
#[cfg(test)]
mod tests;

use codec::*;
use stream::*;
