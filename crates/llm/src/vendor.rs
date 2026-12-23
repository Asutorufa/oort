//! Vendor-specific rules shared by the wire protocol clients: default endpoints, headers,
//! authentication style, request guards and per-client options.
//!
//! [`Vendor`] stays orthogonal to the wire protocol; each client asks these helpers what its
//! vendor needs.

use reqwest::RequestBuilder;
use reqwest::header::HeaderMap;

use crate::Error;
use crate::gateway::GatewayState;
use crate::http::insert_header;
use crate::models::WireProtocol;
use crate::types::{ClientIdentity, ReasoningEffort, ServerToolConfig, Vendor};

pub const ZAI_BASE_URL: &str = "https://api.z.ai/api/paas/v4";
pub const ZAI_CN_BASE_URL: &str = "https://open.bigmodel.cn/api/paas/v4";
/// GLM OpenAI Responses API.
pub const ZAI_RESPONSES_BASE_URL: &str = "https://api.z.ai/api/v1";
pub const ZAI_CN_RESPONSES_BASE_URL: &str = "https://open.bigmodel.cn/api/v1";
/// GLM Coding Plan, OpenAI-compatible.
pub const ZAI_CODING_BASE_URL: &str = "https://api.z.ai/api/coding/paas/v4";
/// GLM Coding Plan, Anthropic-compatible.
pub const ZAI_ANTHROPIC_BASE_URL: &str = "https://api.z.ai/api/anthropic";
pub const ZAI_CN_ANTHROPIC_BASE_URL: &str = "https://open.bigmodel.cn/api/anthropic";
pub const XAI_BASE_URL: &str = "https://api.x.ai/v1";
pub const MINIMAX_BASE_URL: &str = "https://api.minimax.io/v1";
pub const MINIMAX_CN_BASE_URL: &str = "https://api.minimaxi.com/v1";
pub const MINIMAX_ANTHROPIC_BASE_URL: &str = "https://api.minimax.io/anthropic";
pub const MINIMAX_CN_ANTHROPIC_BASE_URL: &str = "https://api.minimaxi.com/anthropic";
pub const KIMI_BASE_URL: &str = "https://api.moonshot.ai/v1";
pub const KIMI_CN_BASE_URL: &str = "https://api.moonshot.cn/v1";
/// Kimi Coding (Anthropic- and OpenAI-compatible).
pub const KIMI_CODING_BASE_URL: &str = "https://api.kimi.com/coding";
pub const OPENCODE_ZEN_BASE_URL: &str = "https://opencode.ai/zen/v1";
pub const OPENCODE_GO_BASE_URL: &str = "https://opencode.ai/zen/go/v1";
pub const COMMAND_CODE_BASE_URL: &str = "https://api.commandcode.ai/provider/v1";

/// Azure v1 API base: `/responses` and `/chat/completions` are appended directly.
pub fn azure_v1_base_url(resource: &str) -> String {
    format!("https://{resource}.openai.azure.com/openai/v1")
}

/// Azure legacy deployment API base. Set [`ProviderOptions::api_version`] with it.
pub fn azure_deployment_base_url(resource: &str, deployment: &str) -> String {
    format!("https://{resource}.openai.azure.com/openai/deployments/{deployment}")
}

/// Cloudflare Workers AI, OpenAI-compatible.
pub fn workers_ai_base_url(account_id: &str) -> String {
    format!("https://api.cloudflare.com/client/v4/accounts/{account_id}/ai/v1")
}

/// Whether a Z.ai / GLM base URL targets the China (`bigmodel.cn`) endpoint.
pub(crate) fn is_zai_cn_base_url(base_url: &str) -> bool {
    reqwest::Url::parse(base_url)
        .ok()
        .and_then(|u| {
            u.host_str().map(|h| {
                let h = h.to_ascii_lowercase();
                h == "bigmodel.cn" || h.ends_with(".bigmodel.cn")
            })
        })
        .unwrap_or(false)
}

