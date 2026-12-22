use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Error;

/// Conversation participant role.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    System,
    User,
    Assistant,
    Tool,
}

/// Image payload for multimodal prompts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ImageSource {
    /// Remote HTTP(S) URL or data URL.
    Url { url: String },
    /// Base64-encoded raw image bytes with its MIME media type (e.g. `"image/png"`).
    Base64 { media_type: String, data: String },
    /// An image kept in the host's attachment store. This is the only form conversation history
    /// holds: the host turns it into [`ImageSource::Base64`] on a copy of each request, so
    /// adapters never see it (they send nothing for an unresolved one).
    Attachment {
        attachment_id: String,
        media_type: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        filename: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height: Option<u32>,
    },
}

/// Document / PDF payload for multimodal prompts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DocumentSource {
    /// Base64-encoded raw document bytes with its MIME media type (e.g. `"application/pdf"`).
    Base64 { media_type: String, data: String },
    /// Remote HTTP(S) URL or GCS/Files URI.
    Url {
        url: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        media_type: Option<String>,
    },
    /// Provider-hosted file identifier (e.g. OpenAI `file-...`, Anthropic `file_...`, Gemini `files/...`).
    FileId {
        file_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        media_type: Option<String>,
        /// Size of the file, when known (shown with it; never sent to a provider).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size_bytes: Option<u64>,
    },
}

/// Whether files of this type hold text that can go into a request as it is.
pub fn is_text_media_type(media_type: &str) -> bool {
    media_type.starts_with("text/")
        || matches!(
            media_type,
            "application/json" | "application/xml" | "application/sql"
        )
}

/// A single function/tool invocation requested by the model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
    /// Opaque reasoning signature the provider attached to this call (Gemini 3 puts it on the
    /// first function call of a step and requires it back on that same part).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
}

impl ToolCall {
    pub fn new(id: impl Into<String>, name: impl Into<String>, arguments: Value) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            arguments,
            signature: None,
        }
    }

    pub fn with_signature(mut self, signature: Option<String>) -> Self {
        self.signature = signature.filter(|s| !s.is_empty());
        self
    }

    /// Serializes `arguments` to a JSON string (used by APIs like OpenAI that pass arguments as strings).
    pub fn arguments_json_string(&self) -> String {
        match &self.arguments {
            Value::String(s) => s.clone(),
            other => crate::canonical::canonical_value_string(other),
        }
    }
}

/// Result of executing a model-requested tool call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolResult {
    pub tool_call_id: String,
    /// Tool/function name. Required by Gemini; optional for OpenAI and Anthropic.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub content: String,
    #[serde(default)]
    pub is_error: bool,
    /// Display-only: the canonical call the chat renders for this result, when it differs from
    /// the call as recorded (an ACP agent's report of an Oort `render_widget` / `render_canvas`
    /// call made through the internal MCP bridge). Never sent to a provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui_call: Option<UiCallPayload>,
    /// Pictures the tool hands the model to look at (a screenshot, a fetched image, an MCP
    /// tool's image), after `content`. History keeps them as [`ImageSource::Attachment`]; the
    /// host inlines them per request like message images. Empty for text-only results, and then
    /// not serialized, so existing histories and request bytes do not change.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<ImageSource>,
}

/// The tool name and validated arguments a [`ToolResult::ui_call`] renders.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiCallPayload {
    pub name: String,
    pub arguments: Value,
}

impl ToolResult {
    pub fn ok(
        tool_call_id: impl Into<String>,
        name: Option<impl Into<String>>,
        content: impl Into<String>,
    ) -> Self {
        Self {
            tool_call_id: tool_call_id.into(),
            name: name.map(Into::into),
            content: content.into(),
            is_error: false,
            ui_call: None,
            images: Vec::new(),
        }
    }

    pub fn error(
        tool_call_id: impl Into<String>,
        name: Option<impl Into<String>>,
        content: impl Into<String>,
    ) -> Self {
        Self {
            tool_call_id: tool_call_id.into(),
            name: name.map(Into::into),
            content: content.into(),
            is_error: true,
            ui_call: None,
            images: Vec::new(),
        }
    }
}

/// Vendor identity, orthogonal to wire protocol (`OpenAIClient`, `OpenAIResponsesClient`,
/// `AnthropicClient`, `GeminiClient`).
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Vendor {
    Openai,
    Anthropic,
    Gemini,
    Deepseek,
    Openrouter,
    Qwen,
    Ollama,
    #[default]
    Custom,
    /// Z.ai / Zhipu (GLM).
    Zai,
    /// xAI (Grok).
    Xai,
    Minimax,
    /// Moonshot AI (Kimi).
    Kimi,
    OpencodeZen,
    OpencodeGo,
    CommandCode,
    /// Azure OpenAI / Microsoft Foundry.
    Azure,
    CloudflareWorkersAi,
}

