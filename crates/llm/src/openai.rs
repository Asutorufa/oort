use std::collections::{BTreeSet, VecDeque};

use futures_util::{Stream, StreamExt};
use reqwest::Client as HttpClient;
use reqwest::header::HeaderMap;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::Error;
use crate::client::{ChatStream, LlmClient};
use crate::error::extract_error_message_from_value;
use crate::gateway::{AiGatewayMode, Attach, GatewayState, GatewayTarget};
use crate::http::{apply_headers, bytes_stream, insert_header, normalize_base_url, send};
use crate::kimi_formula::KimiFormulaClient;
use crate::models::{ModelInfo, parse_model_list};
use crate::openai_responses::{merge_extra_body, parse_url_citation};
use crate::sse::parse_sse_stream;
use crate::types::{
    CacheTtl, ChatRequest, ChatResponse, Citation, ClientIdentity, ContentPart, DocumentSource,
    ImageSource, Message, PromptCacheConfig, ReasoningEffort, Role, ServerToolConfig, StopReason,
    StreamEvent, ThinkingConfig, ToolCall, ToolChoice, ToolDefinition, Usage, Vendor,
    apply_title_request, extract_domain, parse_tool_arguments, title_of,
};
use crate::vendor::{
    ProviderOptions, ServiceTier, effort_str, forces_thinking, is_minimax_flash, minimax_top_p,
    split_query, with_query,
};

pub const DEFAULT_OPENAI_BASE_URL: &str = "https://api.openai.com/v1";

/// HTTP client for the OpenAI Chat Completions API (and OpenAI-compatible endpoints).
#[derive(Debug, Clone)]
pub struct OpenAIClient {
    http: HttpClient,
    base_url: String,
    api_key: String,
    model: String,
    vendor: Vendor,
    extra_body: Option<Value>,
    extra_headers: HeaderMap,
    include_stream_usage: bool,
    options: ProviderOptions,
}