impl Vendor {
    /// The public (international) endpoint of this vendor for `protocol`, when it has a fixed one.
    pub fn default_base_url(self, protocol: WireProtocol) -> Option<&'static str> {
        use WireProtocol::{AnthropicMessages, OpenaiChat, OpenaiResponses};
        match (self, protocol) {
            (Self::Zai, OpenaiChat) => Some(ZAI_BASE_URL),
            (Self::Zai, OpenaiResponses) => Some(ZAI_RESPONSES_BASE_URL),
            (Self::Zai, AnthropicMessages) => Some(ZAI_ANTHROPIC_BASE_URL),
            (Self::Xai, OpenaiChat | OpenaiResponses) => Some(XAI_BASE_URL),
            (Self::Minimax, OpenaiChat) => Some(MINIMAX_BASE_URL),
            (Self::Minimax, AnthropicMessages) => Some(MINIMAX_ANTHROPIC_BASE_URL),
            (Self::Kimi, OpenaiChat) => Some(KIMI_BASE_URL),
            (Self::Kimi, AnthropicMessages) => Some(KIMI_CODING_BASE_URL),
            (Self::OpencodeZen, _) => Some(OPENCODE_ZEN_BASE_URL),
            (Self::OpencodeGo, _) => Some(OPENCODE_GO_BASE_URL),
            (Self::CommandCode, _) => Some(COMMAND_CODE_BASE_URL),
            _ => None,
        }
    }

    /// Vendors that authenticate every protocol with `Authorization: Bearer`.
    fn bearer_only(self) -> bool {
        matches!(
            self,
            Self::OpencodeZen | Self::OpencodeGo | Self::CommandCode
        )
    }
}

/// How the API key is sent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AuthStyle {
    /// What the vendor and protocol normally use (Azure: `api-key`).
    #[default]
    Default,
    /// `Authorization: Bearer` (e.g. a Microsoft Entra ID token for Azure).
    Bearer,
    /// `api-key` header.
    ApiKey,
}

/// MiniMax `service_tier`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceTier {
    Standard,
    Priority,
}

impl ServiceTier {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Priority => "priority",
        }
    }
}

/// Client-level settings beyond URL, key and model. Vendors ignore what does not apply.
#[derive(Debug, Clone, Default)]
pub struct ProviderOptions {
    pub identity: ClientIdentity,
    pub auth: AuthStyle,
    /// Command Code Zero Data Retention: sends `x-cmd-zdr: 1` and refuses server tools.
    pub zdr: bool,
    /// `?api-version=` query (Azure deployment API, or `preview` features on the v1 API).
    pub api_version: Option<String>,
    /// Azure / OpenAI Responses server-side compaction threshold in tokens.
    pub compact_threshold: Option<u32>,
    /// Azure web search tool type `web_search_preview` instead of `web_search`.
    pub web_search_preview: bool,
    /// Kimi legacy `builtin_function` `$web_search` when web search is enabled. The model
    /// answers with a `$web_search` tool call whose arguments the caller sends back unchanged
    /// as the tool result; no loop runs inside the client.
    pub kimi_builtin_web_search: bool,
    /// MiniMax service tier (never sent for M3.1-Flash).
    pub service_tier: Option<ServiceTier>,
    pub(crate) gateway: Option<GatewayState>,
}

impl ProviderOptions {
    /// Adds the API key. An empty key adds nothing, so a gateway holding the key (BYOK) works.
    pub(crate) fn authorize(
        &self,
        builder: RequestBuilder,
        vendor: Vendor,
        api_key: &str,
        anthropic: bool,
    ) -> RequestBuilder {
        if api_key.trim().is_empty() {
            return builder;
        }
        match self.auth {
            AuthStyle::Bearer => builder.bearer_auth(api_key),
            AuthStyle::ApiKey => builder.header("api-key", api_key),
            AuthStyle::Default if vendor.bearer_only() => builder.bearer_auth(api_key),
            AuthStyle::Default if anthropic => builder.header("x-api-key", api_key),
            AuthStyle::Default if vendor == Vendor::Azure => builder.header("api-key", api_key),
            AuthStyle::Default => builder.bearer_auth(api_key),
        }
    }

    /// Vendor identity and gateway headers, then the client's own headers (which win).
    pub(crate) fn headers(
        &self,
        vendor: Vendor,
        request_identity: Option<&ClientIdentity>,
        cache_key: Option<&str>,
        extra: &HeaderMap,
    ) -> Result<HeaderMap, Error> {
        let identity = self.identity.merged(request_identity);
        let mut headers = HeaderMap::new();
        let mut put = |name: &str, value: Option<&str>| -> Result<(), Error> {
            match value.map(str::trim).filter(|v| !v.is_empty()) {
                Some(v) => insert_header(&mut headers, name, v),
                None => Ok(()),
            }
        };
        match vendor {
            Vendor::Openrouter => {
                put("x-title", identity.app_name.as_deref())?;
                put("http-referer", identity.app_url.as_deref())?;
            }
            Vendor::OpencodeZen | Vendor::OpencodeGo => {
                put("x-opencode-session", identity.session_id.as_deref())?;
                put("x-opencode-project", identity.project_id.as_deref())?;
                put("x-opencode-client", identity.app_name.as_deref())?;
                put("x-opencode-request", identity.request_id.as_deref())?;
            }
            Vendor::Xai => {
                put(
                    "x-grok-conv-id",
                    identity.session_id.as_deref().or(cache_key),
                )?;
            }
            _ => {}
        }
        if let Some(gateway) = &self.gateway {
            gateway.config.insert_headers(&identity, &mut headers)?;
        }
        for (name, value) in extra {
            headers.insert(name.clone(), value.clone());
        }
        // Applied last: a custom header must not switch retention back on.
        if vendor == Vendor::CommandCode && self.zdr {
            insert_header(&mut headers, "x-cmd-zdr", "1")?;
        }
        Ok(headers)
    }