impl Vendor {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Openai => "openai",
            Self::Anthropic => "anthropic",
            Self::Gemini => "gemini",
            Self::Deepseek => "deepseek",
            Self::Openrouter => "openrouter",
            Self::Qwen => "qwen",
            Self::Ollama => "ollama",
            Self::Custom => "custom",
            Self::Zai => "zai",
            Self::Xai => "xai",
            Self::Minimax => "minimax",
            Self::Kimi => "kimi",
            Self::OpencodeZen => "opencode_zen",
            Self::OpencodeGo => "opencode_go",
            Self::CommandCode => "command_code",
            Self::Azure => "azure",
            Self::CloudflareWorkersAi => "cloudflare_workers_ai",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "openai" => Some(Self::Openai),
            "anthropic" => Some(Self::Anthropic),
            "gemini" => Some(Self::Gemini),
            "deepseek" => Some(Self::Deepseek),
            "openrouter" => Some(Self::Openrouter),
            "qwen" => Some(Self::Qwen),
            "ollama" => Some(Self::Ollama),
            "custom" => Some(Self::Custom),
            "zai" | "glm" | "zhipu" => Some(Self::Zai),
            "xai" | "grok" => Some(Self::Xai),
            "minimax" => Some(Self::Minimax),
            "kimi" | "moonshot" => Some(Self::Kimi),
            "opencode_zen" | "opencode-zen" => Some(Self::OpencodeZen),
            "opencode_go" | "opencode-go" => Some(Self::OpencodeGo),
            "command_code" | "command-code" | "commandcode" => Some(Self::CommandCode),
            "azure" | "azure_openai" | "azure-openai" => Some(Self::Azure),
            "cloudflare_workers_ai" | "cloudflare-workers-ai" | "workers-ai" => {
                Some(Self::CloudflareWorkersAi)
            }
            _ => None,
        }
    }
}

/// Who is calling, for vendors that route or attribute requests by header.
///
/// Set on a client (`with_identity`) and optionally per request
/// ([`ChatRequest::client_identity`], whose fields win).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientIdentity {
    /// Application / client name (OpenRouter `X-Title`, OpenCode `x-opencode-client`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_name: Option<String>,
    /// Application URL (OpenRouter `HTTP-Referer`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_url: Option<String>,
    /// Session id (OpenCode `x-opencode-session`, xAI `x-grok-conv-id`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// Project id (OpenCode `x-opencode-project`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    /// Request id (OpenCode `x-opencode-request`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    /// Free-form metadata (sent as JSON in Cloudflare AI Gateway `cf-aig-metadata`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub metadata: BTreeMap<String, Value>,
}

impl ClientIdentity {
    /// `self` with every field `over` sets replaced (metadata keys are merged).
    pub fn merged(&self, over: Option<&ClientIdentity>) -> ClientIdentity {
        let Some(over) = over else {
            return self.clone();
        };
        let pick = |a: &Option<String>, b: &Option<String>| b.clone().or_else(|| a.clone());
        let mut metadata = self.metadata.clone();
        metadata.extend(over.metadata.clone());
        ClientIdentity {
            app_name: pick(&self.app_name, &over.app_name),
            app_url: pick(&self.app_url, &over.app_url),
            session_id: pick(&self.session_id, &over.session_id),
            project_id: pick(&self.project_id, &over.project_id),
            request_id: pick(&self.request_id, &over.request_id),
            metadata,
        }
    }
}

/// Configuration for provider-hosted web search.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebSearchToolConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_uses: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_domains: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocked_domains: Vec<String>,
    /// Search backend (Z.ai, e.g. `"search-prime"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search_engine: Option<String>,
    /// Freshness filter (Z.ai: `oneDay`, `oneWeek`, `oneMonth`, `oneYear`, `noLimit`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recency: Option<String>,
    /// Let the search tool look at images (xAI Responses).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enable_image_understanding: Option<bool>,
    /// Instruction for summarizing search results (Z.ai).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search_prompt: Option<String>,
}

/// Configuration for OpenAI Responses `file_search` vector store retrieval.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileSearchToolConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub vector_store_ids: Vec<String>,
    /// Result cap (xAI / Azure / OpenAI Responses).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_num_results: Option<u32>,
}

/// Most handles xAI accepts in either `x_search` list.
const MAX_X_HANDLES: usize = 20;

/// Configuration for xAI's `x_search` (posts on X).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct XSearchToolConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_x_handles: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub excluded_x_handles: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_date: Option<String>,
}

