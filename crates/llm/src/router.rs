//! One client for providers that serve different models over different wire protocols
//! (OpenCode Zen / Go, Command Code, GLM Coding Plan).
//!
//! The protocol of a model comes from `GET /models` (`supported_endpoints`) when the provider
//! says, and from the model's name otherwise. The list is fetched on the first request and kept
//! in memory; [`RoutedClient::refresh_models`] fetches it again.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use futures_util::StreamExt;
use reqwest::Client as HttpClient;
use reqwest::header::HeaderMap;
use serde_json::Value;

use crate::Error;
use crate::anthropic::AnthropicClient;
use crate::client::{ChatStream, LlmClient};
use crate::http::insert_header;
use crate::models::{ModelInfo, WireProtocol};
use crate::openai::{OpenAIClient, fetch_openai_models, model_ids};
use crate::openai_responses::OpenAIResponsesClient;
use crate::thinking::ThinkingOptions;
use crate::types::{ChatRequest, ChatResponse, ClientIdentity, StreamEvent, Usage, Vendor};
use crate::vendor::{ProviderOptions, ZAI_ANTHROPIC_BASE_URL, ZAI_CODING_BASE_URL, model_name};

/// Model id -> the protocols the provider lists for it.
type Catalog = HashMap<String, Vec<WireProtocol>>;

/// Mixed-API router.
///
/// Reports usage the OpenAI way whatever the protocol: `input_tokens` includes cache reads and
/// writes.
#[derive(Debug, Clone)]
pub struct RoutedClient {
    vendor: Vendor,
    api_key: String,
    model: String,
    base_url: String,
    anthropic_base_url: Option<String>,
    http: HttpClient,
    extra_body: Option<Value>,
    extra_headers: Vec<(String, String)>,
    options: ProviderOptions,
    forced: Option<WireProtocol>,
    catalog: Arc<RwLock<Option<Catalog>>>,
}

enum Target {
    Chat(OpenAIClient),
    Responses(OpenAIResponsesClient),
    Messages(AnthropicClient),
}

/// The protocol a model's name suggests.
fn protocol_by_name(model: &str) -> WireProtocol {
    let name = model_name(model);
    if model.eq_ignore_ascii_case("typesafe/jev") {
        WireProtocol::SystemOne
    } else if name.starts_with("claude") {
        WireProtocol::AnthropicMessages
    } else if name.starts_with("gpt-") || name.starts_with("codex") {
        WireProtocol::OpenaiResponses
    } else {
        WireProtocol::OpenaiChat
    }
}

