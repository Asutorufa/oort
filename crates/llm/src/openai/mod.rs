use std::collections::BTreeSet;

use reqwest::Client as HttpClient;
use reqwest::header::HeaderMap;
use serde_json::{Value, json};

use crate::Error;
use crate::client::{ChatStream, LlmClient};
use crate::error::extract_error_message_from_value;
use crate::gateway::{AiGatewayMode, Attach, GatewayState, GatewayTarget};
use crate::http::{apply_headers, bytes_stream, insert_header, normalize_base_url, send};
use crate::kimi_formula::KimiFormulaClient;
use crate::models::{ModelInfo, WireProtocol, parse_model_list};
use crate::openai_responses::{merge_extra_body, parse_url_citation};
use crate::sse::parse_sse_stream;
use crate::thinking::{Choice, Endpoint, Plan, Sent, ThinkingOptions};
use crate::types::{
    CacheTtl, ChatRequest, ChatResponse, Citation, ClientIdentity, ContentPart, DocumentSource,
    ImageSource, Message, PromptCacheConfig, Role, ServerToolConfig, StopReason, StreamEvent,
    ThinkingConfig, ToolCall, ToolChoice, ToolDefinition, Usage, Vendor, apply_title_request,
    extract_domain, parse_tool_arguments, title_of,
};
use crate::vendor::{
    ProviderOptions, ServiceTier, is_minimax_flash, minimax_top_p, split_query, with_query,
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

    fn post_chat(&self, request: &ChatRequest) -> Result<reqwest::RequestBuilder, Error> {
        self.post(
            self.chat_completions_url(),
            request.client_identity.as_ref(),
            cache_key(request),
        )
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

    fn thinks_at<'a>(&'a self, model: &'a str) -> Endpoint<'a> {
        Endpoint {
            protocol: WireProtocol::OpenaiChat,
            vendor: self.vendor,
            options: &self.options,
            base_url: self.base_url(),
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
    ) -> Result<OpenAIChatRequest, Error> {
        self.request_body(request, stream, self.thinking(request)?.choice())
    }

    fn request_body(
        &self,
        request: &ChatRequest,
        stream: bool,
        choice: Choice,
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
        let mut tool_images = Vec::new();
        for (idx, msg) in non_system.iter().enumerate() {
            // DeepSeek Chat Completions recommends sending `reasoning_content` only within the
            // active user turn's tool-call loop and omitting it from completed earlier turns.
            let include_reasoning =
                self.vendor != Vendor::Deepseek || last_user_idx.is_some_and(|u| idx > u);
            encode_openai_message(msg, include_reasoning, self.vendor, &mut messages);
            if msg.role == Role::Tool {
                codec::tool_result_images(msg, &mut tool_images);
            }
            // Tool results' pictures follow the whole run of tool messages.
            let run_ends = non_system.get(idx + 1).is_none_or(|m| m.role != Role::Tool);
            if run_ends && !tool_images.is_empty() {
                messages.push(OpenAIMessage {
                    role: "user".to_string(),
                    content: Some(Value::Array(std::mem::take(&mut tool_images))),
                    tool_calls: None,
                    tool_call_id: None,
                    reasoning_content: None,
                    reasoning_details: None,
                    name: None,
                });
            }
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
        } = chat_thinking(self.vendor, &model, choice, request.thinking.as_ref());
        // OpenAI-style reasoning models reject sampling parameters; GLM, MiniMax and Kimi do not.
        let keeps_sampling = matches!(self.vendor, Vendor::Zai | Vendor::Minimax | Vendor::Kimi);
        let sampling = keeps_sampling || matches!(reasoning_effort, None | Some("none"));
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
        let resp = self
            .thinking(&request)?
            .send(
                &self.options,
                |thinking| self.request_json(&request, false, thinking),
                |body| Ok(self.post_chat(&request)?.json(body)),
            )
            .await?;
        let api_resp: OpenAIChatResponse = resp.response.json().await?;
        parse_chat_response(api_resp)
    }

    async fn chat_stream(&self, request: ChatRequest) -> Result<ChatStream, Error> {
        let resp = self
            .thinking(&request)?
            .send(
                &self.options,
                |thinking| self.request_json(&request, true, thinking),
                |body| {
                    let post = self.post_chat(&request)?;
                    Ok(post.header("Accept", "text/event-stream").json(body))
                },
            )
            .await?;
        let adjusted = resp.adjusted();
        let sse = parse_sse_stream(bytes_stream(resp.response));
        Ok(Sent::stream(
            adjusted,
            openai_sse_to_events(sse, self.vendor == Vendor::Minimax),
        ))
    }

    fn thinking_options(&self) -> ThinkingOptions {
        self.thinks_at(&self.model).thinking_options()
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

mod codec;
mod completion;
mod stream;
#[cfg(test)]
mod tests;

pub(crate) use codec::*;
pub use completion::CompletionRequest;
use completion::*;
use stream::*;