impl OpenAIClient {
    /// Creates a new OpenAI Chat Completions client pointing at `https://api.openai.com/v1`.
    pub fn new(api_key: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            http: HttpClient::new(),
            base_url: DEFAULT_OPENAI_BASE_URL.to_string(),
            api_key: api_key.into(),
            model: model.into(),
            vendor: Vendor::Openai,
            extra_body: None,
            extra_headers: HeaderMap::new(),
            include_stream_usage: true,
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

    pub fn with_http_client(mut self, http: HttpClient) -> Self {
        self.http = http;
        self
    }

    pub fn with_header(mut self, name: &str, value: &str) -> Result<Self, Error> {
        insert_header(&mut self.extra_headers, name, value)?;
        Ok(self)
    }

    /// Controls whether `stream_options: { "include_usage": true }` is sent on streaming requests.
    /// Defaults to `true`. Disable for OpenAI-compatible servers that reject `stream_options`.
    pub fn with_stream_usage(mut self, include: bool) -> Self {
        self.include_stream_usage = include;
        self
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

    pub fn base_url(&self) -> &str {
        normalize_base_url(&self.base_url, DEFAULT_OPENAI_BASE_URL)
    }

    fn endpoint(&self, path: impl FnOnce(&str) -> String) -> String {
        let (base, query) = split_query(self.base_url());
        with_query(path(base), query, self.options.api_version.as_deref())
    }

    fn chat_completions_url(&self) -> String {
        self.endpoint(|base| {
            if base.ends_with("/chat/completions") {
                base.to_string()
            } else if let Some(stripped) = base.strip_suffix("/completions") {
                format!("{stripped}/chat/completions")
            } else {
                format!("{base}/chat/completions")
            }
        })
    }

    fn completions_url(&self) -> String {
        self.endpoint(|base| {
            if let Some(stripped) = base.strip_suffix("/chat/completions") {
                format!("{stripped}/completions")
            } else if base.ends_with("/completions") {
                base.to_string()
            } else {
                format!("{base}/completions")
            }
        })
    }

    /// A POST with authentication and vendor headers.
    fn post(
        &self,
        url: String,
        identity: Option<&ClientIdentity>,
        cache_key: Option<&str>,
    ) -> Result<reqwest::RequestBuilder, Error> {
        let headers =
            self.options
                .headers(self.vendor, identity, cache_key, &self.extra_headers)?;
        let builder =
            self.options
                .authorize(self.http.post(url), self.vendor, &self.api_key, false);
        Ok(apply_headers(builder, &headers))
    }

    /// Kimi's Formula tools / Fibers API with this client's endpoint and key.
    pub fn kimi_formula(&self) -> KimiFormulaClient {
        KimiFormulaClient::new(&self.api_key)
            .with_base_url(self.base_url())
            .with_http_client(self.http.clone())
    }

    /// Sends a non-streaming request to the OpenAI Completions API (`POST /v1/completions`).
    pub async fn complete(&self, request: CompletionRequest) -> Result<ChatResponse, Error> {
        let body = self.build_completion_request_body(&request, false)?;

        let req_builder = self.post(self.completions_url(), None, None)?.json(&body);
        let resp = send(req_builder, &self.options).await?;
        let api_resp: OpenAITextCompletionResponse = resp.json().await?;
        parse_text_completion_response(api_resp)
    }

    /// Sends a streaming request to the OpenAI Completions API (`POST /v1/completions`).
    pub async fn complete_stream(&self, request: CompletionRequest) -> Result<ChatStream, Error> {
        let body = self.build_completion_request_body(&request, true)?;

        let req_builder = self
            .post(self.completions_url(), None, None)?
            .header("Accept", "text/event-stream")
            .json(&body);
        let resp = send(req_builder, &self.options).await?;
        let sse = parse_sse_stream(bytes_stream(resp));
        Ok(Box::pin(openai_completion_sse_to_events(sse)))
    }

    pub(crate) fn build_completion_request_body(
        &self,
        request: &CompletionRequest,
        stream: bool,
    ) -> Result<OpenAITextCompletionRequest, Error> {
        let model = request
            .model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| self.model.trim());
        if model.is_empty() {
            return Err(Error::InvalidConfig(
                "model name must not be empty".to_string(),
            ));
        }

        let stop = if request.stop_sequences.is_empty() {
            None
        } else {
            Some(request.stop_sequences.clone())
        };

        let stream_options = if stream && self.include_stream_usage {
            Some(OpenAIStreamOptions {
                include_usage: true,
            })
        } else {
            None
        };

        let (prompt_cache_key, prompt_cache_retention) =
            extract_openai_cache_fields(request.prompt_cache.as_ref());

        Ok(OpenAITextCompletionRequest {
            model: model.to_string(),
            prompt: request.prompt.clone(),
            suffix: request.suffix.clone(),
            max_tokens: request.max_tokens,
            temperature: request.temperature,
            top_p: request.top_p,
            stop,
            echo: request.echo,
            presence_penalty: request.presence_penalty,
            frequency_penalty: request.frequency_penalty,
            seed: request.seed,
            user: request.user.clone(),
            prompt_cache_key,
            prompt_cache_retention,
            stream: Some(stream),
            stream_options,
        })
    }

    pub(crate) fn build_request_body(
        &self,
        request: &ChatRequest,
        stream: bool,
    ) -> Result<OpenAIChatRequest, Error> {
        let model = request.resolve_model(&self.model)?.to_string();
        let (system, non_system) = request.split_system_messages();
        self.options
            .check_server_tools(self.vendor, request.server_tools.as_ref())?;
        let model = match &self.options.gateway {
            Some(gateway) if gateway.config.mode == AiGatewayMode::Compat => {
                let prefix = format!("{}/", gateway.config.slug(self.vendor)?);
                if model.starts_with(&prefix) {
                    model
                } else {
                    format!("{prefix}{model}")
                }
            }
            _ => model,
        };

        let mut messages = Vec::new();
        if let Some(sys) = system {
            messages.push(OpenAIMessage {
                role: "system".to_string(),
                content: Some(Value::String(sys)),
                tool_calls: None,
                tool_call_id: None,
                reasoning_content: None,
                reasoning_details: None,
                name: None,
            });
        }

        let last_user_idx = non_system.iter().rposition(|m| m.role == Role::User);
        for (idx, msg) in non_system.iter().enumerate() {
            // DeepSeek Chat Completions recommends sending `reasoning_content` only within the
            // active user turn's tool-call loop and omitting it from completed earlier turns.
            let include_reasoning =
                self.vendor != Vendor::Deepseek || last_user_idx.is_some_and(|u| idx > u);
            encode_openai_message(msg, include_reasoning, self.vendor, &mut messages);
        }

        let mut tool_list: Vec<Value> = request.tools.iter().map(encode_openai_tool).collect();
        let mut web_search_options: Option<Value> = None;
        let mut enable_search: Option<bool> = None;
        let mut search_options: Option<Value> = None;

        if let Some(st) = &request.server_tools {
            match self.vendor {
                Vendor::Openai | Vendor::OpencodeZen | Vendor::OpencodeGo | Vendor::CommandCode => {
                    if st.web_search_enabled() {
                        web_search_options = Some(json!({ "search_context_size": "medium" }));
                    }
                }
                Vendor::Deepseek => {
                    if st.web_search_enabled() {
                        tool_list.push(json!({ "type": "deepseek_web_search" }));
                    }
                    if st.url_context {
                        tool_list.push(json!({ "type": "deepseek_read_url" }));
                    }
                }
                Vendor::Openrouter => {
                    if st.web_search_enabled() {
                        tool_list.push(json!({ "type": "openrouter:web_search" }));
                    }
                    if st.url_context {
                        tool_list.push(json!({ "type": "openrouter:web_fetch" }));
                    }
                }
                Vendor::Qwen => {
                    if st.web_search_enabled() {
                        enable_search = Some(true);
                        search_options = Some(json!({
                            "enable_source": true,
                            "enable_citation": true
                        }));
                    }
                }
                Vendor::Zai => append_zai_server_tools(st, self.base_url(), &mut tool_list),
                Vendor::Kimi if st.web_search_enabled() && self.options.kimi_builtin_web_search => {
                    tool_list.push(json!({
                        "type": "builtin_function",
                        "function": { "name": KIMI_WEB_SEARCH }
                    }));
                }
                Vendor::CloudflareWorkersAi | Vendor::Xai if !st.is_empty() => {
                    tracing::warn!(
                        vendor = self.vendor.as_str(),
                        "server tools are not available on Chat Completions; ignored"
                    );
                }
                _ => {}
            }
        }

        let tools = if tool_list.is_empty() {
            None
        } else {
            Some(tool_list)
        };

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
                    Some(encode_openai_tool_choice(c))
                }
            })
        } else {
            None
        };

        let ChatThinking {
            reasoning_effort,
            thinking,
            reasoning_split,
        } = chat_thinking(self.vendor, &model, request.thinking.as_ref());
        // OpenAI-style reasoning models reject sampling parameters; GLM, MiniMax and Kimi do not.
        let keeps_sampling = matches!(self.vendor, Vendor::Zai | Vendor::Minimax | Vendor::Kimi);
        let sampling = keeps_sampling || reasoning_effort.is_none();
        let top_p = if self.vendor == Vendor::Minimax {
            minimax_top_p(request.top_p)
        } else {
            request.top_p.filter(|_| sampling)
        };
        let service_tier = self
            .options
            .service_tier
            .filter(|_| self.vendor == Vendor::Minimax && !is_minimax_flash(&model))
            .map(ServiceTier::as_str);

        let stop = if request.stop_sequences.is_empty() {
            None
        } else {
            Some(request.stop_sequences.clone())
        };

        let stream_options = if stream && self.include_stream_usage {
            Some(OpenAIStreamOptions {
                include_usage: true,
            })
        } else {
            None
        };

        let (prompt_cache_key, prompt_cache_retention) =
            extract_openai_cache_fields(request.prompt_cache.as_ref());

        Ok(OpenAIChatRequest {
            model,
            messages,
            tools,
            tool_choice,
            max_tokens: request.max_tokens,
            temperature: request.temperature.filter(|_| sampling),
            top_p,
            stop,
            reasoning_effort,
            thinking,
            reasoning_split,
            service_tier,
            web_search_options,
            enable_search,
            search_options,
            prompt_cache_key,
            prompt_cache_retention,
            stream: Some(stream),
            stream_options,
        })
    }

    pub(crate) fn build_request_json(
        &self,
        request: &ChatRequest,
        stream: bool,
    ) -> Result<Value, Error> {
        let body = self.build_request_body(request, stream)?;
        let mut val = serde_json::to_value(body)?;
        apply_title_request(self.vendor, request, &mut val);
        merge_extra_body(&mut val, self.extra_body.as_ref());
        merge_extra_body(&mut val, request.extra_body.as_ref());
        // Sorted keys whatever `serde_json` features the build unified (#120).
        crate::canonical::canonicalize(&mut val);
        Ok(val)
    }
}

impl GatewayTarget for OpenAIClient {}

impl Attach for OpenAIClient {
    fn attach(&mut self, gateway: GatewayState) -> Result<(), Error> {
        self.base_url = gateway
            .config
            .base_url(self.vendor, self.base_url(), false)?;
        self.options.gateway = Some(gateway);
        Ok(())
    }
}

impl LlmClient for OpenAIClient {
    async fn chat(&self, request: ChatRequest) -> Result<ChatResponse, Error> {
        let body = self.build_request_json(&request, false)?;
        let req_builder = self
            .post(
                self.chat_completions_url(),
                request.client_identity.as_ref(),
                cache_key(&request),
            )?
            .json(&body);

        let resp = send(req_builder, &self.options).await?;
        let api_resp: OpenAIChatResponse = resp.json().await?;
        parse_chat_response(api_resp)
    }

    async fn chat_stream(&self, request: ChatRequest) -> Result<ChatStream, Error> {
        let body = self.build_request_json(&request, true)?;
        let req_builder = self
            .post(
                self.chat_completions_url(),
                request.client_identity.as_ref(),
                cache_key(&request),
            )?
            .header("Accept", "text/event-stream")
            .json(&body);

        let resp = send(req_builder, &self.options).await?;
        let sse = parse_sse_stream(bytes_stream(resp));
        Ok(Box::pin(openai_sse_to_events(
            sse,
            self.vendor == Vendor::Minimax,
        )))
    }

    async fn list_models(&self) -> Result<Vec<String>, Error> {
        Ok(model_ids(self.list_model_info().await?))
    }

    async fn list_model_info(&self) -> Result<Vec<ModelInfo>, Error> {
        fetch_openai_models(
            &self.http,
            &self.base_url,
            &self.api_key,
            &self.extra_headers,
            self.vendor,
            &self.options,
        )
        .await
    }
}

