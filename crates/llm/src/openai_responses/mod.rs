use std::collections::BTreeSet;

use reqwest::Client as HttpClient;
use reqwest::header::HeaderMap;
use serde::Serialize;
use serde_json::{Value, json};

use crate::Error;
use crate::client::{ChatStream, LlmClient};
use crate::error::extract_error_message_from_value;
use crate::gateway::{AiGatewayMode, Attach, GatewayState, GatewayTarget};
use crate::http::{apply_headers, bytes_stream, insert_header, normalize_base_url};
use crate::models::{ModelInfo, WireProtocol};
use crate::openai::{
    DEFAULT_OPENAI_BASE_URL, cache_key, extract_openai_cache_fields, fetch_openai_models, model_ids,
};
use crate::sse::parse_sse_stream;
use crate::thinking::{Choice, Endpoint, Plan, Sent, ThinkingOptions};
use crate::types::{
    ChatRequest, ChatResponse, Citation, ClientIdentity, ContentPart, DocumentSource, ImageSource,
    Message, Role, ServerToolConfig, StopReason, StreamEvent, ToolCall, ToolChoice, ToolDefinition,
    Usage, Vendor, apply_title_request, extract_domain, parse_tool_arguments, title_of,
};
use crate::vendor::{ProviderOptions, split_query, with_query};

/// HTTP client for the OpenAI Responses API (`/v1/responses`).
#[derive(Debug, Clone)]
pub struct OpenAIResponsesClient {
    http: HttpClient,
    base_url: String,
    api_key: String,
    model: String,
    vendor: Vendor,
    extra_body: Option<Value>,
    extra_headers: HeaderMap,
    options: ProviderOptions,
}

impl OpenAIResponsesClient {
    pub fn new(api_key: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            http: HttpClient::new(),
            base_url: DEFAULT_OPENAI_BASE_URL.to_string(),
            api_key: api_key.into(),
            model: model.into(),
            vendor: Vendor::Openai,
            extra_body: None,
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

    fn responses_url(&self) -> String {
        let (base, query) =
            split_query(normalize_base_url(&self.base_url, DEFAULT_OPENAI_BASE_URL));
        let url = if base.ends_with("/responses") {
            base.to_string()
        } else {
            format!("{base}/responses")
        };
        with_query(url, query, self.options.api_version.as_deref())
    }

    /// A responses POST with authentication and vendor headers.
    fn post(&self, request: &ChatRequest) -> Result<reqwest::RequestBuilder, Error> {
        let headers = self.options.headers(
            self.vendor,
            request.client_identity.as_ref(),
            cache_key(request),
            &self.extra_headers,
        )?;
        let builder = self.options.authorize(
            self.http.post(self.responses_url()),
            self.vendor,
            &self.api_key,
            false,
        );
        Ok(apply_headers(builder, &headers))
    }

    fn thinks_at<'a>(&'a self, model: &'a str) -> Endpoint<'a> {
        Endpoint {
            protocol: WireProtocol::OpenaiResponses,
            vendor: self.vendor,
            options: &self.options,
            base_url: normalize_base_url(&self.base_url, DEFAULT_OPENAI_BASE_URL),
            model,
        }
    }

    pub(crate) fn thinking(&self, request: &ChatRequest) -> Result<Plan, Error> {
        let model = request.resolve_model(&self.model)?;
        Ok(self.thinks_at(model).plan(request.thinking.as_ref()))
    }

    #[cfg(test)]
    pub(crate) fn build_request_body(
        &self,
        request: &ChatRequest,
        stream: bool,
    ) -> Result<ResponsesApiRequest, Error> {
        self.request_body(request, stream, self.thinking(request)?.choice())
    }

    fn request_body(
        &self,
        request: &ChatRequest,
        stream: bool,
        thinking: Choice,
    ) -> Result<ResponsesApiRequest, Error> {
        let model = request.resolve_model(&self.model)?.to_string();
        let (instructions, non_system) = request.split_system_messages();

        let last_user_idx = non_system.iter().rposition(|m| m.role == Role::User);
        let mut input = Vec::new();
        for (idx, msg) in non_system.iter().enumerate() {
            let include_reasoning =
                self.vendor == Vendor::Deepseek && last_user_idx.is_some_and(|u| idx > u);
            encode_responses_input(msg, include_reasoning, &mut input);
        }

        self.options
            .check_server_tools(self.vendor, request.server_tools.as_ref())?;
        let mut tool_list: Vec<Value> = request.tools.iter().map(encode_responses_tool).collect();
        if let Some(st) = &request.server_tools {
            append_responses_server_tools(self.vendor, &self.options, st, &mut tool_list)?;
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
                    Some(encode_responses_tool_choice(c))
                }
            })
        } else {
            None
        };

        if self
            .options
            .gateway
            .as_ref()
            .is_some_and(|g| g.config.mode == AiGatewayMode::Compat)
        {
            return Err(compat_needs_chat());
        }

        let thinks = thinking.thinks();
        let reasoning = match thinking {
            Choice::On | Choice::Level(_) => Some(ResponsesReasoningConfig {
                effort: thinking.effort(),
                summary: Some("auto"),
            }),
            Choice::None => Some(ResponsesReasoningConfig {
                effort: Some("none"),
                summary: None,
            }),
            // DeepSeek thinks unless told not to; elsewhere there is no way to say it.
            Choice::Off if self.vendor == Vendor::Deepseek => Some(ResponsesReasoningConfig {
                effort: Some("none"),
                summary: None,
            }),
            Choice::Off | Choice::Omit => None,
        };

        let (prompt_cache_key, prompt_cache_retention) =
            extract_openai_cache_fields(request.prompt_cache.as_ref());

        Ok(ResponsesApiRequest {
            model,
            instructions,
            input,
            tools,
            tool_choice,
            max_output_tokens: request.max_tokens,
            // Reasoning models reject sampling parameters.
            temperature: request.temperature.filter(|_| !thinks),
            top_p: request.top_p.filter(|_| !thinks),
            reasoning,
            prompt_cache_key,
            prompt_cache_retention,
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
        if let Some(threshold) = self.options.compact_threshold {
            val["context_management"] =
                json!([{ "type": "compaction", "compact_threshold": threshold }]);
        }
        merge_extra_body(&mut val, self.extra_body.as_ref());
        merge_extra_body(&mut val, request.extra_body.as_ref());
        // Sorted keys whatever `serde_json` features the build unified (#120).
        crate::canonical::canonicalize(&mut val);
        Ok(val)
    }
}

