//! Cloudflare AI Gateway as a wrapper around any wire protocol client.
//!
//! ```no_run
//! # use oort_llm::{AiGatewayConfig, CloudflareAiGatewayClient, OpenAIClient};
//! let config = AiGatewayConfig::new("account", "gateway").with_gateway_token("cf-token");
//! // An empty upstream key means the gateway holds it (BYOK).
//! let client = CloudflareAiGatewayClient::new(OpenAIClient::new("", "gpt-5.1"), config)?;
//! # Ok::<(), oort_llm::Error>(())
//! ```

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use reqwest::header::HeaderMap;
use serde_json::Value;

use crate::Error;
use crate::client::{ChatStream, LlmClient};
use crate::http::insert_header;
use crate::models::ModelInfo;
use crate::thinking::ThinkingOptions;
use crate::types::{ChatRequest, ChatResponse, ClientIdentity, Vendor};

pub const DEFAULT_AI_GATEWAY_URL: &str = "https://gateway.ai.cloudflare.com";

/// Which gateway endpoint is used.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AiGatewayMode {
    /// `/v1/{account}/{gateway}/{provider}`: the upstream's own wire protocol.
    #[default]
    ProviderNative,
    /// `/v1/{account}/{gateway}/compat`: OpenAI Chat Completions with `{provider}/{model}`.
    Compat,
}

/// Settings of one AI Gateway.
#[derive(Clone, Default)]
pub struct AiGatewayConfig {
    pub account_id: String,
    pub gateway_id: String,
    pub mode: AiGatewayMode,
    /// Provider slug; inferred from the upstream vendor when unset.
    pub upstream_slug: Option<String>,
    /// Path after the slug, replacing the inferred one (e.g. `{resource}/{deployment}`).
    pub upstream_path: Option<String>,
    /// Scheme and host, [`DEFAULT_AI_GATEWAY_URL`] when unset.
    pub endpoint: Option<String>,
    /// `cf-aig-authorization` for an Authenticated Gateway.
    pub gateway_token: Option<String>,
    /// `cf-aig-metadata` (merged with [`ClientIdentity::metadata`], which wins).
    pub metadata: BTreeMap<String, Value>,
    /// `cf-aig-cache-ttl` in seconds.
    pub cache_ttl: Option<u64>,
    /// `cf-aig-skip-cache`.
    pub skip_cache: bool,
    /// `cf-aig-cache-key`.
    pub cache_key: Option<String>,
    /// `cf-aig-collect-log`.
    pub collect_log: Option<bool>,
    /// `cf-aig-custom-cost`.
    pub custom_cost: Option<Value>,
    /// `cf-aig-max-attempts`.
    pub max_attempts: Option<u32>,
    /// `cf-aig-retry-delay` in milliseconds.
    pub retry_delay_ms: Option<u64>,
    /// `cf-aig-backoff` (`constant`, `linear`, `exponential`).
    pub backoff: Option<String>,
    /// `cf-aig-request-timeout` in milliseconds.
    pub request_timeout_ms: Option<u64>,
    /// `cf-aig-no-wholesale`.
    pub no_wholesale: bool,
}

impl std::fmt::Debug for AiGatewayConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AiGatewayConfig")
            .field("account_id", &self.account_id)
            .field("gateway_id", &self.gateway_id)
            .field("mode", &self.mode)
            .field("upstream_slug", &self.upstream_slug)
            .field("gateway_token", &self.gateway_token.as_ref().map(|_| "***"))
            .finish_non_exhaustive()
    }
}

impl AiGatewayConfig {
    pub fn new(account_id: impl Into<String>, gateway_id: impl Into<String>) -> Self {
        Self {
            account_id: account_id.into(),
            gateway_id: gateway_id.into(),
            ..Default::default()
        }
    }

    pub fn with_mode(mut self, mode: AiGatewayMode) -> Self {
        self.mode = mode;
        self
    }

    pub fn with_upstream_slug(mut self, slug: impl Into<String>) -> Self {
        self.upstream_slug = Some(slug.into());
        self
    }

    pub fn with_gateway_token(mut self, token: impl Into<String>) -> Self {
        self.gateway_token = Some(token.into());
        self
    }