impl XSearchToolConfig {
    /// `(allowed, excluded)` without leading `@`, or `Error::InvalidConfig` when both are given
    /// or either exceeds 20 handles.
    pub fn normalized_handles(&self) -> Result<(Vec<String>, Vec<String>), Error> {
        let clean = |handles: &[String]| -> Vec<String> {
            handles
                .iter()
                .map(|h| h.trim().trim_start_matches('@').to_string())
                .filter(|h| !h.is_empty())
                .collect()
        };
        let allowed = clean(&self.allowed_x_handles);
        let excluded = clean(&self.excluded_x_handles);
        if !allowed.is_empty() && !excluded.is_empty() {
            return Err(Error::InvalidConfig(
                "x_search: allowed_x_handles and excluded_x_handles are mutually exclusive".into(),
            ));
        }
        if allowed.len() > MAX_X_HANDLES || excluded.len() > MAX_X_HANDLES {
            return Err(Error::InvalidConfig(format!(
                "x_search: at most {MAX_X_HANDLES} handles are allowed"
            )));
        }
        Ok((allowed, excluded))
    }
}

/// A remote MCP server the provider connects to itself.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteMcpToolConfig {
    pub server_url: String,
    pub server_label: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_tools: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authorization: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    /// OpenAI / Azure `require_approval` (e.g. `"never"`). Unset leaves the provider's default,
    /// which asks for an approval this crate does not answer. Not sent to xAI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub require_approval: Option<String>,
}

// Credentials must not reach logs through `{:?}`.
impl std::fmt::Debug for RemoteMcpToolConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteMcpToolConfig")
            .field("server_url", &self.server_url)
            .field("server_label", &self.server_label)
            .field("allowed_tools", &self.allowed_tools)
            .field("authorization", &self.authorization.as_ref().map(|_| "***"))
            .field("headers", &self.headers.keys().collect::<Vec<_>>())
            .field("require_approval", &self.require_approval)
            .finish()
    }
}

/// Z.ai knowledge base retrieval.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetrievalToolConfig {
    pub knowledge_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_template: Option<String>,
}

/// Provider-hosted server-side tool capabilities enabled for a request or session.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerToolConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_search: Option<WebSearchToolConfig>,
    #[serde(default)]
    pub url_context: bool,
    #[serde(default)]
    pub code_execution: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_search: Option<FileSearchToolConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x_search: Option<XSearchToolConfig>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remote_mcp: Vec<RemoteMcpToolConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retrieval: Option<RetrievalToolConfig>,
    /// Azure Responses `tool_search` (load tools on demand).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tool_search: bool,
}

impl ServerToolConfig {
    pub fn web_search_enabled(&self) -> bool {
        self.web_search.as_ref().is_some_and(|w| w.enabled)
    }

    pub fn file_search_enabled(&self) -> bool {
        self.file_search
            .as_ref()
            .is_some_and(|f| f.enabled && !f.vector_store_ids.is_empty())
    }

    pub fn x_search_enabled(&self) -> bool {
        self.x_search.as_ref().is_some_and(|x| x.enabled)
    }

    pub fn is_empty(&self) -> bool {
        !self.web_search_enabled()
            && !self.url_context
            && !self.code_execution
            && !self.file_search_enabled()
            && !self.x_search_enabled()
            && self.remote_mcp.is_empty()
            && self.retrieval.is_none()
            && !self.tool_search
    }

    /// Checks constraints that hold for every provider.
    pub fn validate(&self) -> Result<(), Error> {
        if let Some(x) = self.x_search.as_ref().filter(|x| x.enabled) {
            x.normalized_handles()?;
        }
        Ok(())
    }
}

/// Unified citation source attached to assistant text from provider-hosted search/grounding.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Citation {
    pub url: String,
    #[serde(default)]
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snippet: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_provider_payload: Option<Value>,
}

impl Citation {
    pub fn new(url: impl Into<String>, title: impl Into<String>) -> Self {
        let url = url.into();
        let domain = extract_domain(&url);
        Self {
            url,
            title: title.into(),
            snippet: None,
            domain,
            raw_provider_payload: None,
        }
    }
}

pub fn extract_domain(url: &str) -> Option<String> {
    url::Url::parse(url).ok().and_then(|u| {
        u.host_str()
            .map(|h| h.trim_start_matches("www.").to_string())
    })
}