impl GatewayTarget for OpenAIResponsesClient {}

impl Attach for OpenAIResponsesClient {
    fn attach(&mut self, gateway: GatewayState) -> Result<(), Error> {
        if gateway.config.mode == AiGatewayMode::Compat {
            return Err(compat_needs_chat());
        }
        let current = normalize_base_url(&self.base_url, DEFAULT_OPENAI_BASE_URL);
        self.base_url = gateway.config.base_url(self.vendor, current, false)?;
        self.options.gateway = Some(gateway);
        Ok(())
    }
}

impl LlmClient for OpenAIResponsesClient {
    async fn chat(&self, request: ChatRequest) -> Result<ChatResponse, Error> {
        let resp = self
            .thinking(&request)?
            .send(
                &self.options,
                |thinking| self.request_json(&request, false, thinking),
                |body| Ok(self.post(&request)?.json(body)),
            )
            .await?;
        let api_resp: ResponsesApiResponse = resp.response.json().await?;
        parse_responses_body(api_resp)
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
        Ok(Sent::stream(adjusted, responses_sse_to_events(sse)))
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

pub(crate) fn compat_needs_chat() -> Error {
    Error::InvalidConfig("AI Gateway /compat only speaks OpenAI Chat Completions".into())
}

// --- Wire types ---

#[derive(Debug, Serialize)]
pub(crate) struct ResponsesApiRequest {
    model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    instructions: Option<String>,
    input: Vec<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tools: Option<Vec<Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_choice: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_output_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    top_p: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning: Option<ResponsesReasoningConfig>,
    #[serde(skip_serializing_if = "Option::is_none")]
    prompt_cache_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    prompt_cache_retention: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream: Option<bool>,
}

mod codec;
mod stream;
#[cfg(test)]
mod tests;

pub(crate) use codec::*;
use stream::*;