impl RoutedClient {
    /// A router for `vendor` at its public endpoint (empty for other vendors: set one).
    pub fn new(vendor: Vendor, api_key: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            vendor,
            api_key: api_key.into(),
            model: model.into(),
            base_url: vendor
                .default_base_url(WireProtocol::OpenaiChat)
                .unwrap_or_default()
                .to_string(),
            anthropic_base_url: None,
            http: HttpClient::new(),
            extra_body: None,
            extra_headers: Vec::new(),
            options: ProviderOptions::default(),
            forced: None,
            catalog: Arc::default(),
        }
    }

    /// GLM Coding Plan: OpenAI- and Anthropic-compatible endpoints under different URLs.
    /// Uses Chat Completions unless [`Self::with_protocol`] says otherwise.
    pub fn zai_coding(api_key: impl Into<String>, model: impl Into<String>) -> Self {
        let mut client = Self::new(Vendor::Zai, api_key, model);
        client.base_url = ZAI_CODING_BASE_URL.to_string();
        client.anthropic_base_url = Some(ZAI_ANTHROPIC_BASE_URL.to_string());
        client
    }

    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self.catalog = Arc::default();
        self
    }

    /// Base URL for `/messages` when it differs from [`Self::with_base_url`].
    pub fn with_anthropic_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.anthropic_base_url = Some(base_url.into());
        self
    }

    pub fn with_http_client(mut self, http: HttpClient) -> Self {
        self.http = http;
        self
    }

    pub fn with_extra_body(mut self, extra_body: Option<Value>) -> Self {
        self.extra_body = extra_body;
        self
    }

    pub fn with_header(mut self, name: &str, value: &str) -> Result<Self, Error> {
        insert_header(&mut HeaderMap::new(), name, value)?;
        self.extra_headers
            .push((name.to_string(), value.to_string()));
        Ok(self)
    }

    pub fn with_options(mut self, options: ProviderOptions) -> Self {
        self.options = options;
        self
    }

    pub fn with_identity(mut self, identity: ClientIdentity) -> Self {
        self.options.identity = identity;
        self
    }

    /// Always use `protocol` instead of choosing per model.
    pub fn with_protocol(mut self, protocol: WireProtocol) -> Self {
        self.forced = Some(protocol);
        self
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    pub fn set_model(&mut self, model: impl Into<String>) {
        self.model = model.into();
    }

    fn header_map(&self) -> Result<HeaderMap, Error> {
        let mut headers = HeaderMap::new();
        for (name, value) in &self.extra_headers {
            insert_header(&mut headers, name, value)?;
        }
        Ok(headers)
    }

    /// Fetches `GET {base_url}/models` and caches what it says about protocols.
    pub async fn refresh_models(&self) -> Result<Vec<ModelInfo>, Error> {
        let models = fetch_openai_models(
            &self.http,
            &self.base_url,
            &self.api_key,
            &self.header_map()?,
            self.vendor,
            &self.options,
        )
        .await?;
        let map = models
            .iter()
            .map(|m| (m.id.clone(), m.supported_endpoints.clone()))
            .collect();
        if let Ok(mut catalog) = self.catalog.write() {
            *catalog = Some(map);
        }
        Ok(models)
    }

    /// The protocol `model` is sent over, from the cached model list and the name.
    pub fn protocol_for(&self, model: &str) -> Result<WireProtocol, Error> {
        let by_name = protocol_by_name(model);
        let listed = self
            .catalog
            .read()
            .ok()
            .and_then(|c| c.as_ref().and_then(|m| m.get(model).cloned()))
            .unwrap_or_default();
        let chosen = match self.forced {
            Some(forced) => forced,
            None if listed.is_empty() || listed.contains(&by_name) => by_name,
            // `listed` is sorted: chat, responses, messages.
            None => listed[0],
        };
        if chosen == WireProtocol::SystemOne {
            return Err(Error::InvalidConfig(format!(
                "model '{model}' only serves /systemone, a non-streaming judgement API that is \
                 not a chat protocol"
            )));
        }
        Ok(chosen)
    }

    async fn target(&self, request: &ChatRequest) -> Result<Target, Error> {
        let model = request.resolve_model(&self.model)?;
        let unread = self.catalog.read().is_ok_and(|c| c.is_none());
        if self.forced.is_none()
            && unread
            && let Err(error) = self.refresh_models().await
        {
            tracing::warn!(%error, "model list unavailable; choosing protocols by model name");
            // Do not ask again before every request.
            if let Ok(mut catalog) = self.catalog.write() {
                catalog.get_or_insert_with(HashMap::new);
            }
        }
        self.target_over(self.protocol_for(model)?)
    }

    fn target_over(&self, protocol: WireProtocol) -> Result<Target, Error> {
        macro_rules! configure {
            ($client:expr, $base:expr) => {{
                let mut c = $client
                    .with_vendor(self.vendor)
                    .with_base_url($base)
                    .with_http_client(self.http.clone())
                    .with_extra_body(self.extra_body.clone())
                    .with_options(self.options.clone());
                for (name, value) in &self.extra_headers {
                    c = c.with_header(name, value)?;
                }
                c
            }};
        }
        let (key, model) = (self.api_key.clone(), self.model.clone());
        Ok(match protocol {
            WireProtocol::OpenaiChat => Target::Chat(configure!(
                OpenAIClient::new(key, model),
                self.base_url.clone()
            )),
            WireProtocol::OpenaiResponses => Target::Responses(configure!(
                OpenAIResponsesClient::new(key, model),
                self.base_url.clone()
            )),
            WireProtocol::AnthropicMessages => Target::Messages(configure!(
                AnthropicClient::new(key, model),
                self.anthropic_base_url
                    .clone()
                    .unwrap_or_else(|| self.base_url.clone())
            )),
            WireProtocol::Gemini | WireProtocol::SystemOne => {
                return Err(Error::InvalidConfig(format!(
                    "{protocol:?} is not routed by this client"
                )));
            }
        })
    }
}

/// Anthropic leaves cached tokens out of `input_tokens`; add them back.
fn inclusive(mut usage: Usage) -> Usage {
    let cached = usage.cache_read_tokens.unwrap_or(0) + usage.cache_creation_tokens.unwrap_or(0);
    usage.input_tokens = usage.input_tokens.saturating_add(cached);
    usage.total_tokens = Some(usage.input_tokens.saturating_add(usage.output_tokens));
    usage
}

impl LlmClient for RoutedClient {
    async fn chat(&self, request: ChatRequest) -> Result<ChatResponse, Error> {
        match self.target(&request).await? {
            Target::Chat(c) => c.chat(request).await,
            Target::Responses(c) => c.chat(request).await,
            Target::Messages(c) => {
                let mut response = c.chat(request).await?;
                response.usage = response.usage.map(inclusive);
                Ok(response)
            }
        }
    }

    async fn chat_stream(&self, request: ChatRequest) -> Result<ChatStream, Error> {
        match self.target(&request).await? {
            Target::Chat(c) => c.chat_stream(request).await,
            Target::Responses(c) => c.chat_stream(request).await,
            Target::Messages(c) => {
                let stream = c.chat_stream(request).await?;
                Ok(Box::pin(stream.map(|event| {
                    event.map(|e| match e {
                        StreamEvent::Usage(u) => StreamEvent::Usage(inclusive(u)),
                        other => other,
                    })
                })))
            }
        }
    }

    async fn list_models(&self) -> Result<Vec<String>, Error> {
        Ok(model_ids(self.refresh_models().await?))
    }

    async fn list_model_info(&self) -> Result<Vec<ModelInfo>, Error> {
        self.refresh_models().await
    }

    fn thinking_options(&self) -> ThinkingOptions {
        let protocol = self.protocol_for(&self.model);
        match protocol.and_then(|p| self.target_over(p)) {
            Ok(Target::Chat(c)) => c.thinking_options(),
            Ok(Target::Responses(c)) => c.thinking_options(),
            Ok(Target::Messages(c)) => c.thinking_options(),
            Err(_) => ThinkingOptions::default(),
        }
    }
}