    /// Rejects server tool settings the provider would refuse (or must never receive).
    pub(crate) fn check_server_tools(
        &self,
        vendor: Vendor,
        server_tools: Option<&ServerToolConfig>,
    ) -> Result<(), Error> {
        let Some(st) = server_tools else {
            return Ok(());
        };
        st.validate()?;
        if vendor == Vendor::CommandCode {
            if !st.remote_mcp.is_empty() {
                return Err(Error::InvalidConfig(
                    "Command Code does not accept remote MCP servers".into(),
                ));
            }
            if self.zdr && !st.is_empty() {
                return Err(Error::InvalidConfig(
                    "Command Code Zero Data Retention allows client-executed tools only; \
                     disable server tools"
                        .into(),
                ));
            }
        }
        Ok(())
    }
}

/// Splits `url?query`, trimming the path's trailing slash.
pub(crate) fn split_query(url: &str) -> (&str, Option<&str>) {
    match url.split_once('?') {
        Some((path, query)) => (path.trim_end_matches('/'), Some(query)),
        None => (url, None),
    }
}

/// Re-attaches the base URL's query, adding `api-version` unless it already has one.
pub(crate) fn with_query(url: String, query: Option<&str>, api_version: Option<&str>) -> String {
    let mut parts: Vec<String> = query
        .filter(|q| !q.is_empty())
        .map(str::to_string)
        .into_iter()
        .collect();
    if let Some(version) = api_version.map(str::trim).filter(|v| !v.is_empty())
        && !query.is_some_and(|q| q.contains("api-version="))
    {
        parts.push(format!("api-version={version}"));
    }
    if parts.is_empty() {
        url
    } else {
        format!("{url}?{}", parts.join("&"))
    }
}

/// Last path segment of a model id, lowercased (`z-ai/GLM-5.3` -> `glm-5.3`).
pub(crate) fn model_name(model: &str) -> String {
    model
        .rsplit('/')
        .next()
        .unwrap_or(model)
        .to_ascii_lowercase()
}

/// Models that answer HTTP 400 when asked not to think: GLM-5.3 and MiniMax M3.1-Flash, on the
/// vendors that serve them.
pub(crate) fn forces_thinking(vendor: Vendor, model: &str) -> bool {
    let name = model_name(model);
    let hosted = matches!(
        vendor,
        Vendor::CommandCode | Vendor::OpencodeZen | Vendor::OpencodeGo
    );
    ((vendor == Vendor::Zai || hosted) && name.starts_with("glm-5.3"))
        || ((vendor == Vendor::Minimax || hosted) && is_minimax_flash(model))
}

pub(crate) fn is_minimax_flash(model: &str) -> bool {
    model_name(model).starts_with("minimax-m3.1-flash")
}

/// MiniMax rejects `top_p` outside `(0, 1]`.
pub(crate) fn minimax_top_p(top_p: Option<f32>) -> Option<f32> {
    top_p.filter(|p| *p > 0.0).map(|p| p.min(1.0))
}

/// The wire value of an effort level, mapped to one the vendor accepts.
pub(crate) fn effort_str(vendor: Vendor, effort: ReasoningEffort) -> &'static str {
    use ReasoningEffort::{High, Low, Max, Medium, XHigh};
    match vendor {
        Vendor::Zai => match effort {
            Low => "low",
            Medium | High => "high",
            XHigh | Max => "max",
        },
        Vendor::Minimax => match effort {
            Low => "low",
            Medium => "medium",
            High => "high",
            XHigh => "xhigh",
            Max => "max",
        },
        Vendor::Openai | Vendor::Azure | Vendor::Openrouter => match effort {
            Low => "low",
            Medium => "medium",
            High => "high",
            XHigh | Max => "xhigh",
        },
        _ => match effort {
            Low => "low",
            Medium => "medium",
            High | XHigh | Max => "high",
        },
    }
}

/// [`effort_str`] for the Responses API, where GPT-6 models have a level above `xhigh`; Chat
/// Completions rejects it.
pub(crate) fn responses_effort(
    vendor: Vendor,
    model: &str,
    effort: ReasoningEffort,
) -> &'static str {
    let gpt6 =
        matches!(vendor, Vendor::Openai | Vendor::Azure) && model_name(model).starts_with("gpt-6");
    match effort {
        ReasoningEffort::Max if gpt6 => "max",
        e => effort_str(vendor, e),
    }
}