/// A typed content block inside a [`Message`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ContentPart {
    Text {
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        citations: Vec<Citation>,
    },
    Image {
        source: ImageSource,
    },
    Document {
        source: DocumentSource,
        #[serde(skip_serializing_if = "Option::is_none")]
        filename: Option<String>,
    },
    Thinking {
        thinking: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        signature: Option<String>,
    },
    ToolCall(ToolCall),
    ToolResult(ToolResult),
    /// Provider-hosted server tool invocation (never executed locally).
    ServerToolUse {
        id: String,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        action: Option<String>,
        #[serde(default)]
        input: Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        raw_provider_payload: Option<Value>,
    },
    /// Provider-hosted server tool result (preserves opaque encrypted payloads for replay).
    ServerToolResult {
        tool_use_id: String,
        name: String,
        #[serde(default)]
        summary: String,
        #[serde(default)]
        is_error: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        raw_provider_payload: Option<Value>,
    },
}

impl ContentPart {
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text {
            text: text.into(),
            citations: Vec::new(),
        }
    }

    pub fn text_with_citations(text: impl Into<String>, citations: Vec<Citation>) -> Self {
        Self::Text {
            text: text.into(),
            citations,
        }
    }

    pub fn image_url(url: impl Into<String>) -> Self {
        Self::Image {
            source: ImageSource::Url { url: url.into() },
        }
    }

    pub fn image_base64(media_type: impl Into<String>, data: impl Into<String>) -> Self {
        Self::Image {
            source: ImageSource::Base64 {
                media_type: media_type.into(),
                data: data.into(),
            },
        }
    }

    pub fn pdf_base64(data: impl Into<String>, filename: Option<impl Into<String>>) -> Self {
        Self::Document {
            source: DocumentSource::Base64 {
                media_type: "application/pdf".to_string(),
                data: data.into(),
            },
            filename: filename.map(Into::into),
        }
    }

    pub fn pdf_url(url: impl Into<String>) -> Self {
        Self::Document {
            source: DocumentSource::Url {
                url: url.into(),
                media_type: Some("application/pdf".to_string()),
            },
            filename: None,
        }
    }

    pub fn document_base64(
        media_type: impl Into<String>,
        data: impl Into<String>,
        filename: Option<impl Into<String>>,
    ) -> Self {
        Self::Document {
            source: DocumentSource::Base64 {
                media_type: media_type.into(),
                data: data.into(),
            },
            filename: filename.map(Into::into),
        }
    }

    pub fn document_url(url: impl Into<String>, media_type: Option<impl Into<String>>) -> Self {
        Self::Document {
            source: DocumentSource::Url {
                url: url.into(),
                media_type: media_type.map(Into::into),
            },
            filename: None,
        }
    }

    pub fn document_file_id(
        file_id: impl Into<String>,
        media_type: Option<impl Into<String>>,
    ) -> Self {
        Self::Document {
            source: DocumentSource::FileId {
                file_id: file_id.into(),
                media_type: media_type.map(Into::into),
                size_bytes: None,
            },
            filename: None,
        }
    }

    pub fn thinking(thinking: impl Into<String>, signature: Option<String>) -> Self {
        Self::Thinking {
            thinking: thinking.into(),
            signature,
        }
    }
}

/// A single turn in a conversation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    pub content: Vec<ContentPart>,
}

impl Message {
    pub fn new(role: Role, content: Vec<ContentPart>) -> Self {
        Self { role, content }
    }

    pub fn system(text: impl Into<String>) -> Self {
        Self::new(Role::System, vec![ContentPart::text(text)])
    }

    pub fn user(text: impl Into<String>) -> Self {
        Self::new(Role::User, vec![ContentPart::text(text)])
    }

    pub fn assistant(text: impl Into<String>) -> Self {
        Self::new(Role::Assistant, vec![ContentPart::text(text)])
    }

    pub fn user_parts(parts: Vec<ContentPart>) -> Self {
        Self::new(Role::User, parts)
    }

    pub fn assistant_parts(parts: Vec<ContentPart>) -> Self {
        Self::new(Role::Assistant, parts)
    }

    pub fn tool_result(
        tool_call_id: impl Into<String>,
        name: Option<impl Into<String>>,
        content: impl Into<String>,
        is_error: bool,
    ) -> Self {
        Self::new(
            Role::Tool,
            vec![ContentPart::ToolResult(ToolResult {
                images: Vec::new(),
                tool_call_id: tool_call_id.into(),
                name: name.map(Into::into),
                content: content.into(),
                is_error,
                ui_call: None,
            })],
        )
    }

    /// Concatenates all [`ContentPart::Text`] parts in this message.
    pub fn text(&self) -> String {
        let mut out = String::new();
        for part in &self.content {
            if let ContentPart::Text { text, .. } = part {
                out.push_str(text);
            }
        }
        out
    }
}

mod request;
mod stream;
#[cfg(test)]
mod tests;

pub use request::*;
pub use stream::*;
