//! What Oort knows and models.dev does not: how its vendor names map to models.dev providers, the
//! endpoints models.dev leaves out, and which providers Oort can talk to at all.
//!
//! Only additions: a value the catalog has wins over one here.

use crate::{Catalog, Model, Provider};

/// Vendors with a preset, a [`provider_id`] and rules of their own in Oort.
pub const BUILTIN_VENDORS: [&str; 17] = [
    "openai",
    "anthropic",
    "gemini",
    "deepseek",
    "openrouter",
    "qwen",
    "ollama",
    "custom",
    "zai",
    "xai",
    "minimax",
    "kimi",
    "opencode_zen",
    "opencode_go",
    "command_code",
    "azure",
    "cloudflare_workers_ai",
];

/// Built-in vendors that models.dev does not list. A test fails when it starts to: they then
/// belong in [`provider_id`].
pub const EXTRA_PROVIDERS: [&str; 1] = ["ollama"];

/// models.dev providers that a built-in vendor covers.
const COVERED: [&str; 26] = [
    "openai",
    "anthropic",
    "google",
    "deepseek",
    "openrouter",
    "alibaba",
    "alibaba-cn",
    "ollama-cloud",
    "zai",
    "zai-coding-plan",
    "zhipuai",
    "zhipuai-coding-plan",
    "xai",
    "minimax",
    "minimax-cn",
    "minimax-coding-plan",
    "minimax-cn-coding-plan",
    "moonshotai",
    "moonshotai-cn",
    "kimi-code-plan-cn",
    "kimi-code-plan-global",
    "opencode",
    "opencode-go",
    "commandcode",
    "azure",
    "cloudflare-workers-ai",
];

/// OpenAI-compatible endpoints of providers whose SDK package hardcodes them.
const ENDPOINTS: [(&str, &str); 7] = [
    ("cerebras", "https://api.cerebras.ai/v1"),
    ("cohere", "https://api.cohere.ai/compatibility/v1"),
    ("deepinfra", "https://api.deepinfra.com/v1/openai"),
    ("groq", "https://api.groq.com/openai/v1"),
    ("mistral", "https://api.mistral.ai/v1"),
    ("perplexity", "https://api.perplexity.ai"),
    ("togetherai", "https://api.together.ai/v1"),
];

/// The host of a URL, lowercase.
fn host(url: &str) -> Option<String> {
    let rest = url.trim().split_once("://")?.1;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.rsplit('@').next()?;
    let host = match host.strip_prefix('[') {
        Some(v6) => v6.split(']').next()?,
        None => host.split(':').next()?,
    };
    Some(host.to_ascii_lowercase())
}

fn on(host: &str, domain: &str) -> bool {
    host == domain
        || host
            .strip_suffix(domain)
            .is_some_and(|sub| sub.ends_with('.'))
}

/// The models.dev provider behind an Oort vendor. The endpoint tells regions and plans apart,
/// which have their own prices. A vendor that is not built in is a models.dev id already.
pub fn provider_id<'a>(vendor: &'a str, base_url: Option<&str>) -> Option<&'a str> {
    let url = base_url.unwrap_or_default().to_ascii_lowercase();
    let host = host(&url).unwrap_or_default();
    let coding = url.contains("/coding");
    Some(match vendor {
        "gemini" => "google",
        "zai" => match (on(&host, "bigmodel.cn"), coding) {
            (false, false) => "zai",
            (false, true) => "zai-coding-plan",
            (true, false) => "zhipuai",
            (true, true) => "zhipuai-coding-plan",
        },
        "kimi" if on(&host, "moonshot.cn") => "moonshotai-cn",
        "kimi" if on(&host, "kimi.com") => "kimi-code-plan-cn",
        "kimi" if on(&host, "kimi.ai") => "kimi-code-plan-global",
        "kimi" => "moonshotai",
        "minimax" if on(&host, "minimaxi.com") || on(&host, "minimax.cn") => "minimax-cn",
        "qwen" if on(&host, "dashscope-intl.aliyuncs.com") => "alibaba",
        "qwen" => "alibaba-cn",
        "opencode_zen" => "opencode",
        "opencode_go" => "opencode-go",
        "command_code" => "commandcode",
        "cloudflare_workers_ai" => "cloudflare-workers-ai",
        "ollama" if on(&host, "ollama.com") => "ollama-cloud",
        "ollama" | "custom" | "" => return None,
        same => same,
    })
}

/// The wire protocols of Oort's clients.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    OpenaiResponses,
    OpenaiChat,
    Anthropic,
    Gemini,
}

/// A models.dev provider that can be used without a built-in preset.
#[derive(Debug, Clone, PartialEq)]
pub struct CatalogVendor<'a> {
    pub provider: &'a Provider,
    pub base_url: &'a str,
    /// The recommended one first.
    pub protocols: &'static [Protocol],
}

/// `ollama`, `Ollama` and `o_llama` are one name.
fn squash(id: &str) -> String {
    id.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Whether requests may go to `url` as it is: no `${PLACEHOLDER}`, and encrypted unless local.
fn usable(url: &str) -> bool {
    let local =
        || host(url).is_some_and(|h| h == "localhost" || h == "::1" || h.starts_with("127."));
    !url.contains("${") && (url.starts_with("https://") || (url.starts_with("http://") && local()))
}

fn vendor(p: &Provider) -> Option<CatalogVendor<'_>> {
    use Protocol::{Anthropic, Gemini, OpenaiChat, OpenaiResponses};
    let added = ENDPOINTS.iter().find(|(id, _)| *id == p.id);
    let protocols: &[Protocol] = match (p.npm.as_deref(), added) {
        (Some("@ai-sdk/openai-compatible"), _) => &[OpenaiChat],
        (Some("@ai-sdk/openai"), _) => &[OpenaiResponses, OpenaiChat],
        (Some("@ai-sdk/anthropic"), _) => &[Anthropic],
        (Some("@ai-sdk/google"), _) => &[Gemini],
        // A package of its own: only with an endpoint known to be compatible.
        (_, Some(_)) => &[OpenaiChat],
        _ => return None,
    };
    let base_url = p
        .api
        .as_deref()
        .or(added.map(|(_, url)| *url))
        .filter(|url| usable(url))?;
    Some(CatalogVendor {
        provider: p,
        base_url,
        protocols,
    })
}

impl Catalog {
    /// The providers beyond the built-in vendors, by name.
    pub fn vendors(&self) -> Vec<CatalogVendor<'_>> {
        let builtin = BUILTIN_VENDORS.map(squash);
        let mut out: Vec<_> = self
            .providers()
            .filter(|p| !COVERED.contains(&p.id.as_str()) && !builtin.contains(&squash(&p.id)))
            .filter_map(vendor)
            .collect();
        out.sort_by_cached_key(|v| v.provider.name.to_lowercase());
        out
    }
}

impl Provider {
    /// A model to start with: the newest one that can use tools.
    pub fn suggested_model(&self) -> Option<&Model> {
        self.models
            .values()
            .filter(|m| m.tool_call && m.status.is_none())
            .max_by(|a, b| a.release_date.cmp(&b.release_date))
    }
}