    /// Cloudflare's provider slug for a vendor, when the gateway has one.
    pub fn default_slug(vendor: Vendor) -> Option<&'static str> {
        match vendor {
            Vendor::Openai => Some("openai"),
            Vendor::Anthropic => Some("anthropic"),
            Vendor::Gemini => Some("google-ai-studio"),
            Vendor::Deepseek => Some("deepseek"),
            Vendor::Openrouter => Some("openrouter"),
            Vendor::Xai => Some("grok"),
            Vendor::Azure => Some("azure-openai"),
            Vendor::CloudflareWorkersAi => Some("workers-ai"),
            _ => None,
        }
    }

    pub(crate) fn slug(&self, vendor: Vendor) -> Result<String, Error> {
        self.upstream_slug
            .clone()
            .or_else(|| Self::default_slug(vendor).map(str::to_string))
            .ok_or_else(|| {
                Error::InvalidConfig(format!(
                    "AI Gateway has no default provider slug for vendor `{}`; set upstream_slug",
                    vendor.as_str()
                ))
            })
    }

    /// The base URL a client appends its endpoint path to.
    pub(crate) fn base_url(
        &self,
        vendor: Vendor,
        upstream_base: &str,
        anthropic_client: bool,
    ) -> Result<String, Error> {
        if self.account_id.trim().is_empty() || self.gateway_id.trim().is_empty() {
            return Err(Error::InvalidConfig(
                "AI Gateway needs an account id and a gateway id".into(),
            ));
        }
        let root = self
            .endpoint
            .as_deref()
            .unwrap_or(DEFAULT_AI_GATEWAY_URL)
            .trim_end_matches('/');
        let root = format!("{root}/v1/{}/{}", self.account_id, self.gateway_id);
        if self.mode == AiGatewayMode::Compat {
            return Ok(format!("{root}/compat"));
        }
        let slug = self.slug(vendor)?;
        let path = match &self.upstream_path {
            Some(path) => path.trim_matches('/').to_string(),
            None => match slug.as_str() {
                "azure-openai" => azure_path(upstream_base)?,
                "grok" | "xai" | "openrouter" | "workers-ai" => "v1".to_string(),
                "google-ai-studio" => "v1beta".to_string(),
                // The Anthropic client appends `/v1/messages` itself.
                "anthropic" if !anthropic_client => "v1".to_string(),
                _ => String::new(),
            },
        };
        Ok(if path.is_empty() {
            format!("{root}/{slug}")
        } else {
            format!("{root}/{slug}/{path}")
        })
    }

    pub(crate) fn insert_headers(
        &self,
        identity: &ClientIdentity,
        headers: &mut HeaderMap,
    ) -> Result<(), Error> {
        let mut put = |name: &str, value: String| insert_header(headers, name, &value);
        if let Some(token) = self.gateway_token.as_deref().filter(|t| !t.is_empty()) {
            put("cf-aig-authorization", format!("Bearer {token}"))?;
        }
        let mut metadata = self.metadata.clone();
        metadata.extend(identity.metadata.clone());
        if !metadata.is_empty() {
            put(
                "cf-aig-metadata",
                ascii_json(&crate::canonical::canonical(serde_json::to_value(
                    metadata,
                )?)),
            )?;
        }
        if let Some(ttl) = self.cache_ttl {
            put("cf-aig-cache-ttl", ttl.to_string())?;
        }
        if self.skip_cache {
            put("cf-aig-skip-cache", "true".into())?;
        }
        if let Some(key) = &self.cache_key {
            put("cf-aig-cache-key", key.clone())?;
        }
        if let Some(collect) = self.collect_log {
            put("cf-aig-collect-log", collect.to_string())?;
        }
        if let Some(cost) = &self.custom_cost {
            put("cf-aig-custom-cost", ascii_json(cost))?;
        }
        if let Some(n) = self.max_attempts {
            put("cf-aig-max-attempts", n.to_string())?;
        }
        if let Some(ms) = self.retry_delay_ms {
            put("cf-aig-retry-delay", ms.to_string())?;
        }
        if let Some(backoff) = &self.backoff {
            put("cf-aig-backoff", backoff.clone())?;
        }
        if let Some(ms) = self.request_timeout_ms {
            put("cf-aig-request-timeout", ms.to_string())?;
        }
        if self.no_wholesale {
            put("cf-aig-no-wholesale", "true".into())?;
        }
        Ok(())
    }
}

/// `{resource}/{deployment}` from an Azure deployment base URL.
fn azure_path(upstream_base: &str) -> Result<String, Error> {
    let url = url::Url::parse(upstream_base)?;
    let resource = url
        .host_str()
        .and_then(|h| h.strip_suffix(".openai.azure.com"));
    let deployment = url
        .path_segments()
        .and_then(|mut s| s.find(|p| *p == "deployments").and_then(|_| s.next()));
    match (resource, deployment) {
        (Some(r), Some(d)) if !d.is_empty() => Ok(format!("{r}/{d}")),
        _ => Err(Error::InvalidConfig(
            "AI Gateway needs an Azure deployment base URL, or set upstream_path".into(),
        )),
    }
}

