//! The subset of JSON-RPC 2.0 and MCP types the client needs.
//!
//! All dynamic JSON is `serde_json::Value`, whose objects are `BTreeMap`-backed (this workspace
//! never enables `serde_json/preserve_order`), so schemas re-serialize with sorted keys no
//! matter what order the server sent.

use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use oort_agent::ToolFile;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

mod ext;

pub use ext::*;

/// Protocol revision requested in `initialize`.
pub const PROTOCOL_VERSION: &str = "2025-11-25";

/// Revisions this client can talk (newest first). A server answering `initialize` with another
/// one is still used, with a warning.
pub const SUPPORTED_PROTOCOL_VERSIONS: &[&str] =
    &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

/// JSON-RPC error object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, thiserror::Error)]
#[error("JSON-RPC error {code}: {message}")]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl RpcError {
    pub const METHOD_NOT_FOUND: i64 = -32601;
    pub const INVALID_PARAMS: i64 = -32602;
    pub const INTERNAL_ERROR: i64 = -32603;

    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }
}

/// A decoded incoming JSON-RPC message.
#[derive(Debug, Clone, PartialEq)]
pub enum Incoming {
    Response {
        id: u64,
        result: Result<Value, RpcError>,
    },
    /// A request from the server (elicitation, roots, ping, …).
    Request {
        id: Value,
        method: String,
        params: Value,
    },
    Notification {
        method: String,
        params: Value,
    },
}

impl Incoming {
    pub fn parse(v: &Value) -> Option<Self> {
        let method = v.get("method").and_then(Value::as_str);
        let params = || v.get("params").cloned().unwrap_or(Value::Null);
        match (v.get("id"), method) {
            (Some(id), Some(m)) => Some(Self::Request {
                id: id.clone(),
                method: m.to_string(),
                params: params(),
            }),
            (None, Some(m)) => Some(Self::Notification {
                method: m.to_string(),
                params: params(),
            }),
            (Some(id), None) => {
                let id = id.as_u64()?;
                let result = match v.get("error") {
                    Some(e) => Err(serde_json::from_value(e.clone()).unwrap_or(RpcError {
                        code: -32603,
                        message: e.to_string(),
                        data: None,
                    })),
                    None => Ok(v.get("result").cloned().unwrap_or(Value::Null)),
                };
                Some(Self::Response { id, result })
            }
            (None, None) => None,
        }
    }
}

pub fn request(id: u64, method: &str, params: Option<Value>) -> Value {
    let mut v = json!({ "jsonrpc": "2.0", "id": id, "method": method });
    if let Some(p) = params {
        v["params"] = p;
    }
    v
}

pub fn notification(method: &str, params: Option<Value>) -> Value {
    let mut v = json!({ "jsonrpc": "2.0", "method": method });
    if let Some(p) = params {
        v["params"] = p;
    }
    v
}

/// A filesystem root advertised to MCP servers in response to `roots/list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpRoot {
    pub uri: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl McpRoot {
    /// Builds a `file://` root from a filesystem path.
    pub fn from_path(path: &Path) -> Self {
        let resolved = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let name = resolved
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|n| !n.is_empty());
        let uri = path_to_file_uri(&resolved);
        Self { uri, name }
    }
}

fn path_to_file_uri(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    let mut encoded = String::with_capacity(raw.len() + 8);
    if raw.starts_with('/') {
        encoded.push_str("file://");
    } else {
        encoded.push_str("file:///");
    }
    for b in raw.as_bytes() {
        match *b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' | b':' => {
                encoded.push(*b as char);
            }
            other => {
                use std::fmt::Write;
                let _ = write!(&mut encoded, "%{other:02X}");
            }
        }
    }
    encoded
}

/// The JSON-RPC response to server request `id`.
pub fn response(id: &Value, result: Result<Value, RpcError>) -> Value {
    match result {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err(error) => json!({ "jsonrpc": "2.0", "id": id, "error": error }),
    }
}

