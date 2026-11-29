//! Model metadata from `GET /models`.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Wire protocol an endpoint speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WireProtocol {
    /// `/chat/completions`.
    OpenaiChat,
    /// `/responses`.
    OpenaiResponses,
    /// `/messages`.
    AnthropicMessages,
    /// `generateContent`.
    Gemini,
    /// Command Code `/systemone`: a non-streaming judgement API, not chat. Not supported.
    SystemOne,
}

impl WireProtocol {
    /// Reads an endpoint as listed in `supported_endpoints` (path or name).
    pub fn parse_endpoint(endpoint: &str) -> Option<Self> {
        let e = endpoint.trim().trim_matches('/').to_ascii_lowercase();
        let e = e.strip_prefix("v1/").unwrap_or(&e);
        match e {
            "chat/completions" | "chat_completions" | "openai" => Some(Self::OpenaiChat),
            "responses" | "openai_responses" | "openai-response" => Some(Self::OpenaiResponses),
            "messages" | "anthropic" | "anthropic_messages" => Some(Self::AnthropicMessages),
            "systemone" => Some(Self::SystemOne),
            _ => None,
        }
    }
}

/// A model a provider offers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelInfo {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owned_by: Option<String>,
    /// Empty when the provider does not say.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub supported_endpoints: Vec<WireProtocol>,
    /// The provider's entry as received.
    #[serde(default)]
    pub raw: Value,
}

impl ModelInfo {
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            ..Default::default()
        }
    }

    fn from_value(raw: &Value, name_first: bool) -> Option<Self> {
        let text = |key: &str| {
            raw.get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        };
        let id = if name_first {
            text("name").or_else(|| text("id"))
        } else {
            text("id").or_else(|| text("name"))
        }?;
        let mut supported_endpoints: Vec<WireProtocol> = raw
            .get("supported_endpoints")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter_map(WireProtocol::parse_endpoint)
            .collect();
        supported_endpoints.sort();
        supported_endpoints.dedup();
        Some(Self {
            id: id.to_string(),
            owned_by: text("owned_by").map(str::to_string),
            supported_endpoints,
            raw: raw.clone(),
        })
    }
}

/// Reads `{ "data": [...] }` (OpenAI shape) or `{ "result": [...] }` (Cloudflare, where `name`
/// is the model id and `id` a UUID).
pub(crate) fn parse_model_list(body: &Value) -> Vec<ModelInfo> {
    let (items, name_first) = match body.get("data").and_then(Value::as_array) {
        Some(items) => (Some(items), false),
        None => (body.get("result").and_then(Value::as_array), true),
    };
    items
        .into_iter()
        .flatten()
        .filter_map(|m| ModelInfo::from_value(m, name_first))
        .collect()
}
