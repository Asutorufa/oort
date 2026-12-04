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
use crate::models::ModelInfo;
use crate::openai::{
    DEFAULT_OPENAI_BASE_URL, cache_key, extract_openai_cache_fields, fetch_openai_models, model_ids,
};
use crate::sse::parse_sse_stream;
use crate::types::{
    ChatRequest, ChatResponse, Citation, ClientIdentity, ContentPart, DocumentSource, ImageSource,
    Message, Role, ServerToolConfig, StopReason, StreamEvent, ToolCall, ToolChoice, ToolDefinition,
    Usage, Vendor, apply_title_request, extract_domain, parse_tool_arguments, title_of,
};
use crate::vendor::{ProviderOptions, effort_str, split_query, with_query};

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

    pub(crate) fn build_request_body(
        &self,
        request: &ChatRequest,
        stream: bool,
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

        let thinking = request.thinking.as_ref();
        let thinks = thinking.is_some_and(|t| t.enabled);
        // DeepSeek thinks unless told not to; elsewhere "off" sends nothing.
        let reasoning = match thinking {
            Some(t) if t.enabled => Some(ResponsesReasoningConfig {
                effort: t.effort.map(|e| effort_str(self.vendor, e)),
                summary: Some("auto"),
            }),
            Some(_) if self.vendor == Vendor::Deepseek => Some(ResponsesReasoningConfig {
                effort: Some("none"),
                summary: None,
            }),
            _ => None,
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

    pub(crate) fn build_request_json(
        &self,
        request: &ChatRequest,
        stream: bool,
    ) -> Result<Value, Error> {
        let body = self.build_request_body(request, stream)?;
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
        let body = self.build_request_json(&request, false)?;
        let req_builder = self.post(&request)?.json(&body);

        let resp = send(req_builder, &self.options).await?;
        let api_resp: ResponsesApiResponse = resp.json().await?;
        parse_responses_body(api_resp)
    }

    async fn chat_stream(&self, request: ChatRequest) -> Result<ChatStream, Error> {
        let body = self.build_request_json(&request, true)?;
        let req_builder = self
            .post(&request)?
            .header("Accept", "text/event-stream")
            .json(&body);

        let resp = send(req_builder, &self.options).await?;
        let sse = parse_sse_stream(bytes_stream(resp));
        Ok(Box::pin(responses_sse_to_events(sse)))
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

#[derive(Debug, Serialize)]
struct ResponsesReasoningConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    effort: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    summary: Option<&'static str>,
}

#[derive(Debug, Deserialize)]
struct ResponsesApiResponse {
    id: Option<String>,
    model: Option<String>,
    status: Option<String>,
    error: Option<Value>,
    incomplete_details: Option<ResponsesIncompleteDetails>,
    #[serde(default)]
    output: Vec<Value>,
    usage: Option<ResponsesUsage>,
    title: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct ResponsesIncompleteDetails {
    reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ResponsesContentPart {
    #[serde(rename = "type", default)]
    part_type: String,
    #[serde(default)]
    text: String,
    #[serde(default)]
    annotations: Vec<Value>,
}

#[derive(Debug, Deserialize)]
struct ResponsesUsage {
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
    total_tokens: Option<u64>,
    input_tokens_details: Option<ResponsesInputTokensDetails>,
    output_tokens_details: Option<ResponsesOutputTokensDetails>,
    #[serde(alias = "server_side_tool_usage")]
    server_side_tool_usage_details: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct ResponsesInputTokensDetails {
    cached_tokens: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct ResponsesOutputTokensDetails {
    reasoning_tokens: Option<u64>,
}

// --- Helpers ---

pub(crate) fn merge_extra_body(target: &mut Value, extra: Option<&Value>) {
    if let (Some(dst), Some(Value::Object(src))) = (target.as_object_mut(), extra) {
        for (k, v) in src {
            dst.insert(k.clone(), v.clone());
        }
    }
}

fn append_responses_server_tools(
    vendor: Vendor,
    options: &ProviderOptions,
    st: &ServerToolConfig,
    out: &mut Vec<Value>,
) -> Result<(), Error> {
    match vendor {
        Vendor::Deepseek => {
            if st.web_search_enabled() {
                out.push(json!({ "type": "deepseek_web_search" }));
            }
            if st.url_context {
                out.push(json!({ "type": "deepseek_read_url" }));
            }
        }
        Vendor::Openrouter => {
            if st.web_search_enabled() {
                out.push(json!({ "type": "openrouter:web_search" }));
            }
            if st.url_context {
                out.push(json!({ "type": "openrouter:web_fetch" }));
            }
        }
        Vendor::Qwen => {
            if st.web_search_enabled() {
                out.push(json!({ "type": "web_search" }));
            }
            if st.url_context {
                out.push(json!({ "type": "web_extractor" }));
            }
            if st.code_execution {
                out.push(json!({ "type": "code_interpreter" }));
            }
        }
        Vendor::Xai => {
            if let Some(ws) = st.web_search.as_ref().filter(|w| w.enabled) {
                let mut tool = json!({ "type": "web_search" });
                if !ws.allowed_domains.is_empty() {
                    tool["allowed_domains"] = json!(ws.allowed_domains);
                }
                if !ws.blocked_domains.is_empty() {
                    tool["excluded_domains"] = json!(ws.blocked_domains);
                }
                if let Some(images) = ws.enable_image_understanding {
                    tool["enable_image_understanding"] = json!(images);
                }
                out.push(tool);
            }
            if let Some(x) = st.x_search.as_ref().filter(|x| x.enabled) {
                let (allowed, excluded) = x.normalized_handles()?;
                let mut tool = json!({ "type": "x_search" });
                if !allowed.is_empty() {
                    tool["allowed_x_handles"] = json!(allowed);
                }
                if !excluded.is_empty() {
                    tool["excluded_x_handles"] = json!(excluded);
                }
                if let Some(date) = &x.from_date {
                    tool["from_date"] = json!(date);
                }
                if let Some(date) = &x.to_date {
                    tool["to_date"] = json!(date);
                }
                out.push(tool);
            }
            if st.code_execution {
                out.push(json!({ "type": "code_execution" }));
            }
            append_file_search(st, out);
            append_remote_mcp(st, false, out);
        }
        Vendor::Openai
        | Vendor::Custom
        | Vendor::Azure
        | Vendor::OpencodeZen
        | Vendor::OpencodeGo
        | Vendor::CommandCode => {
            if let Some(ws) = &st.web_search
                && ws.enabled
            {
                let kind = if vendor == Vendor::Azure && options.web_search_preview {
                    "web_search_preview"
                } else {
                    "web_search"
                };
                let mut tool = json!({ "type": kind });
                if !ws.allowed_domains.is_empty() {
                    tool["filters"] = json!({ "allowed_domains": ws.allowed_domains });
                }
                out.push(tool);
            }
            if st.code_execution {
                out.push(json!({
                    "type": "code_interpreter",
                    "container": { "type": "auto" }
                }));
            }
            append_file_search(st, out);
            append_remote_mcp(st, true, out);
            if st.tool_search {
                out.push(json!({ "type": "tool_search" }));
            }
        }
        Vendor::Zai => {
            if st.web_search_enabled() {
                out.push(json!({ "type": "web_search" }));
            }
        }
        Vendor::Anthropic
        | Vendor::Gemini
        | Vendor::Ollama
        | Vendor::Minimax
        | Vendor::Kimi
        | Vendor::CloudflareWorkersAi => {
            if !st.is_empty() {
                tracing::warn!(
                    vendor = vendor.as_str(),
                    "server tools are not available on the Responses API; ignored"
                );
            }
        }
    }
    Ok(())
}

fn append_file_search(st: &ServerToolConfig, out: &mut Vec<Value>) {
    if let Some(fs) = &st.file_search
        && fs.enabled
        && !fs.vector_store_ids.is_empty()
    {
        let mut tool = json!({
            "type": "file_search",
            "vector_store_ids": fs.vector_store_ids
        });
        if let Some(max) = fs.max_num_results {
            tool["max_num_results"] = json!(max);
        }
        out.push(tool);
    }
}

fn append_remote_mcp(st: &ServerToolConfig, approvals: bool, out: &mut Vec<Value>) {
    for mcp in &st.remote_mcp {
        let mut tool = json!({
            "type": "mcp",
            "server_url": mcp.server_url,
            "server_label": mcp.server_label,
        });
        if !mcp.allowed_tools.is_empty() {
            tool["allowed_tools"] = json!(mcp.allowed_tools);
        }
        if let Some(authorization) = &mcp.authorization {
            tool["authorization"] = json!(authorization);
        }
        if !mcp.headers.is_empty() {
            tool["headers"] = json!(mcp.headers);
        }
        if let Some(policy) = mcp.require_approval.as_ref().filter(|_| approvals) {
            tool["require_approval"] = json!(policy);
        }
        out.push(tool);
    }
}

fn is_responses_server_tool_item_type(t: &str) -> bool {
    matches!(
        t,
        "web_search_call"
            | "code_interpreter_call"
            | "file_search_call"
            | "deepseek_web_search_call"
            | "deepseek_read_url_call"
            | "web_extractor_call"
            | "x_search_call"
            | "code_execution_call"
            | "mcp_call"
            | "mcp_list_tools"
            | "tool_search_call"
    )
}

fn parse_responses_server_tool_item(item: &Value) -> Option<(ContentPart, Option<ContentPart>)> {
    let item_type = item.get("type").and_then(Value::as_str)?;
    if !is_responses_server_tool_item_type(item_type) {
        return None;
    }
    let id = item
        .get("id")
        .or_else(|| item.get("call_id"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let action = item
        .pointer("/action/type")
        .and_then(Value::as_str)
        .or_else(|| item.get("action").and_then(Value::as_str))
        .map(ToString::to_string);
    let input = item
        .get("action")
        .cloned()
        .or_else(|| item.get("code").cloned().map(|c| json!({ "code": c })))
        .or_else(|| {
            item.get("queries")
                .cloned()
                .map(|q| json!({ "queries": q }))
        })
        .unwrap_or_else(|| json!({}));
    let use_block = ContentPart::ServerToolUse {
        id: id.clone(),
        name: item_type.to_string(),
        action,
        input,
        raw_provider_payload: Some(item.clone()),
    };
    let status = item.get("status").and_then(Value::as_str).unwrap_or("");
    let res_block = if status == "completed"
        || status == "failed"
        || item.get("results").is_some()
        || item.get("outputs").is_some()
    {
        let summary = if let Some(results) = item.get("results").and_then(Value::as_array) {
            format!("{} results", results.len())
        } else if let Some(outputs) = item.get("outputs").and_then(Value::as_array) {
            format!("{} outputs", outputs.len())
        } else if !status.is_empty() {
            status.to_string()
        } else {
            "completed".to_string()
        };
        Some(ContentPart::ServerToolResult {
            tool_use_id: id,
            name: item_type.to_string(),
            summary,
            is_error: status == "failed",
            raw_provider_payload: None,
        })
    } else {
        None
    };
    Some((use_block, res_block))
}

/// Extract URL citations from a `web_search_call` item's `action.sources` array (used as a
/// fallback when providers like GLM omit `url_citation` annotations on `output_text`).
fn parse_web_search_action_sources(item: &Value, out: &mut Vec<Citation>) {
    let Some(sources) = item.pointer("/action/sources").and_then(Value::as_array) else {
        return;
    };
    for src in sources {
        let Some(url) = src
            .get("url")
            .or_else(|| src.get("link"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        if out.iter().any(|existing| existing.url == url) {
            continue;
        }
        let title = src
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let snippet = src
            .get("snippet")
            .or_else(|| src.get("content"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        out.push(Citation {
            domain: extract_domain(url),
            url: url.to_string(),
            title,
            snippet,
            raw_provider_payload: Some(src.clone()),
        });
    }
}

pub(crate) fn parse_url_citation(ann: &Value) -> Option<Citation> {
    if ann.get("type").and_then(Value::as_str) != Some("url_citation") {
        return None;
    }
    let inner = ann.get("url_citation").unwrap_or(ann);
    let url = inner.get("url").and_then(Value::as_str)?.trim().to_string();
    if url.is_empty() {
        return None;
    }
    let title = inner
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let snippet = inner
        .get("content")
        .or_else(|| inner.get("snippet"))
        .and_then(Value::as_str)
        .map(ToString::to_string);
    Some(Citation {
        domain: extract_domain(&url),
        url,
        title,
        snippet,
        raw_provider_payload: Some(ann.clone()),
    })
}

fn encode_responses_tool(tool: &ToolDefinition) -> Value {
    json!({
        "type": "function",
        "name": tool.name,
        "description": tool.description,
        "parameters": tool.parameters,
    })
}

fn encode_responses_tool_choice(choice: &ToolChoice) -> Value {
    match choice {
        ToolChoice::Auto => Value::String("auto".to_string()),
        ToolChoice::None => Value::String("none".to_string()),
        ToolChoice::Required => Value::String("required".to_string()),
        ToolChoice::Tool { name } => json!({
            "type": "function",
            "name": name
        }),
    }
}

fn encode_responses_input(msg: &Message, include_reasoning: bool, out: &mut Vec<Value>) {
    match msg.role {
        Role::System => {
            let text = msg.text();
            if !text.is_empty() {
                out.push(json!({
                    "type": "message",
                    "role": "system",
                    "content": [{ "type": "input_text", "text": text }]
                }));
            }
        }
        Role::User => {
            let mut content = Vec::new();
            for part in &msg.content {
                match part {
                    ContentPart::Text { text, .. } => {
                        content.push(json!({ "type": "input_text", "text": text }));
                    }
                    ContentPart::Image { source } => {
                        let url = match source {
                            ImageSource::Url { url } => url.clone(),
                            ImageSource::Base64 { media_type, data } => {
                                format!("data:{media_type};base64,{data}")
                            }
                            ImageSource::Attachment { .. } => continue,
                        };
                        content.push(json!({
                            "type": "input_image",
                            "image_url": url,
                            "detail": "auto"
                        }));
                    }
                    ContentPart::Document { source, filename } => match source {
                        DocumentSource::Base64 { media_type, data } => {
                            let name = filename.clone().unwrap_or_else(|| {
                                if media_type == "application/pdf" {
                                    "document.pdf".to_string()
                                } else {
                                    "document".to_string()
                                }
                            });
                            content.push(json!({
                                "type": "input_file",
                                "filename": name,
                                "file_data": format!("data:{media_type};base64,{data}")
                            }));
                        }
                        DocumentSource::Url { url, .. } => {
                            content.push(json!({
                                "type": "input_file",
                                "file_url": url
                            }));
                        }
                        DocumentSource::FileId { file_id, .. } => {
                            content.push(json!({
                                "type": "input_file",
                                "file_id": file_id
                            }));
                        }
                    },
                    _ => {}
                }
            }
            if !content.is_empty() {
                out.push(json!({
                    "type": "message",
                    "role": "user",
                    "content": content
                }));
            }
        }
        Role::Assistant => {
            let mut reasoning_text = String::new();
            let mut text_parts = Vec::new();
            let mut tool_items = Vec::new();
            let mut server_items = Vec::new();
            for part in &msg.content {
                match part {
                    ContentPart::Thinking { thinking, .. }
                        if include_reasoning && !thinking.is_empty() =>
                    {
                        reasoning_text.push_str(thinking);
                    }
                    ContentPart::Text { text, .. } if !text.is_empty() => {
                        text_parts.push(json!({ "type": "output_text", "text": text }));
                    }
                    ContentPart::ToolCall(call) => {
                        tool_items.push(json!({
                            "type": "function_call",
                            "call_id": call.id,
                            "name": call.name,
                            "arguments": call.arguments_json_string(),
                        }));
                    }
                    ContentPart::ServerToolUse {
                        raw_provider_payload: Some(raw),
                        ..
                    } => {
                        if let Some(t) = raw.get("type").and_then(Value::as_str)
                            && is_responses_server_tool_item_type(t)
                        {
                            server_items.push(raw.clone());
                        }
                    }
                    _ => {}
                }
            }
            if !reasoning_text.is_empty() {
                out.push(json!({
                    "type": "reasoning",
                    "summary": [],
                    "content": [{ "type": "reasoning_text", "text": reasoning_text }],
                }));
            }
            out.extend(server_items);
            if !text_parts.is_empty() {
                out.push(json!({
                    "type": "message",
                    "role": "assistant",
                    "content": text_parts
                }));
            }
            out.extend(tool_items);
        }
        Role::Tool => {
            for part in &msg.content {
                if let ContentPart::ToolResult(result) = part {
                    out.push(json!({
                        "type": "function_call_output",
                        "call_id": result.tool_call_id,
                        "output": result.content,
                    }));
                }
            }
        }
    }
}

fn map_responses_usage(u: ResponsesUsage) -> Usage {
    Usage {
        input_tokens: u.input_tokens,
        output_tokens: u.output_tokens,
        total_tokens: u.total_tokens,
        reasoning_tokens: u.output_tokens_details.and_then(|d| d.reasoning_tokens),
        cache_read_tokens: u.input_tokens_details.and_then(|d| d.cached_tokens),
        cache_creation_tokens: None,
        server_side_tool_usage: u.server_side_tool_usage_details,
    }
}

fn parse_responses_body(resp: ResponsesApiResponse) -> Result<ChatResponse, Error> {
    if resp.status.as_deref() == Some("failed") || resp.error.is_some() {
        let msg = resp
            .error
            .as_ref()
            .and_then(|e| {
                e.get("message")
                    .and_then(Value::as_str)
                    .or_else(|| e.as_str())
            })
            .unwrap_or("OpenAI Responses request failed");
        return Err(Error::api(msg));
    }

    let mut content = String::new();
    let mut thinking: Option<String> = None;
    let mut tool_calls = Vec::new();
    let mut server_tool_blocks = Vec::new();
    let mut citations: Vec<Citation> = Vec::new();
    let mut fallback_citations: Vec<Citation> = Vec::new();

    for item in resp.output {
        let item_type = item.get("type").and_then(Value::as_str).unwrap_or("");
        if item_type == "function_call" {
            let id = item
                .get("call_id")
                .or_else(|| item.get("id"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let arguments =
                parse_tool_arguments(item.get("arguments").and_then(Value::as_str).unwrap_or(""))?;
            tool_calls.push(ToolCall {
                id,
                name,
                arguments,
                signature: None,
            });
            continue;
        }
        if let Some((use_block, res_block)) = parse_responses_server_tool_item(&item) {
            parse_web_search_action_sources(&item, &mut fallback_citations);
            server_tool_blocks.push(use_block);
            if let Some(rb) = res_block {
                server_tool_blocks.push(rb);
            }
            continue;
        }

        if let Some(parts) = item.get("content").and_then(Value::as_array) {
            for part_val in parts {
                if let Ok(part) = serde_json::from_value::<ResponsesContentPart>(part_val.clone()) {
                    match part.part_type.as_str() {
                        "output_text" | "text" => {
                            content.push_str(&part.text);
                            for ann in &part.annotations {
                                if let Some(c) = parse_url_citation(ann)
                                    && !citations.iter().any(|x| x.url == c.url)
                                {
                                    citations.push(c);
                                }
                            }
                        }
                        "reasoning" | "summary_text" | "reasoning_text" => {
                            append_thinking(&mut thinking, &part.text);
                        }
                        _ => {}
                    }
                }
            }
        }
        if let Some(summary) = item.get("summary").and_then(Value::as_array) {
            for part_val in summary {
                if let Ok(part) = serde_json::from_value::<ResponsesContentPart>(part_val.clone())
                    && matches!(part.part_type.as_str(), "summary_text" | "reasoning")
                {
                    append_thinking(&mut thinking, &part.text);
                }
            }
        }
    }

    if citations.is_empty() {
        citations = fallback_citations;
    }

    let stop_reason = if !tool_calls.is_empty() {
        Some(StopReason::ToolUse)
    } else if resp.status.as_deref() == Some("incomplete") {
        match resp
            .incomplete_details
            .as_ref()
            .and_then(|d| d.reason.as_deref())
        {
            Some("max_output_tokens") => Some(StopReason::MaxTokens),
            Some("content_filter") => Some(StopReason::ContentFilter),
            Some(other) => Some(StopReason::Other(other.to_string())),
            None => Some(StopReason::Other("incomplete".to_string())),
        }
    } else {
        Some(StopReason::EndTurn)
    };

    Ok(ChatResponse {
        id: resp.id,
        model: resp.model,
        content,
        thinking,
        thinking_signature: None,
        tool_calls,
        server_tool_blocks,
        citations,
        stop_reason,
        usage: resp.usage.map(map_responses_usage),
        title: title_of(resp.title.as_ref()),
    })
}

fn append_thinking(target: &mut Option<String>, value: &str) {
    if value.is_empty() {
        return;
    }
    target.get_or_insert_with(String::new).push_str(value);
}

struct ResponsesStreamState<S> {
    sse: S,
    queue: VecDeque<Result<StreamEvent, Error>>,
    open_tool_calls: BTreeSet<usize>,
    had_tool_calls: bool,
    saw_annotation_citation: bool,
    fallback_citations: Vec<Citation>,
    done: bool,
}

fn responses_sse_to_events<S>(
    sse: S,
) -> impl Stream<Item = Result<StreamEvent, Error>> + Send + 'static
where
    S: Stream<Item = Result<crate::sse::SseEvent, Error>> + Send + Unpin + 'static,
{
    let state = ResponsesStreamState {
        sse,
        queue: VecDeque::new(),
        open_tool_calls: BTreeSet::new(),
        had_tool_calls: false,
        saw_annotation_citation: false,
        fallback_citations: Vec::new(),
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
                        finish_responses_stream(&mut st, None);
                        continue;
                    }

                    let value: Value = match serde_json::from_str(data) {
                        Ok(v) => v,
                        Err(e) => {
                            st.done = true;
                            return Some((Err(Error::Serialization(e)), st));
                        }
                    };

                    let event_type = value
                        .get("type")
                        .and_then(Value::as_str)
                        .or(event.event.as_deref());

                    match event_type {
                        Some("response.created") => {
                            let id = value
                                .pointer("/response/id")
                                .and_then(Value::as_str)
                                .map(ToString::to_string);
                            let model = value
                                .pointer("/response/model")
                                .and_then(Value::as_str)
                                .map(ToString::to_string);
                            st.queue
                                .push_back(Ok(StreamEvent::MessageStart { id, model }));
                        }
                        Some("response.output_item.added") => {
                            if value.pointer("/item/type").and_then(Value::as_str)
                                == Some("function_call")
                            {
                                let idx = value
                                    .get("output_index")
                                    .and_then(Value::as_u64)
                                    .unwrap_or(0)
                                    as usize;
                                let id = value
                                    .pointer("/item/call_id")
                                    .or_else(|| value.pointer("/item/id"))
                                    .and_then(Value::as_str)
                                    .unwrap_or_default()
                                    .to_string();
                                let name = value
                                    .pointer("/item/name")
                                    .and_then(Value::as_str)
                                    .unwrap_or_default()
                                    .to_string();
                                st.open_tool_calls.insert(idx);
                                st.had_tool_calls = true;
                                st.queue.push_back(Ok(StreamEvent::ToolCallStart {
                                    index: idx,
                                    id,
                                    name,
                                }));
                            }
                        }
                        Some("response.output_text.delta") => {
                            if let Some(delta) = value.get("delta").and_then(Value::as_str)
                                && !delta.is_empty()
                            {
                                st.queue
                                    .push_back(Ok(StreamEvent::TextDelta(delta.to_string())));
                            }
                        }
                        Some(
                            "response.reasoning.delta"
                            | "response.reasoning_summary.delta"
                            | "response.reasoning_summary_text.delta"
                            | "response.reasoning_text.delta",
                        ) => {
                            if let Some(delta) = value
                                .get("delta")
                                .and_then(Value::as_str)
                                .or_else(|| value.get("text").and_then(Value::as_str))
                                && !delta.is_empty()
                            {
                                st.queue
                                    .push_back(Ok(StreamEvent::ThinkingDelta(delta.to_string())));
                            }
                        }
                        Some("response.function_call_arguments.delta") => {
                            let idx = value
                                .get("output_index")
                                .and_then(Value::as_u64)
                                .unwrap_or(0) as usize;
                            if let Some(delta) = value.get("delta").and_then(Value::as_str)
                                && !delta.is_empty()
                            {
                                st.queue.push_back(Ok(StreamEvent::ToolCallDelta {
                                    index: idx,
                                    arguments_delta: delta.to_string(),
                                }));
                            }
                        }
                        Some("response.output_text.annotation.added") => {
                            if let Some(ann) = value.get("annotation")
                                && let Some(c) = parse_url_citation(ann)
                            {
                                st.saw_annotation_citation = true;
                                st.queue.push_back(Ok(StreamEvent::Citation(c)));
                            }
                        }
                        Some("response.output_item.done") => {
                            if let Some(item) = value.get("item") {
                                let item_type =
                                    item.get("type").and_then(Value::as_str).unwrap_or("");
                                if item_type == "function_call" {
                                    let idx = value
                                        .get("output_index")
                                        .and_then(Value::as_u64)
                                        .unwrap_or(0)
                                        as usize;
                                    if st.open_tool_calls.remove(&idx) {
                                        st.queue
                                            .push_back(Ok(StreamEvent::ToolCallEnd { index: idx }));
                                    }
                                } else if let Some((use_block, res_block)) =
                                    parse_responses_server_tool_item(item)
                                {
                                    parse_web_search_action_sources(
                                        item,
                                        &mut st.fallback_citations,
                                    );
                                    if let ContentPart::ServerToolUse {
                                        id,
                                        name,
                                        action,
                                        input,
                                        raw_provider_payload,
                                    } = use_block
                                    {
                                        st.queue.push_back(Ok(StreamEvent::ServerToolUse {
                                            id,
                                            name,
                                            action,
                                            input,
                                            raw_provider_payload,
                                        }));
                                    }
                                    if let Some(ContentPart::ServerToolResult {
                                        tool_use_id,
                                        name,
                                        summary,
                                        is_error,
                                        raw_provider_payload,
                                    }) = res_block
                                    {
                                        st.queue.push_back(Ok(StreamEvent::ServerToolResult {
                                            tool_use_id,
                                            name,
                                            summary,
                                            is_error,
                                            raw_provider_payload,
                                        }));
                                    }
                                } else if item_type == "message"
                                    && let Some(parts) =
                                        item.get("content").and_then(Value::as_array)
                                {
                                    for part in parts {
                                        if let Some(anns) =
                                            part.get("annotations").and_then(Value::as_array)
                                        {
                                            for ann in anns {
                                                if let Some(c) = parse_url_citation(ann) {
                                                    st.saw_annotation_citation = true;
                                                    st.queue
                                                        .push_back(Ok(StreamEvent::Citation(c)));
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        Some("response.completed" | "response.done") => {
                            if let Some(usage_val) = value.pointer("/response/usage")
                                && let Ok(usage) =
                                    serde_json::from_value::<ResponsesUsage>(usage_val.clone())
                            {
                                st.queue
                                    .push_back(Ok(StreamEvent::Usage(map_responses_usage(usage))));
                            }
                            if let Some(title) = title_of(value.pointer("/response/title")) {
                                st.queue.push_back(Ok(StreamEvent::Title(title)));
                            }
                            let stop_reason = if st.had_tool_calls {
                                Some(StopReason::ToolUse)
                            } else {
                                Some(StopReason::EndTurn)
                            };
                            finish_responses_stream(&mut st, stop_reason);
                        }
                        Some("response.failed" | "response.incomplete" | "error") => {
                            let msg = extract_error_message_from_value(&value)
                                .or_else(|| {
                                    // `incomplete` carries a reason instead of an error.
                                    value
                                        .pointer("/response/incomplete_details/reason")
                                        .and_then(Value::as_str)
                                        .map(|r| format!("OpenAI Responses incomplete: {r}"))
                                })
                                .unwrap_or_else(|| "OpenAI Responses stream error".to_string());
                            st.done = true;
                            return Some((Err(Error::api(msg)), st));
                        }
                        _ => {}
                    }
                }
                Some(Err(err)) => {
                    st.done = true;
                    return Some((Err(err), st));
                }
                None => {
                    finish_responses_stream(&mut st, None);
                }
            }
        }
    })
}

fn finish_responses_stream<S>(st: &mut ResponsesStreamState<S>, stop_reason: Option<StopReason>) {
    st.done = true;
    if !st.saw_annotation_citation {
        for c in std::mem::take(&mut st.fallback_citations) {
            st.queue.push_back(Ok(StreamEvent::Citation(c)));
        }
    }
    let open = std::mem::take(&mut st.open_tool_calls);
    for idx in open {
        st.queue
            .push_back(Ok(StreamEvent::ToolCallEnd { index: idx }));
    }
    let reason = stop_reason.or(if st.had_tool_calls {
        Some(StopReason::ToolUse)
    } else {
        None
    });
    st.queue.push_back(Ok(StreamEvent::Done {
        stop_reason: reason,
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::collect_stream;
    use mockito::Server;

    #[tokio::test]
    async fn test_responses_chat_and_function_call() {
        let mut server = Server::new_async().await;
        let mock = server
            .mock("POST", "/responses")
            .match_header("authorization", "Bearer sk-resp")
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body(
                r#"{
                    "id": "resp_1",
                    "model": "gpt-4.1",
                    "status": "completed",
                    "output": [
                        {
                            "type": "reasoning",
                            "summary": [{"type": "summary_text", "text": "Checking tool"}]
                        },
                        {
                            "type": "message",
                            "content": [{"type": "output_text", "text": "Let me look that up."}]
                        },
                        {
                            "type": "function_call",
                            "call_id": "call_99",
                            "name": "lookup",
                            "arguments": "{\"key\":\"oort\"}"
                        }
                    ],
                    "usage": {
                        "input_tokens": 14,
                        "output_tokens": 22,
                        "total_tokens": 36,
                        "output_tokens_details": { "reasoning_tokens": 6 }
                    }
                }"#,
            )
            .create_async()
            .await;

        let client = OpenAIResponsesClient::new("sk-resp", "gpt-4.1").with_base_url(server.url());
        let resp = client
            .chat(ChatRequest::new(vec![Message::user("lookup oort")]))
            .await
            .unwrap();
        mock.assert_async().await;

        assert_eq!(resp.id.as_deref(), Some("resp_1"));
        assert_eq!(resp.thinking.as_deref(), Some("Checking tool"));
        assert_eq!(resp.content, "Let me look that up.");
        assert_eq!(resp.tool_calls.len(), 1);
        assert_eq!(resp.tool_calls[0].id, "call_99");
        assert_eq!(resp.tool_calls[0].arguments, json!({"key": "oort"}));
        assert_eq!(resp.stop_reason, Some(StopReason::ToolUse));
        assert_eq!(resp.usage.as_ref().unwrap().reasoning_tokens, Some(6));
    }

    #[tokio::test]
    async fn test_responses_stream_with_tool_call_and_usage() {
        let mut server = Server::new_async().await;
        let body = concat!(
            "event: response.created\n",
            "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_s1\",\"model\":\"gpt-4.1\"}}\n\n",
            "event: response.reasoning_summary_text.delta\n",
            "data: {\"type\":\"response.reasoning_summary_text.delta\",\"delta\":\"Thinking...\"}\n\n",
            "event: response.output_text.delta\n",
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"Hello \"}\n\n",
            "event: response.output_text.delta\n",
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"world\"}\n\n",
            "event: response.output_item.added\n",
            "data: {\"type\":\"response.output_item.added\",\"output_index\":1,\"item\":{\"type\":\"function_call\",\"call_id\":\"call_fn1\",\"name\":\"calc\"}}\n\n",
            "event: response.function_call_arguments.delta\n",
            "data: {\"type\":\"response.function_call_arguments.delta\",\"output_index\":1,\"delta\":\"{\\\"a\\\":1\"}\n\n",
            "event: response.function_call_arguments.delta\n",
            "data: {\"type\":\"response.function_call_arguments.delta\",\"output_index\":1,\"delta\":\",\\\"b\\\":2}\"}\n\n",
            "event: response.output_item.done\n",
            "data: {\"type\":\"response.output_item.done\",\"output_index\":1,\"item\":{\"type\":\"function_call\"}}\n\n",
            "event: response.completed\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"usage\":{\"input_tokens\":10,\"output_tokens\":20,\"total_tokens\":30}}}\n\n"
        );

        let mock = server
            .mock("POST", "/responses")
            .match_header("accept", "text/event-stream")
            .with_status(200)
            .with_header("content-type", "text/event-stream")
            .with_body(body)
            .create_async()
            .await;

        let client = OpenAIResponsesClient::new("sk-resp", "gpt-4.1").with_base_url(server.url());
        let stream = client
            .chat_stream(ChatRequest::new(vec![Message::user("1+2?")]))
            .await
            .unwrap();
        let resp = collect_stream(stream).await.unwrap();
        mock.assert_async().await;

        assert_eq!(resp.id.as_deref(), Some("resp_s1"));
        assert_eq!(resp.thinking.as_deref(), Some("Thinking..."));
        assert_eq!(resp.content, "Hello world");
        assert_eq!(resp.tool_calls.len(), 1);
        assert_eq!(resp.tool_calls[0].id, "call_fn1");
        assert_eq!(resp.tool_calls[0].name, "calc");
        assert_eq!(resp.tool_calls[0].arguments, json!({"a": 1, "b": 2}));
        assert_eq!(resp.stop_reason, Some(StopReason::ToolUse));
        assert_eq!(resp.usage.unwrap().total_tokens, Some(30));
    }

    #[tokio::test]
    async fn test_responses_stream_error_event() {
        let mut server = Server::new_async().await;
        let body = "event: response.failed\ndata: {\"type\":\"response.failed\",\"response\":{\"error\":{\"message\":\"Rate limit exceeded\"}}}\n\n";
        let mock = server
            .mock("POST", "/responses")
            .with_status(200)
            .with_header("content-type", "text/event-stream")
            .with_body(body)
            .create_async()
            .await;

        let client = OpenAIResponsesClient::new("sk-resp", "gpt-4.1").with_base_url(server.url());
        let stream = client
            .chat_stream(ChatRequest::new(vec![Message::user("hi")]))
            .await
            .unwrap();
        let err = collect_stream(stream).await.unwrap_err();
        mock.assert_async().await;
        assert!(err.to_string().contains("Rate limit exceeded"));
    }
}