/// Reply to server-initiated requests: `ping` succeeds, `roots/list` returns the active roots,
/// everything else is unsupported.
pub fn reply_to_server_request_with_roots(id: &Value, method: &str, roots: &[McpRoot]) -> Value {
    match method {
        "ping" => json!({ "jsonrpc": "2.0", "id": id, "result": {} }),
        "roots/list" => json!({ "jsonrpc": "2.0", "id": id, "result": { "roots": roots } }),
        _ => json!({
            "jsonrpc": "2.0", "id": id,
            "error": { "code": RpcError::METHOD_NOT_FOUND, "message": format!("unsupported method: {method}") }
        }),
    }
}

/// Reply to server-initiated requests with an empty roots list (backward-compatible helper).
pub fn reply_to_server_request(id: &Value, method: &str) -> Value {
    reply_to_server_request_with_roots(id, method, &[])
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Implementation {
    pub name: String,
    #[serde(default)]
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeResult {
    pub protocol_version: String,
    #[serde(default)]
    pub capabilities: Value,
    pub server_info: Implementation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
}

impl InitializeResult {
    pub fn supports_tools(&self) -> bool {
        self.capabilities.get("tools").is_some_and(|v| !v.is_null())
    }

    pub fn tools_list_changed(&self) -> bool {
        self.capabilities
            .pointer("/tools/listChanged")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    /// `capabilities.extensions`: extension identifier → its settings.
    pub fn extensions(&self) -> Option<&serde_json::Map<String, Value>> {
        self.capabilities
            .get("extensions")
            .and_then(Value::as_object)
    }

    /// The settings of extension `id` if the server declares it.
    pub fn extension(&self, id: &str) -> Option<&Value> {
        self.extensions()?.get(id).filter(|v| !v.is_null())
    }

    /// Whether `tools/call` may be task-augmented (`tasks.requests.tools.call`).
    pub fn supports_task_tool_calls(&self) -> bool {
        self.capabilities
            .pointer("/tasks/requests/tools/call")
            .is_some_and(|v| !v.is_null())
    }

    pub fn supports_task_cancel(&self) -> bool {
        self.capabilities
            .pointer("/tasks/cancel")
            .is_some_and(|v| !v.is_null())
    }

    /// Whether the negotiated revision is one this client knows.
    pub fn is_supported_version(&self) -> bool {
        SUPPORTED_PROTOCOL_VERSIONS.contains(&self.protocol_version.as_str())
    }

    pub fn supports_prompts(&self) -> bool {
        self.capabilities
            .get("prompts")
            .is_some_and(|v| !v.is_null())
    }

    pub fn prompts_list_changed(&self) -> bool {
        self.capabilities
            .pointer("/prompts/listChanged")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    pub fn supports_resources(&self) -> bool {
        self.capabilities
            .get("resources")
            .is_some_and(|v| !v.is_null())
    }

    pub fn resources_list_changed(&self) -> bool {
        self.capabilities
            .pointer("/resources/listChanged")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    pub fn resources_subscribe(&self) -> bool {
        self.capabilities
            .pointer("/resources/subscribe")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolAnnotations {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_only_hint: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destructive_hint: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotent_hint: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_world_hint: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpTool {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub input_schema: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub annotations: Option<ToolAnnotations>,
    /// `execution.taskSupport` and friends (2025-11-25).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution: Option<ToolExecution>,
}

impl McpTool {
    /// How this tool may be run as a task (absent ⇒ forbidden).
    pub fn task_support(&self) -> TaskSupport {
        self.execution
            .as_ref()
            .and_then(|e| e.task_support)
            .unwrap_or_default()
    }

    /// Missing `readOnlyHint` is treated as **not** read-only (safe default: sequential).
    pub fn is_read_only(&self) -> bool {
        self.annotations
            .as_ref()
            .and_then(|a| a.read_only_hint)
            .unwrap_or(false)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListToolsResult {
    pub tools: Vec<McpTool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

// ----- Prompts -------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpPromptArgument {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub required: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpPrompt {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub arguments: Vec<McpPromptArgument>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListPromptsResult {
    #[serde(default)]
    pub prompts: Vec<McpPrompt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptMessage {
    pub role: String,
    pub content: McpContent,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GetPromptResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub messages: Vec<PromptMessage>,
}

impl GetPromptResult {
    /// Renders prompt messages into a clean text expansion suitable for a composer or turn.
    pub fn to_text(&self) -> String {
        self.messages
            .iter()
            .filter_map(|m| {
                let body = match &m.content {
                    McpContent::Text { text } => text.clone(),
                    McpContent::Image { mime_type, .. } => format!("[image: {mime_type}]"),
                    McpContent::Audio { mime_type, .. } => format!("[audio: {mime_type}]"),
                    McpContent::Resource { resource } => {
                        let uri = resource.uri.replace('"', "&quot;");
                        let mime = resource
                            .mime_type
                            .as_deref()
                            .unwrap_or("application/octet-stream")
                            .replace('"', "&quot;");
                        let inner = resource
                            .text
                            .clone()
                            .unwrap_or_else(|| format!("[binary resource: {}]", resource.uri));
                        format!(
                            "<referenced_resource uri=\"{uri}\" mime_type=\"{mime}\">\n{inner}\n</referenced_resource>"
                        )
                    }
                    McpContent::ResourceLink { uri } => format!("[resource link: {uri}]"),
                    McpContent::Unknown => return None,
                };
                if body.trim().is_empty() {
                    None
                } else {
                    Some(body)
                }
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    }
}

// ----- Resources -----------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpResource {
    pub uri: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpResourceTemplate {
    pub uri_template: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListResourcesResult {
    #[serde(default)]
    pub resources: Vec<McpResource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListResourceTemplatesResult {
    #[serde(default)]
    pub resource_templates: Vec<McpResourceTemplate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceContents {
    pub uri: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    /// Base64 content of a binary resource.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadResourceResult {
    #[serde(default)]
    pub contents: Vec<ResourceContents>,
}

/// Content block of a tool result or prompt message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum McpContent {
    Text {
        text: String,
    },
    Image {
        #[serde(rename = "mimeType", default)]
        mime_type: String,
        /// Base64.
        #[serde(default)]
        data: String,
    },
    Audio {
        #[serde(rename = "mimeType", default)]
        mime_type: String,
        /// Base64.
        #[serde(default)]
        data: String,
    },
    Resource {
        resource: ResourceContents,
    },
    ResourceLink {
        uri: String,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CallToolResult {
    #[serde(default)]
    pub content: Vec<McpContent>,
    #[serde(default)]
    pub is_error: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured_content: Option<Value>,
}

impl CallToolResult {
    /// Flattens the result into the text `ToolResult::content` carries.
    /// Binary content becomes a placeholder; structured content is used when there is no text.
    pub fn to_text(&self) -> String {
        let mut parts: Vec<String> = self
            .content
            .iter()
            .map(|c| match c {
                McpContent::Text { text } => text.clone(),
                McpContent::Image { mime_type, .. } => format!("[image: {mime_type}]"),
                McpContent::Audio { mime_type, .. } => format!("[audio: {mime_type}]"),
                McpContent::Resource { resource } => resource
                    .text
                    .clone()
                    .unwrap_or_else(|| format!("[resource: {}]", resource.uri)),
                McpContent::ResourceLink { uri } => format!("[resource link: {uri}]"),
                McpContent::Unknown => "[unsupported content]".to_string(),
            })
            .collect();
        if parts.is_empty()
            && let Some(sc) = &self.structured_content
        {
            parts.push(oort_llm::canonical::canonical_value_string(sc));
        }
        parts.join("\n")
    }

    /// The decoded binary content: images, audio and resource blobs. Invalid Base64 is
    /// skipped (its placeholder stays in the text).
    pub fn files(&self) -> Vec<ToolFile> {
        self.content
            .iter()
            .filter_map(|c| {
                let (mime_type, data, filename) = match c {
                    McpContent::Image { mime_type, data }
                    | McpContent::Audio { mime_type, data } => (mime_type.clone(), data, None),
                    McpContent::Resource { resource } => (
                        resource.mime_type.clone().unwrap_or_default(),
                        resource.blob.as_ref()?,
                        resource
                            .uri
                            .rsplit('/')
                            .next()
                            .filter(|n| !n.is_empty())
                            .map(str::to_string),
                    ),
                    _ => return None,
                };
                let bytes = STANDARD.decode(data).ok().filter(|b| !b.is_empty())?;
                Some(ToolFile {
                    mime_type,
                    filename,
                    bytes,
                })
            })
            .collect()
    }
}
