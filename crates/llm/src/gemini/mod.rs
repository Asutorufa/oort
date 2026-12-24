use std::collections::{BTreeMap, HashSet};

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
use crate::openai_responses::{compat_needs_chat, merge_extra_body};
use crate::sse::parse_sse_stream;
use crate::thinking::{Choice, Endpoint, Plan, Sent, ThinkingOptions};
use crate::types::{
    ChatRequest, ChatResponse, Citation, ClientIdentity, ContentPart, DocumentSource, ImageSource,
    Message, Role, StopReason, StreamEvent, ToolCall, ToolChoice, ToolDefinition, Usage, Vendor,
    extract_domain,
};
use crate::vendor::ProviderOptions;

pub const DEFAULT_GEMINI_BASE_URL: &str = "https://generativelanguage.googleapis.com/v1beta";

/// HTTP client for Google Gemini API (AI Studio) and Vertex AI Gemini endpoints.
#[derive(Debug, Clone)]
pub struct GeminiClient {
    http: HttpClient,
    base_url: String,
    api_key: Option<String>,
    bearer_token: Option<String>,
    project_id: Option<String>,
    location: Option<String>,
    model: String,
    vendor: Vendor,
    extra_body: Option<Value>,
    google_search: bool,
    extra_headers: HeaderMap,
    options: ProviderOptions,
}