/// The prompt cache routing key of a request, if any.
pub(crate) fn cache_key(request: &ChatRequest) -> Option<&str> {
    request
        .prompt_cache
        .as_ref()
        .filter(|c| c.enabled)
        .and_then(|c| c.key.as_deref())
}

pub(crate) fn model_ids(models: Vec<ModelInfo>) -> Vec<String> {
    models.into_iter().map(|m| m.id).collect()
}

pub(crate) fn openai_models_url(base_url: &str) -> String {
    let base = normalize_base_url(base_url, DEFAULT_OPENAI_BASE_URL);
    let (base, query) = split_query(base);
    let base = base
        .strip_suffix("/chat/completions")
        .or_else(|| base.strip_suffix("/completions"))
        .or_else(|| base.strip_suffix("/responses"))
        .or_else(|| base.strip_suffix("/models"))
        .unwrap_or(base);
    // Azure lists models beside the deployments, not under one.
    let base = base.split_once("/deployments/").map_or(base, |(b, _)| b);
    with_query(format!("{base}/models"), query, None)
}

pub(crate) fn openai_models_url_for_vendor(base_url: &str, vendor: Vendor) -> String {
    let url = openai_models_url(base_url);
    if vendor == Vendor::Zai
        && let Ok(mut parsed) = reqwest::Url::parse(&url)
        && let Some(host) = parsed.host_str()
    {
        let h = host.to_ascii_lowercase();
        let is_zai_host = h == "bigmodel.cn"
            || h.ends_with(".bigmodel.cn")
            || h == "z.ai"
            || h.ends_with(".z.ai");
        if is_zai_host && parsed.path() == "/api/v1/models" {
            parsed.set_path("/api/paas/v4/models");
            return parsed.into();
        }
    }
    url
}

pub(crate) async fn fetch_openai_models(
    http: &HttpClient,
    base_url: &str,
    api_key: &str,
    extra_headers: &HeaderMap,
    vendor: Vendor,
    options: &ProviderOptions,
) -> Result<Vec<ModelInfo>, Error> {
    let (url, query) = {
        let url = openai_models_url_for_vendor(base_url, vendor);
        let (path, query) = split_query(&url);
        (path.to_string(), query.map(str::to_string))
    };
    let url = with_query(url, query.as_deref(), options.api_version.as_deref());
    let headers = options.headers(vendor, None, None, extra_headers)?;
    let request = options.authorize(http.get(url), vendor, api_key, false);

    let response = send(apply_headers(request, &headers), options).await?;
    let body: Value = response.json().await?;
    Ok(parse_model_list(&body))
}

/// Request parameters for the OpenAI Completions API (`POST /v1/completions`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CompletionRequest {
    /// Optional model override; falls back to the client's configured model.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Prompt text to complete.
    pub prompt: String,
    /// Optional suffix for Fill-in-the-Middle (FIM) code/text completion.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suffix: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top_p: Option<f32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stop_sequences: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub echo: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub presence_penalty: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frequency_penalty: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seed: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt_cache: Option<PromptCacheConfig>,
}

impl CompletionRequest {
    pub fn new(prompt: impl Into<String>) -> Self {
        Self {
            prompt: prompt.into(),
            ..Default::default()
        }
    }

    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = Some(model.into());
        self
    }

    pub fn with_suffix(mut self, suffix: impl Into<String>) -> Self {
        self.suffix = Some(suffix.into());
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

    pub fn with_stop_sequences(mut self, stop_sequences: Vec<String>) -> Self {
        self.stop_sequences = stop_sequences;
        self
    }

    pub fn with_echo(mut self, echo: bool) -> Self {
        self.echo = Some(echo);
        self
    }

    pub fn with_seed(mut self, seed: i64) -> Self {
        self.seed = Some(seed);
        self
    }

    pub fn with_prompt_cache(mut self, prompt_cache: PromptCacheConfig) -> Self {
        self.prompt_cache = Some(prompt_cache);
        self
    }
}

// --- Wire types ---

#[derive(Debug, Serialize)]
pub(crate) struct OpenAITextCompletionRequest {
    model: String,
    prompt: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    suffix: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    top_p: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stop: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    echo: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    presence_penalty: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    frequency_penalty: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    seed: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    user: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    prompt_cache_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    prompt_cache_retention: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream_options: Option<OpenAIStreamOptions>,
}

#[derive(Debug, Deserialize)]
struct OpenAITextCompletionResponse {
    id: Option<String>,
    model: Option<String>,
    #[serde(default)]
    choices: Vec<OpenAITextCompletionChoice>,
    usage: Option<OpenAIUsage>,
}