/// JSON with non-ASCII characters escaped, so it fits in a header value.
fn ascii_json(value: &Value) -> String {
    let mut out = String::new();
    for c in value.to_string().chars() {
        if c.is_ascii() && c != '\u{7f}' {
            out.push(c);
        } else {
            let mut units = [0u16; 2];
            for unit in c.encode_utf16(&mut units) {
                out.push_str(&format!("\\u{unit:04x}"));
            }
        }
    }
    out
}

/// What the gateway reported about a response.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AiGatewayResponseMeta {
    /// `cf-aig-cache-status`.
    pub cache_status: Option<String>,
    /// `cf-aig-log-id`.
    pub log_id: Option<String>,
    /// `cf-aig-request-id`.
    pub request_id: Option<String>,
    /// `cf-aig-step` (which fallback step answered).
    pub step: Option<String>,
    /// `cf-aig-dlp`.
    pub dlp: Option<String>,
}

impl AiGatewayResponseMeta {
    pub fn from_headers(headers: &HeaderMap) -> Self {
        let get = |name: &str| {
            headers
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string)
        };
        Self {
            cache_status: get("cf-aig-cache-status"),
            log_id: get("cf-aig-log-id"),
            request_id: get("cf-aig-request-id"),
            step: get("cf-aig-step"),
            dlp: get("cf-aig-dlp"),
        }
    }
}

/// Items clients need that outside code can neither name nor implement.
mod sealed {
    use super::*;

    /// A gateway attached to a client.
    #[derive(Debug, Clone)]
    pub struct GatewayState {
        pub(crate) config: Arc<AiGatewayConfig>,
        pub(crate) last: Arc<Mutex<Option<AiGatewayResponseMeta>>>,
    }

    impl GatewayState {
        pub(crate) fn new(config: AiGatewayConfig) -> Self {
            Self {
                config: Arc::new(config),
                last: Arc::default(),
            }
        }

        pub(crate) fn record(&self, headers: &HeaderMap) {
            let meta = AiGatewayResponseMeta::from_headers(headers);
            tracing::debug!(
                cache_status = meta.cache_status.as_deref(),
                log_id = meta.log_id.as_deref(),
                request_id = meta.request_id.as_deref(),
                step = meta.step.as_deref(),
                dlp = meta.dlp.as_deref(),
                "AI Gateway response"
            );
            if let Ok(mut last) = self.last.lock() {
                *last = Some(meta);
            }
        }
    }

    pub trait Attach {
        fn attach(&mut self, gateway: GatewayState) -> Result<(), Error>;
    }
}
pub(crate) use sealed::{Attach, GatewayState};

/// Clients that can be routed through AI Gateway (every client in this crate with a fixed
/// upstream; the mixed-API [`crate::RoutedClient`] is not one).
pub trait GatewayTarget: LlmClient + Attach {}

/// Any [`GatewayTarget`] sent through Cloudflare AI Gateway.
#[derive(Debug, Clone)]
pub struct CloudflareAiGatewayClient<C> {
    inner: C,
    state: GatewayState,
}

impl<C: GatewayTarget> CloudflareAiGatewayClient<C> {
    /// Rewrites the client's base URL and adds the `cf-aig-*` headers.
    pub fn new(mut inner: C, config: AiGatewayConfig) -> Result<Self, Error> {
        let state = GatewayState::new(config);
        inner.attach(state.clone())?;
        Ok(Self { inner, state })
    }

    pub fn inner(&self) -> &C {
        &self.inner
    }

    /// Headers of the most recent response (of any request made with this client).
    pub fn last_response_meta(&self) -> Option<AiGatewayResponseMeta> {
        self.state.last.lock().ok().and_then(|m| m.clone())
    }
}

impl<C: GatewayTarget> LlmClient for CloudflareAiGatewayClient<C> {
    async fn chat(&self, request: ChatRequest) -> Result<ChatResponse, Error> {
        self.inner.chat(request).await
    }

    async fn chat_stream(&self, request: ChatRequest) -> Result<ChatStream, Error> {
        self.inner.chat_stream(request).await
    }

    async fn list_models(&self) -> Result<Vec<String>, Error> {
        self.inner.list_models().await
    }

    async fn list_model_info(&self) -> Result<Vec<ModelInfo>, Error> {
        self.inner.list_model_info().await
    }

    fn thinking_options(&self) -> ThinkingOptions {
        self.inner.thinking_options()
    }
}