impl GeminiClient {
    /// Creates a Google AI Studio Gemini client authenticated via `x-goog-api-key`.
    pub fn new(api_key: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            http: HttpClient::new(),
            base_url: DEFAULT_GEMINI_BASE_URL.to_string(),
            api_key: Some(api_key.into()),
            bearer_token: None,
            project_id: None,
            location: None,
            model: model.into(),
            vendor: Vendor::Gemini,
            extra_body: None,
            google_search: false,
            extra_headers: HeaderMap::new(),
            options: ProviderOptions::default(),
        }
    }

    /// Creates a Vertex AI Gemini client authenticated via OAuth bearer token.
    pub fn new_vertex_ai(
        project_id: impl Into<String>,
        location: impl Into<String>,
        model: impl Into<String>,
        bearer_token: impl Into<String>,
    ) -> Self {
        let location = location.into();
        let base_url = format!("https://{location}-aiplatform.googleapis.com/v1");
        Self {
            http: HttpClient::new(),
            base_url,
            api_key: None,
            bearer_token: Some(bearer_token.into()),
            project_id: Some(project_id.into()),
            location: Some(location),
            model: model.into(),
            vendor: Vendor::Gemini,
            extra_body: None,
            google_search: false,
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

    pub fn with_google_search(mut self, enabled: bool) -> Self {
        self.google_search = enabled;
        self
    }

    pub fn with_header(mut self, name: &str, value: &str) -> Result<Self, Error> {
        insert_header(&mut self.extra_headers, name, value)?;
        Ok(self)
    }

    pub fn with_options(mut self, options: ProviderOptions) -> Self {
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

    fn action_url(&self, model: &str, action: &str) -> String {
        let base = normalize_base_url(&self.base_url, DEFAULT_GEMINI_BASE_URL);
        if let Some(project_id) = &self.project_id {
            let location = self.location.as_deref().unwrap_or("us-central1");
            format!(
                "{base}/projects/{project_id}/locations/{location}/publishers/google/models/{model}:{action}"
            )
        } else {
            format!("{base}/models/{model}:{action}")
        }
    }

    fn models_url(&self) -> String {
        let base = normalize_base_url(&self.base_url, DEFAULT_GEMINI_BASE_URL);
        if let Some(project_id) = &self.project_id {
            let location = self.location.as_deref().unwrap_or("us-central1");
            format!("{base}/projects/{project_id}/locations/{location}/publishers/google/models")
        } else {
            format!("{base}/models")
        }
    }

    fn apply_auth(
        &self,
        mut builder: reqwest::RequestBuilder,
        identity: Option<&ClientIdentity>,
    ) -> Result<reqwest::RequestBuilder, Error> {
        let headers = self
            .options
            .headers(self.vendor, identity, None, &self.extra_headers)?;
        if let Some(api_key) = &self.api_key
            && !api_key.trim().is_empty()
        {
            builder = builder.header("x-goog-api-key", api_key);
        }
        if let Some(token) = &self.bearer_token
            && !token.trim().is_empty()
        {
            builder = builder.bearer_auth(token);
        }
        Ok(apply_headers(builder, &headers))
    }

    fn thinks_at<'a>(&'a self, model: &'a str) -> Endpoint<'a> {
        Endpoint {
            protocol: WireProtocol::Gemini,
            vendor: self.vendor,
            options: &self.options,
            base_url: normalize_base_url(&self.base_url, DEFAULT_GEMINI_BASE_URL),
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
    ) -> Result<(String, GeminiGenerateContentRequest), Error> {
        self.request_body(request, self.thinking(request)?.choice())
    }

    fn request_body(
        &self,
        request: &ChatRequest,
        thinking: Choice,
    ) -> Result<(String, GeminiGenerateContentRequest), Error> {
        let model = request.resolve_model(&self.model)?.to_string();
        let (system_text, non_system) = request.split_system_messages();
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

        // Track tool_call_id -> tool_name from assistant turns so ToolResult without explicit `name`
        // can still populate Gemini's required `functionResponse.name`.
        let mut call_names: BTreeMap<String, String> = BTreeMap::new();
        for msg in &non_system {
            for part in &msg.content {
                if let ContentPart::ToolCall(tc) = part {
                    call_names.insert(tc.id.clone(), tc.name.clone());
                }
            }
        }

        let mut contents: Vec<GeminiContent> = Vec::new();
        for msg in non_system {
            let (role, mut parts) = encode_gemini_message(msg, &call_names);
            if role == "model" {
                ensure_call_signature(&model, &mut parts);
            }
            if parts.is_empty() {
                continue;
            }
            if let Some(last) = contents.last_mut()
                && last.role == role
            {
                last.parts.extend(parts);
            } else {
                contents.push(GeminiContent { role, parts });
            }
        }

        let system_instruction = system_text.map(|text| GeminiContent {
            role: "user".to_string(),
            parts: vec![GeminiPart {
                text: Some(text),
                ..Default::default()
            }],
        });

        let mut tools: Vec<Value> = Vec::new();
        if !request.tools.is_empty() {
            let decls: Vec<GeminiFunctionDeclaration> = request
                .tools
                .iter()
                .map(encode_gemini_function_declaration)
                .collect();
            tools.push(json!({ "functionDeclarations": decls }));
        }
        let enable_search = self.google_search
            || request
                .server_tools
                .as_ref()
                .is_some_and(|st| st.web_search_enabled());
        if enable_search {
            tools.push(json!({ "google_search": {} }));
        }
        if request
            .server_tools
            .as_ref()
            .is_some_and(|st| st.url_context)
        {
            tools.push(json!({ "url_context": {} }));
        }
        if request
            .server_tools
            .as_ref()
            .is_some_and(|st| st.code_execution)
        {
            tools.push(json!({ "code_execution": {} }));
        }

        let has_server_tools = enable_search
            || request
                .server_tools
                .as_ref()
                .is_some_and(|st| st.url_context)
            || request
                .server_tools
                .as_ref()
                .is_some_and(|st| st.code_execution);

        let mut tool_config = if !request.tools.is_empty() {
            request.tool_choice.as_ref().map(encode_gemini_tool_choice)
        } else {
            None
        };
        if !request.tools.is_empty() && has_server_tools {
            tool_config
                .get_or_insert_with(GeminiToolConfig::default)
                .include_server_side_tool_invocations = Some(true);
        }

        let thinking_config = request
            .thinking
            .as_ref()
            .and_then(|t| gemini_thinking(&model, thinking, t));

        let generation_config = build_generation_config(request, thinking_config);

        let cached_content = request
            .prompt_cache
            .as_ref()
            .filter(|c| c.enabled)
            .and_then(|c| c.cached_content.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);

        Ok((
            model,
            GeminiGenerateContentRequest {
                contents,
                system_instruction,
                tools: if tools.is_empty() { None } else { Some(tools) },
                tool_config,
                generation_config,
                cached_content,
            },
        ))
    }

    #[cfg(test)]
    pub(crate) fn build_request_json(
        &self,
        request: &ChatRequest,
    ) -> Result<(String, Value), Error> {
        let model = request.resolve_model(&self.model)?.to_string();
        let body = self.request_json(request, self.thinking(request)?.choice())?;
        Ok((model, body))
    }

    fn request_json(&self, request: &ChatRequest, thinking: Choice) -> Result<Value, Error> {
        let (_, body) = self.request_body(request, thinking)?;
        let mut val = serde_json::to_value(body)?;
        merge_extra_body(&mut val, self.extra_body.as_ref());
        merge_extra_body(&mut val, request.extra_body.as_ref());
        // Sorted keys whatever `serde_json` features the build unified (#120).
        crate::canonical::canonicalize(&mut val);
        Ok(val)
    }
}

impl GatewayTarget for GeminiClient {}

impl Attach for GeminiClient {
    fn attach(&mut self, gateway: GatewayState) -> Result<(), Error> {
        if gateway.config.mode == AiGatewayMode::Compat {
            return Err(compat_needs_chat());
        }
        if self.project_id.is_some() {
            return Err(Error::InvalidConfig(
                "AI Gateway wrapping of Vertex AI is not supported".into(),
            ));
        }
        let current = normalize_base_url(&self.base_url, DEFAULT_GEMINI_BASE_URL);
        self.base_url = gateway.config.base_url(self.vendor, current, false)?;
        self.options.gateway = Some(gateway);
        Ok(())
    }
}

impl LlmClient for GeminiClient {
    async fn chat(&self, request: ChatRequest) -> Result<ChatResponse, Error> {
        let url = self.action_url(request.resolve_model(&self.model)?, "generateContent");
        let resp = self
            .thinking(&request)?
            .send(
                &self.options,
                |thinking| self.request_json(&request, thinking),
                |body| {
                    let post = self.http.post(&url).json(body);
                    self.apply_auth(post, request.client_identity.as_ref())
                },
            )
            .await?;
        let api_resp: GeminiGenerateContentResponse = resp.response.json().await?;
        parse_gemini_response(api_resp)
    }

    async fn chat_stream(&self, request: ChatRequest) -> Result<ChatStream, Error> {
        let url = self.action_url(request.resolve_model(&self.model)?, "streamGenerateContent");
        let resp = self
            .thinking(&request)?
            .send(
                &self.options,
                |thinking| self.request_json(&request, thinking),
                |body| {
                    let post = (self.http.post(&url).query(&[("alt", "sse")]))
                        .header("Accept", "text/event-stream")
                        .json(body);
                    self.apply_auth(post, request.client_identity.as_ref())
                },
            )
            .await?;
        let adjusted = resp.adjusted();
        let sse = parse_sse_stream(bytes_stream(resp.response));
        Ok(Sent::stream(adjusted, gemini_sse_to_events(sse)))
    }

    fn thinking_options(&self) -> ThinkingOptions {
        self.thinks_at(&self.model).thinking_options()
    }

    async fn list_models(&self) -> Result<Vec<String>, Error> {
        let models_url = self.models_url();
        let mut page_token: Option<String> = None;
        let mut models = Vec::new();
        let mut seen = HashSet::new();

        loop {
            let mut query = vec![("pageSize", "1000")];
            if let Some(token) = &page_token {
                query.push(("pageToken", token.as_str()));
            }

            let req_builder = self.apply_auth(self.http.get(&models_url).query(&query), None)?;
            let resp = send(req_builder, &self.options).await?;
            let page: GeminiListModelsResponse = resp.json().await?;

            for model in page.models.into_iter().chain(page.publisher_models) {
                let supports_generate = (model.supported_generation_methods.is_empty()
                    && model.supported_actions.is_empty())
                    || model
                        .supported_generation_methods
                        .iter()
                        .chain(model.supported_actions.iter())
                        .any(|a| a == "generateContent");
                if !supports_generate {
                    continue;
                }

                let model_id = model
                    .base_model_id
                    .filter(|id| !id.trim().is_empty())
                    .unwrap_or_else(|| {
                        model
                            .name
                            .rsplit('/')
                            .next()
                            .unwrap_or_default()
                            .to_string()
                    });
                let model_id = model_id.strip_prefix("models/").unwrap_or(&model_id).trim();
                if !model_id.is_empty() && seen.insert(model_id.to_string()) {
                    models.push(model_id.to_string());
                }
            }

            let Some(next) = page.next_page_token.filter(|t| !t.is_empty()) else {
                break;
            };
            if page_token.as_deref() == Some(next.as_str()) {
                break;
            }
            page_token = Some(next);
        }

        Ok(models)
    }
}

// --- Wire types ---

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GeminiGenerateContentRequest {
    contents: Vec<GeminiContent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    system_instruction: Option<GeminiContent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tools: Option<Vec<Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_config: Option<GeminiToolConfig>,
    #[serde(skip_serializing_if = "Option::is_none")]
    generation_config: Option<GeminiGenerationConfig>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cached_content: Option<String>,
}

mod codec;
mod stream;
#[cfg(test)]
mod tests;

pub(crate) use codec::takes_budget;
use codec::*;
use stream::*;