#[derive(Debug, Deserialize)]
struct OpenAITextCompletionChoice {
    #[serde(default)]
    text: String,
    finish_reason: Option<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct OpenAIChatRequest {
    model: String,
    messages: Vec<OpenAIMessage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tools: Option<Vec<Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_choice: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    top_p: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stop: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_effort: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    thinking: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_split: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    service_tier: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    web_search_options: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    enable_search: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    search_options: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    prompt_cache_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    prompt_cache_retention: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream_options: Option<OpenAIStreamOptions>,
}

#[derive(Debug, Serialize)]
struct OpenAIStreamOptions {
    include_usage: bool,
}

#[derive(Debug, Serialize)]
struct OpenAIMessage {
    role: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    content: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_calls: Option<Vec<OpenAIToolCallWire>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_call_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_content: Option<String>,
    /// MiniMax's replay form of split reasoning.
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_details: Option<Value>,
    /// Sent on Kimi `$web_search` results.
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct OpenAIToolCallWire {
    id: String,
    r#type: String,
    function: OpenAIFunctionCallWire,
}

#[derive(Debug, Serialize, Deserialize)]
struct OpenAIFunctionCallWire {
    name: String,
    arguments: String,
}

#[derive(Debug, Deserialize)]
struct OpenAIChatResponse {
    id: Option<String>,
    model: Option<String>,
    #[serde(default)]
    choices: Vec<OpenAIChoice>,
    usage: Option<OpenAIUsage>,
    /// Z.ai / BigModel top-level web search results when `search_result: true`.
    #[serde(default)]
    web_search: Vec<Value>,
}

#[derive(Debug, Deserialize)]
struct OpenAIChoice {
    message: OpenAIResponseMessage,
    finish_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OpenAIResponseMessage {
    content: Option<String>,
    reasoning_content: Option<String>,
    reasoning: Option<String>,
    #[serde(default)]
    reasoning_details: Option<Value>,
    #[serde(default)]
    tool_calls: Vec<OpenAIToolCallWire>,
    #[serde(default)]
    annotations: Vec<Value>,
    title: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct OpenAIUsage {
    #[serde(default)]
    prompt_tokens: u64,
    #[serde(default)]
    completion_tokens: u64,
    total_tokens: Option<u64>,
    prompt_tokens_details: Option<OpenAIPromptTokensDetails>,
    completion_tokens_details: Option<OpenAICompletionTokensDetails>,
    /// DeepSeek's name for the cached part of `prompt_tokens`.
    prompt_cache_hit_tokens: Option<u64>,
    #[serde(alias = "server_side_tool_usage")]
    server_side_tool_usage_details: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct OpenAIPromptTokensDetails {
    cached_tokens: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct OpenAICompletionTokensDetails {
    reasoning_tokens: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct OpenAIStreamChunk {
    id: Option<String>,
    model: Option<String>,
    #[serde(default)]
    choices: Vec<OpenAIStreamChoice>,
    usage: Option<OpenAIUsage>,
}

#[derive(Debug, Deserialize)]
struct OpenAIStreamChoice {
    delta: OpenAIStreamDelta,
    finish_reason: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
struct OpenAIStreamDelta {
    content: Option<String>,
    reasoning_content: Option<String>,
    reasoning: Option<String>,
    thought: Option<String>,
    #[serde(default)]
    reasoning_details: Option<Value>,
    #[serde(default)]
    tool_calls: Vec<OpenAIStreamToolCallDelta>,
    #[serde(default)]
    annotations: Vec<Value>,
    title: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct OpenAIStreamToolCallDelta {
    #[serde(default)]
    index: usize,
    id: Option<String>,
    function: Option<OpenAIStreamFunctionDelta>,
}

#[derive(Debug, Deserialize)]
struct OpenAIStreamFunctionDelta {
    name: Option<String>,
    arguments: Option<String>,
}

// --- Encoding & Decoding helpers ---

const KIMI_WEB_SEARCH: &str = "$web_search";

/// The reasoning parameters of a Chat Completions body.
#[derive(Default)]
struct ChatThinking {
    reasoning_effort: Option<&'static str>,
    thinking: Option<Value>,
    reasoning_split: Option<bool>,
}

fn chat_thinking(vendor: Vendor, model: &str, config: Option<&ThinkingConfig>) -> ChatThinking {
    let mut out = ChatThinking::default();
    // MiniMax splits reasoning out by default, whether or not a thinking level was chosen.
    if vendor == Vendor::Minimax {
        let split = config.and_then(|t| t.split_reasoning).unwrap_or(true);
        out.reasoning_split = Some(split || is_minimax_flash(model));
    }
    let Some(t) = config else {
        return out;
    };
    let forced = forces_thinking(vendor, model);
    let enabled = t.enabled || forced;
    // A forced model asked not to think gets the least thinking it allows.
    let effort = if t.enabled {
        t.effort
    } else {
        forced.then_some(ReasoningEffort::Low)
    };
    let wire = effort.map(|e| effort_str(vendor, e));
    let kind = if enabled { "enabled" } else { "disabled" };
    match vendor {
        Vendor::Deepseek => out.thinking = Some(json!({ "type": kind })),
        Vendor::Zai => {
            let mut thinking = json!({ "type": kind });
            if let Some(preserve) = t.preserve_history {
                thinking["clear_thinking"] = Value::Bool(!preserve);
            }
            out.thinking = Some(thinking);
            out.reasoning_effort = wire.filter(|_| enabled);
        }
        Vendor::Kimi => {
            let mut thinking = json!({ "type": kind });
            if enabled && t.preserve_history == Some(true) {
                thinking["keep"] = Value::String("all".into());
            }
            out.thinking = Some(thinking);
        }
        Vendor::Minimax => {
            out.reasoning_effort = if enabled { wire } else { Some("none") };
        }
        _ => out.reasoning_effort = wire.filter(|_| t.enabled),
    }
    out
}

fn append_zai_server_tools(st: &ServerToolConfig, base_url: &str, out: &mut Vec<Value>) {
    if let Some(ws) = st.web_search.as_ref().filter(|w| w.enabled) {
        let mut search = serde_json::Map::new();
        let mut put = |key: &str, value: Option<Value>| {
            if let Some(v) = value {
                search.insert(key.to_string(), v);
            }
        };
        put("enable", Some(json!(true)));
        let default_engine = if crate::vendor::is_zai_cn_base_url(base_url) {
            "search_std"
        } else {
            "search-prime"
        };
        let engine = ws
            .search_engine
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(default_engine);
        put("search_engine", Some(json!(engine)));
        put("search_result", Some(json!(true)));
        put("count", ws.max_uses.map(|n| json!(n)));
        put(
            "search_domain_filter",
            ws.allowed_domains.first().map(|d| json!(d)),
        );
        put(
            "search_recency_filter",
            ws.recency.as_ref().map(|r| json!(r)),
        );
        put("search_prompt", ws.search_prompt.as_ref().map(|p| json!(p)));
        out.push(json!({ "type": "web_search", "web_search": search }));
    }
    if let Some(r) = &st.retrieval {
        let mut retrieval = json!({ "knowledge_id": r.knowledge_id });
        if let Some(template) = &r.prompt_template {
            retrieval["prompt_template"] = json!(template);
        }
        out.push(json!({ "type": "retrieval", "retrieval": retrieval }));
    }
}

/// Parse an entry from Z.ai / BigModel's top-level `web_search` response array.
fn parse_zai_web_search_citation(item: &Value) -> Option<Citation> {
    let url = item
        .get("link")
        .or_else(|| item.get("url"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let title = item
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let snippet = item
        .get("content")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    Some(Citation {
        domain: extract_domain(url),
        url: url.to_string(),
        title,
        snippet,
        raw_provider_payload: Some(item.clone()),
    })
}

pub(crate) fn extract_openai_cache_fields(
    cache: Option<&crate::types::PromptCacheConfig>,
) -> (Option<String>, Option<&'static str>) {
    let Some(cache) = cache.filter(|c| c.enabled) else {
        return (None, None);
    };
    let key = cache
        .key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let retention = match cache.ttl {
        Some(CacheTtl::TwentyFourHours) => Some("24h"),
        _ => None,
    };
    (key, retention)
}

fn encode_openai_tool(tool: &ToolDefinition) -> Value {
    json!({
        "type": "function",
        "function": {
            "name": tool.name,
            "description": tool.description,
            "parameters": tool.parameters,
        }
    })
}

fn encode_openai_tool_choice(choice: &ToolChoice) -> Value {
    match choice {
        ToolChoice::Auto => Value::String("auto".to_string()),
        ToolChoice::None => Value::String("none".to_string()),
        ToolChoice::Required => Value::String("required".to_string()),
        ToolChoice::Tool { name } => json!({
            "type": "function",
            "function": { "name": name }
        }),
    }
}

fn encode_openai_message(
    msg: &Message,
    include_reasoning: bool,
    vendor: Vendor,
    out: &mut Vec<OpenAIMessage>,
) {
    match msg.role {
        Role::System => {
            let text = msg.text();
            if !text.is_empty() {
                out.push(OpenAIMessage {
                    role: "system".to_string(),
                    content: Some(Value::String(text)),
                    tool_calls: None,
                    tool_call_id: None,
                    reasoning_content: None,
                    reasoning_details: None,
                    name: None,
                });
            }
        }
        Role::User => {
            let has_multimodal = msg
                .content
                .iter()
                .any(|p| matches!(p, ContentPart::Image { .. } | ContentPart::Document { .. }));
            if !has_multimodal {
                out.push(OpenAIMessage {
                    role: "user".to_string(),
                    content: Some(Value::String(msg.text())),
                    tool_calls: None,
                    tool_call_id: None,
                    reasoning_content: None,
                    reasoning_details: None,
                    name: None,
                });
            } else {
                let mut parts = Vec::new();
                for part in &msg.content {
                    match part {
                        ContentPart::Text { text, .. } => {
                            parts.push(json!({ "type": "text", "text": text }));
                        }
                        ContentPart::Image { source } => {
                            let url = match source {
                                ImageSource::Url { url } => url.clone(),
                                ImageSource::Base64 { media_type, data } => {
                                    format!("data:{media_type};base64,{data}")
                                }
                                ImageSource::Attachment { .. } => continue,
                            };
                            parts.push(json!({
                                "type": "image_url",
                                "image_url": { "url": url, "detail": "auto" }
                            }));
                        }
                        ContentPart::Document { source, filename } => {
                            let file_obj = match source {
                                DocumentSource::Base64 { media_type, data } => {
                                    let name = filename.clone().unwrap_or_else(|| {
                                        if media_type == "application/pdf" {
                                            "document.pdf".to_string()
                                        } else {
                                            "document".to_string()
                                        }
                                    });
                                    json!({
                                        "filename": name,
                                        "file_data": format!("data:{media_type};base64,{data}")
                                    })
                                }
                                DocumentSource::FileId { file_id, .. } => {
                                    json!({ "file_id": file_id })
                                }
                                DocumentSource::Url { url, .. } => {
                                    let mut obj = serde_json::Map::new();
                                    if let Some(name) = filename {
                                        obj.insert(
                                            "filename".to_string(),
                                            Value::String(name.clone()),
                                        );
                                    }
                                    obj.insert("file_data".to_string(), Value::String(url.clone()));
                                    Value::Object(obj)
                                }
                            };
                            parts.push(json!({
                                "type": "file",
                                "file": file_obj
                            }));
                        }
                        _ => {}
                    }
                }
                out.push(OpenAIMessage {
                    role: "user".to_string(),
                    content: Some(Value::Array(parts)),
                    tool_calls: None,
                    tool_call_id: None,
                    reasoning_content: None,
                    reasoning_details: None,
                    name: None,
                });
            }
        }
        Role::Assistant => {
            let mut text = String::new();
            let mut thinking = String::new();
            let mut has_thinking = false;
            let mut tool_calls = Vec::new();

            for part in &msg.content {
                match part {
                    ContentPart::Text { text: t, .. } => text.push_str(t),
                    ContentPart::Thinking { thinking: t, .. } if include_reasoning => {
                        has_thinking = true;
                        thinking.push_str(t)
                    }
                    ContentPart::ToolCall(call) => {
                        tool_calls.push(OpenAIToolCallWire {
                            id: call.id.clone(),
                            r#type: if vendor == Vendor::Kimi && call.name == KIMI_WEB_SEARCH {
                                "builtin_function".to_string()
                            } else {
                                "function".to_string()
                            },
                            function: OpenAIFunctionCallWire {
                                name: call.name.clone(),
                                arguments: call.arguments_json_string(),
                            },
                        });
                    }
                    _ => {}
                }
            }

            let content = if text.is_empty() && !tool_calls.is_empty() {
                None
            } else {
                Some(Value::String(text))
            };

            // Kimi rejects a tool-call turn whose reasoning field is missing, even when empty.
            let send_empty = vendor == Vendor::Kimi && has_thinking;
            let reasoning = Some(thinking).filter(|t| !t.is_empty() || send_empty);
            let (reasoning_content, reasoning_details) = match (vendor, reasoning) {
                (Vendor::Minimax, Some(text)) => (
                    None,
                    Some(json!([{ "type": "reasoning.text", "text": text }])),
                ),
                (_, reasoning) => (reasoning, None),
            };

            out.push(OpenAIMessage {
                role: "assistant".to_string(),
                content,
                tool_calls: if tool_calls.is_empty() {
                    None
                } else {
                    Some(tool_calls)
                },
                tool_call_id: None,
                reasoning_content,
                reasoning_details,
                name: None,
            });
        }
        Role::Tool => {
            for part in &msg.content {
                if let ContentPart::ToolResult(result) = part {
                    out.push(OpenAIMessage {
                        role: "tool".to_string(),
                        content: Some(Value::String(result.content.clone())),
                        tool_calls: None,
                        tool_call_id: Some(result.tool_call_id.clone()),
                        reasoning_content: None,
                        reasoning_details: None,
                        name: result
                            .name
                            .clone()
                            .filter(|n| vendor == Vendor::Kimi && n == KIMI_WEB_SEARCH),
                    });
                }
            }
        }
    }
}

fn map_openai_finish_reason(reason: &str) -> StopReason {
    match reason {
        "stop" => StopReason::EndTurn,
        "length" => StopReason::MaxTokens,
        "tool_calls" | "function_call" => StopReason::ToolUse,
        "content_filter" => StopReason::ContentFilter,
        other => StopReason::Other(other.to_string()),
    }
}

fn map_openai_usage(u: OpenAIUsage) -> Usage {
    Usage {
        input_tokens: u.prompt_tokens,
        output_tokens: u.completion_tokens,
        total_tokens: u.total_tokens,
        reasoning_tokens: u.completion_tokens_details.and_then(|d| d.reasoning_tokens),
        cache_read_tokens: u
            .prompt_tokens_details
            .and_then(|d| d.cached_tokens)
            .or(u.prompt_cache_hit_tokens),
        cache_creation_tokens: None,
        server_side_tool_usage: u.server_side_tool_usage_details,
    }
}

/// Text of MiniMax `reasoning_details`.
fn reasoning_details_text(details: Option<&Value>) -> String {
    details
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|d| d.get("text").and_then(Value::as_str))
        .collect()
}

fn parse_chat_response(resp: OpenAIChatResponse) -> Result<ChatResponse, Error> {
    let Some(choice) = resp.choices.into_iter().next() else {
        return Err(Error::api("OpenAI response contained no choices"));
    };

    let mut tool_calls = Vec::with_capacity(choice.message.tool_calls.len());
    for tc in choice.message.tool_calls {
        let arguments = parse_tool_arguments(&tc.function.arguments)?;
        tool_calls.push(ToolCall {
            id: tc.id,
            name: tc.function.name,
            arguments,
            signature: None,
        });
    }

    let thinking = choice
        .message
        .reasoning_content
        .or(choice.message.reasoning)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            Some(reasoning_details_text(
                choice.message.reasoning_details.as_ref(),
            ))
            .filter(|s| !s.is_empty())
        });

    let stop_reason = choice
        .finish_reason
        .as_deref()
        .map(map_openai_finish_reason);

    let mut citations: Vec<Citation> = Vec::new();
    for ann in &choice.message.annotations {
        if let Some(c) = parse_url_citation(ann)
            && !citations.iter().any(|x| x.url == c.url)
        {
            citations.push(c);
        }
    }
    for item in &resp.web_search {
        if let Some(c) = parse_zai_web_search_citation(item)
            && !citations.iter().any(|x| x.url == c.url)
        {
            citations.push(c);
        }
    }

    let title = title_of(choice.message.title.as_ref());

    Ok(ChatResponse {
        id: resp.id,
        model: resp.model,
        title,
        content: choice.message.content.unwrap_or_default(),
        thinking,
        thinking_signature: None,
        tool_calls,
        server_tool_blocks: Vec::new(),
        citations,
        stop_reason,
        usage: resp.usage.map(map_openai_usage),
    })
}

struct OpenAIStreamState<S> {
    sse: S,
    queue: VecDeque<Result<StreamEvent, Error>>,
    started: bool,
    open_tool_calls: BTreeSet<usize>,
    finish_reason: Option<StopReason>,
    done: bool,
    /// Read MiniMax `reasoning_details`, which may repeat the text so far.
    split_reasoning: bool,
    reasoning_seen: String,
}

fn openai_sse_to_events<S>(
    sse: S,
    split_reasoning: bool,
) -> impl Stream<Item = Result<StreamEvent, Error>> + Send + 'static
where
    S: Stream<Item = Result<crate::sse::SseEvent, Error>> + Send + Unpin + 'static,
{
    let state = OpenAIStreamState {
        sse,
        queue: VecDeque::new(),
        started: false,
        open_tool_calls: BTreeSet::new(),
        finish_reason: None,
        done: false,
        split_reasoning,
        reasoning_seen: String::new(),
    };

    futures_util::stream::unfold(state, |mut st| async move {
        loop {
            if let Some(item) = st.queue.pop_front() {
                return Some((item, st));
            }
            if st.done {
                return None;
            }

            match st.sse.next().await {
                Some(Ok(event)) => {
                    let data = event.data.trim();
                    if data.is_empty() {
                        continue;
                    }
                    if data == "[DONE]" {
                        flush_openai_end(&mut st);
                        continue;
                    }

                    // Check for in-stream error object before decoding chunk
                    let raw: Value = match serde_json::from_str(data) {
                        Ok(v) => v,
                        Err(e) => {
                            st.done = true;
                            return Some((Err(Error::Serialization(e)), st));
                        }
                    };

                    if raw.get("error").is_some() {
                        let msg = extract_error_message_from_value(&raw)
                            .unwrap_or_else(|| "OpenAI stream error".to_string());
                        st.done = true;
                        return Some((Err(Error::api(msg)), st));
                    }

                    // Extract Qwen `search_info.search_results` citations if present on chunk
                    if let Some(results) = raw
                        .pointer("/search_info/search_results")
                        .and_then(Value::as_array)
                    {
                        for item in results {
                            if let Some(url) = item.get("url").and_then(Value::as_str)
                                && !url.trim().is_empty()
                            {
                                let title = item
                                    .get("title")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_string();
                                st.queue.push_back(Ok(StreamEvent::Citation(Citation {
                                    domain: extract_domain(url),
                                    url: url.to_string(),
                                    title,
                                    snippet: None,
                                    raw_provider_payload: Some(item.clone()),
                                })));
                            }
                        }
                    }

                    // Extract Z.ai / BigModel top-level `web_search` citations if present on chunk
                    if let Some(results) = raw.get("web_search").and_then(Value::as_array) {
                        for item in results {
                            if let Some(citation) = parse_zai_web_search_citation(item) {
                                st.queue.push_back(Ok(StreamEvent::Citation(citation)));
                            }
                        }
                    }

                    let chunk: OpenAIStreamChunk = match serde_json::from_value(raw) {
                        Ok(c) => c,
                        Err(e) => {
                            st.done = true;
                            return Some((Err(Error::Serialization(e)), st));
                        }
                    };

                    if !st.started && (chunk.id.is_some() || chunk.model.is_some()) {
                        st.started = true;
                        st.queue.push_back(Ok(StreamEvent::MessageStart {
                            id: chunk.id,
                            model: chunk.model,
                        }));
                    }

                    if let Some(choice) = chunk.choices.into_iter().next() {
                        // Some gateways send an empty `reasoning_content` beside the
                        // field that carries the text, so take the first non-empty one.
                        if let Some(thinking) = [
                            choice.delta.reasoning_content,
                            choice.delta.reasoning,
                            choice.delta.thought,
                        ]
                        .into_iter()
                        .flatten()
                        .find(|t| !t.is_empty())
                        {
                            st.queue.push_back(Ok(StreamEvent::ThinkingDelta(thinking)));
                        } else if st.split_reasoning {
                            let text =
                                reasoning_details_text(choice.delta.reasoning_details.as_ref());
                            let delta = match text.strip_prefix(&st.reasoning_seen) {
                                Some(rest) if !st.reasoning_seen.is_empty() => rest.to_string(),
                                _ => text,
                            };
                            if !delta.is_empty() {
                                st.reasoning_seen.push_str(&delta);
                                st.queue.push_back(Ok(StreamEvent::ThinkingDelta(delta)));
                            }
                        }

                        if let Some(content) = choice.delta.content
                            && !content.is_empty()
                        {
                            st.queue.push_back(Ok(StreamEvent::TextDelta(content)));
                        }

                        for tc in choice.delta.tool_calls {
                            let idx = tc.index;
                            if st.open_tool_calls.insert(idx) {
                                let name = tc
                                    .function
                                    .as_ref()
                                    .and_then(|f| f.name.clone())
                                    .unwrap_or_default();
                                st.queue.push_back(Ok(StreamEvent::ToolCallStart {
                                    index: idx,
                                    id: tc.id.unwrap_or_default(),
                                    name,
                                }));
                            }
                            if let Some(args) = tc.function.and_then(|f| f.arguments)
                                && !args.is_empty()
                            {
                                st.queue.push_back(Ok(StreamEvent::ToolCallDelta {
                                    index: idx,
                                    arguments_delta: args,
                                }));
                            }
                        }

                        if let Some(title) = title_of(choice.delta.title.as_ref()) {
                            st.queue.push_back(Ok(StreamEvent::Title(title)));
                        }

                        for ann in &choice.delta.annotations {
                            if let Some(c) = parse_url_citation(ann) {
                                st.queue.push_back(Ok(StreamEvent::Citation(c)));
                            }
                        }

                        if let Some(reason) = choice.finish_reason {
                            st.finish_reason = Some(map_openai_finish_reason(&reason));
                        }
                    }

                    if let Some(usage) = chunk.usage {
                        st.queue
                            .push_back(Ok(StreamEvent::Usage(map_openai_usage(usage))));
                    }
                }
                Some(Err(err)) => {
                    st.done = true;
                    return Some((Err(err), st));
                }
                None => {
                    flush_openai_end(&mut st);
                }
            }
        }
    })
}

fn flush_openai_end<S>(st: &mut OpenAIStreamState<S>) {
    st.done = true;
    let open = std::mem::take(&mut st.open_tool_calls);
    for idx in open {
        st.queue
            .push_back(Ok(StreamEvent::ToolCallEnd { index: idx }));
    }
    st.queue.push_back(Ok(StreamEvent::Done {
        stop_reason: st.finish_reason.take(),
    }));
}

fn parse_text_completion_response(
    resp: OpenAITextCompletionResponse,
) -> Result<ChatResponse, Error> {
    let Some(choice) = resp.choices.into_iter().next() else {
        return Err(Error::api(
            "OpenAI completions response contained no choices",
        ));
    };

    Ok(ChatResponse {
        id: resp.id,
        model: resp.model,
        content: choice.text,
        title: None,
        thinking: None,
        thinking_signature: None,
        tool_calls: Vec::new(),
        server_tool_blocks: Vec::new(),
        citations: Vec::new(),
        stop_reason: choice
            .finish_reason
            .as_deref()
            .map(map_openai_finish_reason),
        usage: resp.usage.map(map_openai_usage),
    })
}

struct OpenAICompletionStreamState<S> {
    sse: S,
    queue: VecDeque<Result<StreamEvent, Error>>,
    started: bool,
    finish_reason: Option<StopReason>,
    done: bool,
}

fn openai_completion_sse_to_events<S>(
    sse: S,
) -> impl Stream<Item = Result<StreamEvent, Error>> + Send + 'static
where
    S: Stream<Item = Result<crate::sse::SseEvent, Error>> + Send + Unpin + 'static,
{
    let state = OpenAICompletionStreamState {
        sse,
        queue: VecDeque::new(),
        started: false,
        finish_reason: None,
        done: false,
    };

    futures_util::stream::unfold(state, |mut st| async move {
        loop {
            if let Some(item) = st.queue.pop_front() {
                return Some((item, st));
            }
            if st.done {
                return None;
            }

            match st.sse.next().await {
                Some(Ok(event)) => {
                    let data = event.data.trim();
                    if data.is_empty() {
                        continue;
                    }
                    if data == "[DONE]" {
                        st.done = true;
                        st.queue.push_back(Ok(StreamEvent::Done {
                            stop_reason: st.finish_reason.take(),
                        }));
                        continue;
                    }

                    let raw: Value = match serde_json::from_str(data) {
                        Ok(v) => v,
                        Err(e) => {
                            st.done = true;
                            return Some((Err(Error::Serialization(e)), st));
                        }
                    };

                    if raw.get("error").is_some() {
                        let msg = extract_error_message_from_value(&raw)
                            .unwrap_or_else(|| "OpenAI completion stream error".to_string());
                        st.done = true;
                        return Some((Err(Error::api(msg)), st));
                    }

                    let chunk: OpenAITextCompletionResponse = match serde_json::from_value(raw) {
                        Ok(c) => c,
                        Err(e) => {
                            st.done = true;
                            return Some((Err(Error::Serialization(e)), st));
                        }
                    };

                    if !st.started && (chunk.id.is_some() || chunk.model.is_some()) {
                        st.started = true;
                        st.queue.push_back(Ok(StreamEvent::MessageStart {
                            id: chunk.id,
                            model: chunk.model,
                        }));
                    }

                    if let Some(choice) = chunk.choices.into_iter().next() {
                        if !choice.text.is_empty() {
                            st.queue.push_back(Ok(StreamEvent::TextDelta(choice.text)));
                        }

                        if let Some(reason) = choice.finish_reason {
                            st.finish_reason = Some(map_openai_finish_reason(&reason));
                        }
                    }

                    if let Some(usage) = chunk.usage {
                        st.queue
                            .push_back(Ok(StreamEvent::Usage(map_openai_usage(usage))));
                    }
                }
                Some(Err(err)) => {
                    st.done = true;
                    return Some((Err(err), st));
                }
                None => {
                    st.done = true;
                    st.queue.push_back(Ok(StreamEvent::Done {
                        stop_reason: st.finish_reason.take(),
                    }));
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::collect_stream;
    use mockito::Server;

    #[test]
    fn test_urls_normalization() {
        let client = OpenAIClient::new("k", "gpt-4o");
        assert_eq!(
            client.chat_completions_url(),
            "https://api.openai.com/v1/chat/completions"
        );
        assert_eq!(
            openai_models_url("https://api.openai.com/v1/"),
            "https://api.openai.com/v1/models"
        );
        assert_eq!(
            openai_models_url("https://example.com/v1/chat/completions"),
            "https://example.com/v1/models"
        );
    }

    #[tokio::test]
    async fn test_openai_chat_with_tools_and_thinking() {
        let mut server = Server::new_async().await;
        let mock = server
            .mock("POST", "/chat/completions")
            .match_header("authorization", "Bearer sk-test")
            .match_header("x-custom", "yes")
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body(
                r#"{
                    "id": "chatcmpl-1",
                    "model": "gpt-4o",
                    "choices": [{
                        "index": 0,
                        "message": {
                            "role": "assistant",
                            "content": null,
                            "reasoning_content": "Need weather data",
                            "tool_calls": [{
                                "id": "call_abc",
                                "type": "function",
                                "function": {
                                    "name": "get_weather",
                                    "arguments": "{\"city\":\"Tokyo\"}"
                                }
                            }]
                        },
                        "finish_reason": "tool_calls"
                    }],
                    "usage": {
                        "prompt_tokens": 25,
                        "completion_tokens": 15,
                        "total_tokens": 40,
                        "prompt_tokens_details": { "cached_tokens": 5 },
                        "completion_tokens_details": { "reasoning_tokens": 8 }
                    }
                }"#,
            )
            .create_async()
            .await;

        let client = OpenAIClient::new("sk-test", "gpt-4o")
            .with_base_url(server.url())
            .with_header("x-custom", "yes")
            .unwrap();

        let req = ChatRequest::new(vec![Message::user("Weather in Tokyo?")])
            .with_system("You are a weather assistant.")
            .with_tools(vec![ToolDefinition::new(
                "get_weather",
                "Get weather by city",
                json!({"type": "object", "properties": {"city": {"type": "string"}}}),
            )])
            .with_tool_choice(ToolChoice::Auto)
            .with_thinking(crate::ThinkingConfig::with_effort(ReasoningEffort::Medium));

        let resp = client.chat(req).await.unwrap();
        mock.assert_async().await;

        assert_eq!(resp.id.as_deref(), Some("chatcmpl-1"));
        assert_eq!(resp.model.as_deref(), Some("gpt-4o"));
        assert_eq!(resp.content, "");
        assert_eq!(resp.thinking.as_deref(), Some("Need weather data"));
        assert_eq!(resp.stop_reason, Some(StopReason::ToolUse));
        assert_eq!(resp.tool_calls.len(), 1);
        assert_eq!(resp.tool_calls[0].id, "call_abc");
        assert_eq!(resp.tool_calls[0].name, "get_weather");
        assert_eq!(resp.tool_calls[0].arguments, json!({"city": "Tokyo"}));

        let usage = resp.usage.unwrap();
        assert_eq!(usage.input_tokens, 25);
        assert_eq!(usage.output_tokens, 15);
        assert_eq!(usage.total_tokens, Some(40));
        assert_eq!(usage.cache_read_tokens, Some(5));
        assert_eq!(usage.reasoning_tokens, Some(8));
    }

    #[tokio::test]
    async fn test_openai_stream_text_thinking_and_tool_calls() {
        let mut server = Server::new_async().await;
        let sse_body = concat!(
            "data: {\"id\":\"chatcmpl-s1\",\"model\":\"o3-mini\",\"choices\":[{\"delta\":{\"reasoning_content\":\"Think \"}}]}\n\n",
            "data: {\"id\":\"chatcmpl-s1\",\"model\":\"o3-mini\",\"choices\":[{\"delta\":{\"reasoning_content\":\"more\"}}]}\n\n",
            "data: {\"id\":\"chatcmpl-s1\",\"model\":\"o3-mini\",\"choices\":[{\"delta\":{\"content\":\"Checking\"}}]}\n\n",
            "data: {\"id\":\"chatcmpl-s1\",\"model\":\"o3-mini\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"search\",\"arguments\":\"{\\\"q\\\":\"}}]}}]}\n\n",
            "data: {\"id\":\"chatcmpl-s1\",\"model\":\"o3-mini\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"rust\\\"}\"}}]}}]}\n\n",
            "data: {\"id\":\"chatcmpl-s1\",\"model\":\"o3-mini\",\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: {\"id\":\"chatcmpl-s1\",\"model\":\"o3-mini\",\"choices\":[],\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":18,\"total_tokens\":30}}\n\n",
            "data: [DONE]\n\n"
        );

        let mock = server
            .mock("POST", "/chat/completions")
            .match_header("accept", "text/event-stream")
            .with_status(200)
            .with_header("content-type", "text/event-stream")
            .with_body(sse_body)
            .create_async()
            .await;

        let client = OpenAIClient::new("sk-test", "o3-mini").with_base_url(server.url());
        let stream = client
            .chat_stream(ChatRequest::new(vec![Message::user("Search rust")]))
            .await
            .unwrap();
        let resp = collect_stream(stream).await.unwrap();
        mock.assert_async().await;

        assert_eq!(resp.id.as_deref(), Some("chatcmpl-s1"));
        assert_eq!(resp.thinking.as_deref(), Some("Think more"));
        assert_eq!(resp.content, "Checking");
        assert_eq!(resp.tool_calls.len(), 1);
        assert_eq!(resp.tool_calls[0].id, "call_1");
        assert_eq!(resp.tool_calls[0].name, "search");
        assert_eq!(resp.tool_calls[0].arguments, json!({"q": "rust"}));
        assert_eq!(resp.stop_reason, Some(StopReason::ToolUse));
        assert_eq!(resp.usage.unwrap().total_tokens, Some(30));
    }

    #[tokio::test]
    async fn test_openai_http_error_and_list_models() {
        let mut server = Server::new_async().await;
        let err_mock = server
            .mock("POST", "/chat/completions")
            .with_status(401)
            .with_header("content-type", "application/json")
            .with_body(
                r#"{"error":{"message":"Incorrect API key","type":"invalid_request_error"}}"#,
            )
            .create_async()
            .await;

        let models_mock = server
            .mock("GET", "/models")
            .match_header("authorization", "Bearer sk-bad")
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body(r#"{"data":[{"id":"gpt-4o"},{"id":"o3-mini"}]}"#)
            .create_async()
            .await;

        let client = OpenAIClient::new("sk-bad", "gpt-4o").with_base_url(server.url());
        let err = client
            .chat(ChatRequest::new(vec![Message::user("hi")]))
            .await
            .unwrap_err();
        assert_eq!(err.status_code(), Some(401));
        assert!(err.to_string().contains("Incorrect API key"));
        err_mock.assert_async().await;

        let models = client.list_models().await.unwrap();
        assert_eq!(models, vec!["gpt-4o", "o3-mini"]);
        models_mock.assert_async().await;
    }

    #[test]
    fn test_openai_multimodal_and_tool_result_encoding() {
        let client = OpenAIClient::new("k", "gpt-4o");
        let req = ChatRequest::new(vec![
            Message::user_parts(vec![
                ContentPart::text("Describe this image"),
                ContentPart::image_base64("image/png", "AAAA"),
            ]),
            Message::assistant_parts(vec![ContentPart::ToolCall(ToolCall::new(
                "call_1",
                "inspect",
                json!({"x": 1}),
            ))]),
            Message::tool_result("call_1", Some("inspect"), "ok", false),
        ]);

        let body = serde_json::to_value(client.build_request_body(&req, false).unwrap()).unwrap();
        assert_eq!(
            body["messages"][0]["content"][1]["image_url"]["url"],
            "data:image/png;base64,AAAA"
        );
        assert_eq!(
            body["messages"][1]["tool_calls"][0]["function"]["name"],
            "inspect"
        );
        assert_eq!(body["messages"][2]["role"], "tool");
        assert_eq!(body["messages"][2]["tool_call_id"], "call_1");
    }

    #[tokio::test]
    async fn test_openai_legacy_completion_and_fim_suffix() {
        let mut server = Server::new_async().await;
        let mock = server
            .mock("POST", "/completions")
            .match_header("authorization", "Bearer sk-cmpl")
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body(
                r#"{
                    "id": "cmpl-1",
                    "object": "text_completion",
                    "model": "gpt-3.5-turbo-instruct",
                    "choices": [{
                        "text": "    println!(\"hello\");\n",
                        "index": 0,
                        "finish_reason": "stop"
                    }],
                    "usage": {
                        "prompt_tokens": 10,
                        "completion_tokens": 6,
                        "total_tokens": 16,
                        "prompt_tokens_details": { "cached_tokens": 4 }
                    }
                }"#,
            )
            .create_async()
            .await;

        let client =
            OpenAIClient::new("sk-cmpl", "gpt-3.5-turbo-instruct").with_base_url(server.url());
        let req = CompletionRequest::new("fn main() {\n")
            .with_suffix("}\n")
            .with_max_tokens(64)
            .with_temperature(0.0)
            .with_stop_sequences(vec!["}".to_string()])
            .with_seed(42);

        let resp = client.complete(req).await.unwrap();
        mock.assert_async().await;

        assert_eq!(resp.id.as_deref(), Some("cmpl-1"));
        assert_eq!(resp.model.as_deref(), Some("gpt-3.5-turbo-instruct"));
        assert_eq!(resp.content, "    println!(\"hello\");\n");
        assert_eq!(resp.stop_reason, Some(StopReason::EndTurn));
        let usage = resp.usage.unwrap();
        assert_eq!(usage.input_tokens, 10);
        assert_eq!(usage.output_tokens, 6);
        assert_eq!(usage.cache_read_tokens, Some(4));
    }

    #[tokio::test]
    async fn test_openai_legacy_completion_stream_and_error() {
        let mut server = Server::new_async().await;
        let sse_body = concat!(
            "data: {\"id\":\"cmpl-s1\",\"model\":\"gpt-3.5-turbo-instruct\",\"choices\":[{\"text\":\"Hello\",\"finish_reason\":null}]}\n\n",
            "data: {\"id\":\"cmpl-s1\",\"model\":\"gpt-3.5-turbo-instruct\",\"choices\":[{\"text\":\" world!\",\"finish_reason\":\"length\"}]}\n\n",
            "data: {\"id\":\"cmpl-s1\",\"model\":\"gpt-3.5-turbo-instruct\",\"choices\":[],\"usage\":{\"prompt_tokens\":5,\"completion_tokens\":2,\"total_tokens\":7}}\n\n",
            "data: [DONE]\n\n"
        );

        let mock = server
            .mock("POST", "/completions")
            .match_header("accept", "text/event-stream")
            .with_status(200)
            .with_header("content-type", "text/event-stream")
            .with_body(sse_body)
            .create_async()
            .await;

        let client =
            OpenAIClient::new("sk-cmpl", "gpt-3.5-turbo-instruct").with_base_url(server.url());
        let stream = client
            .complete_stream(CompletionRequest::new("Say hello"))
            .await
            .unwrap();
        let resp = collect_stream(stream).await.unwrap();
        mock.assert_async().await;

        assert_eq!(resp.id.as_deref(), Some("cmpl-s1"));
        assert_eq!(resp.content, "Hello world!");
        assert_eq!(resp.stop_reason, Some(StopReason::MaxTokens));
        assert_eq!(resp.usage.unwrap().total_tokens, Some(7));

        // Verify URL normalization when base_url already has /chat/completions
        let chat_url_client =
            OpenAIClient::new("k", "m").with_base_url("https://example.com/v1/chat/completions");
        assert_eq!(
            chat_url_client.completions_url(),
            "https://example.com/v1/completions"
        );
        assert_eq!(
            openai_models_url("https://example.com/v1/completions"),
            "https://example.com/v1/models"
        );
    }
}
