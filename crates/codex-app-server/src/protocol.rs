//! Typed wire messages for the OpenAI Codex `codex app-server` JSON-RPC stdio protocol (#176).
//!
//! Per the official Codex app-server specification, messages are newline-delimited JSON objects
//! with `"jsonrpc": "2.0"` omitted on the wire. Unknown notifications, unknown item types, and
//! unknown fields degrade gracefully to `Unknown` variants rather than failing deserialization.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

/// JSON-RPC request/response identifier (integer or string).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RpcId {
    Int(i64),
    Str(String),
}

impl From<u64> for RpcId {
    fn from(v: u64) -> Self {
        Self::Int(v as i64)
    }
}

/// JSON-RPC error object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

/// Outgoing client request (`"jsonrpc"` omitted per Codex app-server spec).
#[derive(Debug, Clone, Serialize)]
pub struct OutgoingRequest<'a> {
    pub method: &'a str,
    pub id: RpcId,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
}

/// Outgoing client notification (`"jsonrpc"` omitted per Codex app-server spec).
#[derive(Debug, Clone, Serialize)]
pub struct OutgoingNotification<'a> {
    pub method: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
}

/// Outgoing response to a server-initiated request.
#[derive(Debug, Clone, Serialize)]
pub struct OutgoingResponse {
    pub id: RpcId,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<RpcError>,
}

/// Classified incoming JSON-RPC frame from `codex app-server`.
#[derive(Debug, Clone)]
pub enum IncomingFrame {
    Response {
        id: RpcId,
        result: Option<Value>,
        error: Option<RpcError>,
    },
    ServerRequest {
        id: RpcId,
        method: String,
        params: Value,
    },
    Notification {
        method: String,
        params: Value,
    },
}

impl IncomingFrame {
    pub fn parse(raw: Value) -> Result<Self, String> {
        let Some(obj) = raw.as_object() else {
            return Err("incoming frame is not a JSON object".into());
        };
        let id = obj
            .get("id")
            .filter(|v| !v.is_null())
            .map(|v| serde_json::from_value::<RpcId>(v.clone()))
            .transpose()
            .map_err(|e| format!("invalid rpc id: {e}"))?;
        let method = obj
            .get("method")
            .and_then(Value::as_str)
            .map(ToString::to_string);
        match (id, method) {
            (Some(id), Some(method)) => Ok(Self::ServerRequest {
                id,
                method,
                params: obj.get("params").cloned().unwrap_or(Value::Null),
            }),
            (Some(id), None) => {
                let error = obj
                    .get("error")
                    .filter(|v| !v.is_null())
                    .map(|v| serde_json::from_value::<RpcError>(v.clone()))
                    .transpose()
                    .map_err(|e| format!("invalid rpc error: {e}"))?;
                let result = obj.get("result").cloned();
                Ok(Self::Response { id, result, error })
            }
            (None, Some(method)) => Ok(Self::Notification {
                method,
                params: obj.get("params").cloned().unwrap_or(Value::Null),
            }),
            (None, None) => Err("incoming frame has neither id nor method".into()),
        }
    }
}

// ----- Handshake --------------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientInfo {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub version: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientCapabilities {
    #[serde(default)]
    pub experimental_api: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub opt_out_notification_methods: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeParams {
    pub client_info: ClientInfo,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<ClientCapabilities>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeResult {
    #[serde(default)]
    pub user_agent: Option<String>,
    #[serde(default)]
    pub platform_family: Option<String>,
    #[serde(default)]
    pub platform_os: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

// ----- Models -----------------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelListParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_hidden: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReasoningEffortOption {
    pub reasoning_effort: String,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    pub id: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub is_default: bool,
    #[serde(default)]
    pub default_reasoning_effort: Option<String>,
    #[serde(default)]
    pub supported_reasoning_efforts: Vec<ReasoningEffortOption>,
    #[serde(default)]
    pub input_modalities: Vec<String>,
}

impl ModelInfo {
    pub fn effective_id(&self) -> &str {
        self.model
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.id)
    }

    pub fn effective_name(&self) -> &str {
        self.display_name
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| self.effective_id())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelListResult {
    #[serde(default)]
    pub data: Vec<ModelInfo>,
    #[serde(default)]
    pub next_cursor: Option<String>,
}

// ----- Account & MCP Status ---------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountReadResult {
    #[serde(default)]
    pub account: Option<Value>,
    #[serde(default)]
    pub requires_openai_auth: bool,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpServerStatusListResult {
    #[serde(default)]
    pub data: Vec<Value>,
    #[serde(default)]
    pub next_cursor: Option<String>,
}

// ----- Threads ----------------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadStartParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_policy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ephemeral: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadResumeParams {
    pub thread_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_policy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exclude_turns: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadForkParams {
    pub thread_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ephemeral: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exclude_turns: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadListParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadReadParams {
    pub thread_id: String,
    #[serde(default)]
    pub include_turns: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadObject {
    pub id: String,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub preview: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub forked_from_id: Option<String>,
    #[serde(default)]
    pub created_at: Option<Value>,
    #[serde(default)]
    pub updated_at: Option<Value>,
    #[serde(default)]
    pub turns: Vec<TurnObject>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadResponse {
    pub thread: ThreadObject,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub approval_policy: Option<String>,
    #[serde(default)]
    pub sandbox: Option<Value>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadListResult {
    #[serde(default)]
    pub data: Vec<ThreadObject>,
    #[serde(default)]
    pub next_cursor: Option<String>,
}

// ----- Native Goals (`thread/goal/*`) -----------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadGoal {
    #[serde(default)]
    pub thread_id: Option<String>,
    pub objective: String,
    #[serde(default = "default_goal_status")]
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_budget: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens_used: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_used_seconds: Option<u64>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

fn default_goal_status() -> String {
    "active".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadGoalSetParams {
    pub thread_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub objective: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_budget: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadGoalResponse {
    #[serde(default)]
    pub goal: Option<ThreadGoal>,
}

// ----- Turns & Input ----------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum UserInput {
    Text { text: String },
    Image { url: String },
    LocalImage { path: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnStartParams {
    pub thread_id: String,
    pub input: Vec<UserInput>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_policy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox_policy: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnSteerParams {
    pub thread_id: String,
    pub input: Vec<UserInput>,
    pub expected_turn_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnSteerResult {
    pub turn_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnInterruptParams {
    pub thread_id: String,
    pub turn_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnError {
    pub message: String,
    #[serde(default)]
    pub codex_error_info: Option<Value>,
    #[serde(default)]
    pub additional_details: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnObject {
    pub id: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub items: Vec<ThreadItem>,
    #[serde(default)]
    pub error: Option<TurnError>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnResponse {
    pub turn: TurnObject,
}

// ----- Thread Items (Schema-Resilient) ----------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChangeEntry {
    pub path: String,
    #[serde(default)]
    pub kind: Option<Value>,
    #[serde(default)]
    pub diff: Option<String>,
}

/// Item emitted in `item/started`, `item/completed`, and `thread/read`.
///
/// Unknown item `type` values deserialize cleanly into [`ThreadItem::Unknown`] so newer Codex
/// server versions never break active turns.
#[derive(Debug, Clone)]
pub enum ThreadItem {
    UserMessage {
        id: String,
        content: Vec<Value>,
    },
    AgentMessage {
        id: String,
        text: String,
        phase: Option<String>,
    },
    Plan {
        id: String,
        text: String,
    },
    Reasoning {
        id: String,
        summary: Vec<String>,
        content: Vec<String>,
    },
    CommandExecution {
        id: String,
        command: String,
        cwd: Option<String>,
        status: String,
        aggregated_output: Option<String>,
        exit_code: Option<i64>,
        duration_ms: Option<u64>,
        raw: Value,
    },
    FileChange {
        id: String,
        changes: Vec<FileChangeEntry>,
        status: String,
        raw: Value,
    },
    McpToolCall {
        id: String,
        server: String,
        tool: String,
        status: String,
        arguments: Value,
        result: Option<Value>,
        error: Option<Value>,
        duration_ms: Option<u64>,
    },
    CollabToolCall {
        id: String,
        tool: String,
        status: String,
        sender_thread_id: Option<String>,
        receiver_thread_id: Option<String>,
        new_thread_id: Option<String>,
        prompt: Option<String>,
        agent_status: Option<Value>,
        raw: Value,
    },
    WebSearch {
        id: String,
        query: Option<String>,
        action: Option<Value>,
        raw: Value,
    },
    ImageView {
        id: String,
        path: Option<String>,
    },
    ContextCompaction {
        id: String,
    },
    Unknown(Value),
}

impl ThreadItem {
    pub fn from_value(v: Value) -> Self {
        let Some(obj) = v.as_object() else {
            return Self::Unknown(v);
        };
        let kind = obj.get("type").and_then(Value::as_str).unwrap_or("");
        let id = obj
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let s = |k: &str| obj.get(k).and_then(Value::as_str).map(ToString::to_string);
        let str_list = |k: &str| -> Vec<String> {
            obj.get(k)
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(ToString::to_string))
                        .collect()
                })
                .unwrap_or_default()
        };
        match kind {
            "userMessage" => Self::UserMessage {
                id,
                content: obj
                    .get("content")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default(),
            },
            "agentMessage" => Self::AgentMessage {
                id,
                text: s("text").unwrap_or_default(),
                phase: s("phase"),
            },
            "plan" => Self::Plan {
                id,
                text: s("text").unwrap_or_default(),
            },
            "reasoning" => Self::Reasoning {
                id,
                summary: str_list("summary"),
                content: str_list("content"),
            },
            "commandExecution" => Self::CommandExecution {
                id,
                command: s("command").unwrap_or_default(),
                cwd: s("cwd"),
                status: s("status").unwrap_or_else(|| "inProgress".into()),
                aggregated_output: s("aggregatedOutput"),
                exit_code: obj.get("exitCode").and_then(Value::as_i64),
                duration_ms: obj.get("durationMs").and_then(Value::as_u64),
                raw: v,
            },
            "fileChange" => {
                let changes = obj
                    .get("changes")
                    .and_then(|c| serde_json::from_value::<Vec<FileChangeEntry>>(c.clone()).ok())
                    .unwrap_or_default();
                Self::FileChange {
                    id,
                    changes,
                    status: s("status").unwrap_or_else(|| "inProgress".into()),
                    raw: v,
                }
            }
            "mcpToolCall" => Self::McpToolCall {
                id,
                server: s("server").unwrap_or_default(),
                tool: s("tool").unwrap_or_default(),
                status: s("status").unwrap_or_else(|| "inProgress".into()),
                arguments: obj
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| Value::Object(Map::new())),
                result: obj.get("result").cloned().filter(|r| !r.is_null()),
                error: obj.get("error").cloned().filter(|e| !e.is_null()),
                duration_ms: obj.get("durationMs").and_then(Value::as_u64),
            },
            "collabToolCall" => Self::CollabToolCall {
                id,
                tool: s("tool").unwrap_or_else(|| "collab".into()),
                status: s("status").unwrap_or_else(|| "inProgress".into()),
                sender_thread_id: s("senderThreadId"),
                receiver_thread_id: s("receiverThreadId"),
                new_thread_id: s("newThreadId"),
                prompt: s("prompt"),
                agent_status: obj.get("agentStatus").cloned().filter(|a| !a.is_null()),
                raw: v,
            },
            "webSearch" => Self::WebSearch {
                id,
                query: s("query"),
                action: obj.get("action").cloned().filter(|a| !a.is_null()),
                raw: v,
            },
            "imageView" => Self::ImageView {
                id,
                path: s("path"),
            },
            "contextCompaction" => Self::ContextCompaction { id },
            _ => Self::Unknown(v),
        }
    }
}

impl<'de> Deserialize<'de> for ThreadItem {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let v = Value::deserialize(deserializer)?;
        Ok(Self::from_value(v))
    }
}

impl Serialize for ThreadItem {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Unknown(v) => v.serialize(serializer),
            Self::CommandExecution { raw, .. }
            | Self::FileChange { raw, .. }
            | Self::CollabToolCall { raw, .. }
            | Self::WebSearch { raw, .. } => raw.serialize(serializer),
            Self::AgentMessage { id, text, phase } => serde_json::json!({
                "type": "agentMessage",
                "id": id,
                "text": text,
                "phase": phase,
            })
            .serialize(serializer),
            Self::UserMessage { id, content } => serde_json::json!({
                "type": "userMessage",
                "id": id,
                "content": content,
            })
            .serialize(serializer),
            Self::Plan { id, text } => serde_json::json!({
                "type": "plan",
                "id": id,
                "text": text,
            })
            .serialize(serializer),
            Self::Reasoning {
                id,
                summary,
                content,
            } => serde_json::json!({
                "type": "reasoning",
                "id": id,
                "summary": summary,
                "content": content,
            })
            .serialize(serializer),
            Self::McpToolCall {
                id,
                server,
                tool,
                status,
                arguments,
                result,
                error,
                duration_ms,
            } => serde_json::json!({
                "type": "mcpToolCall",
                "id": id,
                "server": server,
                "tool": tool,
                "status": status,
                "arguments": arguments,
                "result": result,
                "error": error,
                "durationMs": duration_ms,
            })
            .serialize(serializer),
            Self::ImageView { id, path } => serde_json::json!({
                "type": "imageView",
                "id": id,
                "path": path,
            })
            .serialize(serializer),
            Self::ContextCompaction { id } => serde_json::json!({
                "type": "contextCompaction",
                "id": id,
            })
            .serialize(serializer),
        }
    }
}

// ----- Notifications ----------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanStepItem {
    pub step: String,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenUsageBreakdown {
    #[serde(default)]
    pub total_tokens: u64,
    #[serde(default)]
    pub input_tokens: u64,
    #[serde(default)]
    pub cached_input_tokens: u64,
    #[serde(default)]
    pub output_tokens: u64,
    #[serde(default)]
    pub reasoning_output_tokens: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadTokenUsagePayload {
    #[serde(default)]
    pub total: Option<TokenUsageBreakdown>,
    #[serde(default)]
    pub last: Option<TokenUsageBreakdown>,
    #[serde(default)]
    pub model_context_window: Option<u64>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Parsed server notification. Unknown method names or unexpected payloads cleanly yield
/// [`CodexNotification::Unknown`].
#[derive(Debug, Clone)]
pub enum CodexNotification {
    ThreadStarted {
        thread: ThreadObject,
    },
    ThreadNameUpdated {
        thread_id: String,
        name: Option<String>,
    },
    ThreadTokenUsageUpdated {
        thread_id: Option<String>,
        turn_id: Option<String>,
        token_usage: ThreadTokenUsagePayload,
        raw: Value,
    },
    ThreadGoalUpdated {
        thread_id: String,
        goal: ThreadGoal,
    },
    ThreadGoalCleared {
        thread_id: String,
    },
    TurnStarted {
        thread_id: Option<String>,
        turn: TurnObject,
    },
    TurnCompleted {
        thread_id: Option<String>,
        turn: TurnObject,
    },
    TurnDiffUpdated {
        thread_id: Option<String>,
        turn_id: Option<String>,
        diff: String,
    },
    TurnPlanUpdated {
        thread_id: Option<String>,
        turn_id: Option<String>,
        explanation: Option<String>,
        plan: Vec<PlanStepItem>,
    },
    ItemStarted {
        thread_id: Option<String>,
        turn_id: Option<String>,
        item: ThreadItem,
    },
    ItemCompleted {
        thread_id: Option<String>,
        turn_id: Option<String>,
        item: ThreadItem,
    },
    AgentMessageDelta {
        thread_id: Option<String>,
        turn_id: Option<String>,
        item_id: Option<String>,
        delta: String,
    },
    PlanDelta {
        thread_id: Option<String>,
        turn_id: Option<String>,
        item_id: Option<String>,
        delta: String,
    },
    ReasoningSummaryTextDelta {
        thread_id: Option<String>,
        turn_id: Option<String>,
        item_id: Option<String>,
        delta: String,
    },
    ReasoningTextDelta {
        thread_id: Option<String>,
        turn_id: Option<String>,
        item_id: Option<String>,
        delta: String,
    },
    CommandExecutionOutputDelta {
        thread_id: Option<String>,
        turn_id: Option<String>,
        item_id: String,
        delta: String,
    },
    FileChangeOutputDelta {
        thread_id: Option<String>,
        turn_id: Option<String>,
        item_id: String,
        delta: String,
    },
    ModelRerouted {
        from_model: Option<String>,
        to_model: Option<String>,
        reason: Option<String>,
    },
    ServerRequestResolved {
        thread_id: Option<String>,
        request_id: Option<RpcId>,
    },
    Error {
        message: String,
        will_retry: bool,
        raw: Value,
    },
    Unknown {
        method: String,
        params: Value,
    },
}

impl CodexNotification {
    pub fn parse(method: String, params: Value) -> Self {
        let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(ToString::to_string);
        match method.as_str() {
            "thread/started" => {
                if let Some(t) = params
                    .get("thread")
                    .and_then(|t| serde_json::from_value::<ThreadObject>(t.clone()).ok())
                {
                    return Self::ThreadStarted { thread: t };
                }
            }
            "thread/name/updated" => {
                if let Some(thread_id) = s(&params, "threadId") {
                    let name = s(&params, "threadName").or_else(|| s(&params, "name"));
                    return Self::ThreadNameUpdated { thread_id, name };
                }
            }
            "thread/tokenUsage/updated" => {
                let usage_val = params
                    .get("tokenUsage")
                    .cloned()
                    .unwrap_or_else(|| params.clone());
                if let Ok(token_usage) =
                    serde_json::from_value::<ThreadTokenUsagePayload>(usage_val)
                {
                    return Self::ThreadTokenUsageUpdated {
                        thread_id: s(&params, "threadId"),
                        turn_id: s(&params, "turnId"),
                        token_usage,
                        raw: params,
                    };
                }
            }
            "thread/goal/updated" => {
                if let (Some(thread_id), Some(goal)) = (
                    s(&params, "threadId"),
                    params
                        .get("goal")
                        .and_then(|g| serde_json::from_value::<ThreadGoal>(g.clone()).ok()),
                ) {
                    return Self::ThreadGoalUpdated { thread_id, goal };
                }
            }
            "thread/goal/cleared" => {
                if let Some(thread_id) = s(&params, "threadId") {
                    return Self::ThreadGoalCleared { thread_id };
                }
            }
            "turn/started" => {
                if let Some(turn) = params
                    .get("turn")
                    .and_then(|t| serde_json::from_value::<TurnObject>(t.clone()).ok())
                {
                    return Self::TurnStarted {
                        thread_id: s(&params, "threadId"),
                        turn,
                    };
                }
            }
            "turn/completed" => {
                if let Some(turn) = params
                    .get("turn")
                    .and_then(|t| serde_json::from_value::<TurnObject>(t.clone()).ok())
                {
                    return Self::TurnCompleted {
                        thread_id: s(&params, "threadId"),
                        turn,
                    };
                }
            }
            "turn/diff/updated" => {
                if let Some(diff) = s(&params, "diff") {
                    return Self::TurnDiffUpdated {
                        thread_id: s(&params, "threadId"),
                        turn_id: s(&params, "turnId"),
                        diff,
                    };
                }
            }
            "turn/plan/updated" => {
                if let Some(plan) = params
                    .get("plan")
                    .and_then(|p| serde_json::from_value::<Vec<PlanStepItem>>(p.clone()).ok())
                {
                    return Self::TurnPlanUpdated {
                        thread_id: s(&params, "threadId"),
                        turn_id: s(&params, "turnId"),
                        explanation: s(&params, "explanation"),
                        plan,
                    };
                }
            }
            "item/started" => {
                if let Some(item) = params.get("item").cloned() {
                    return Self::ItemStarted {
                        thread_id: s(&params, "threadId"),
                        turn_id: s(&params, "turnId"),
                        item: ThreadItem::from_value(item),
                    };
                }
            }
            "item/completed" => {
                if let Some(item) = params.get("item").cloned() {
                    return Self::ItemCompleted {
                        thread_id: s(&params, "threadId"),
                        turn_id: s(&params, "turnId"),
                        item: ThreadItem::from_value(item),
                    };
                }
            }
            "item/agentMessage/delta" => {
                if let Some(delta) = s(&params, "delta") {
                    return Self::AgentMessageDelta {
                        thread_id: s(&params, "threadId"),
                        turn_id: s(&params, "turnId"),
                        item_id: s(&params, "itemId"),
                        delta,
                    };
                }
            }
            "item/plan/delta" => {
                if let Some(delta) = s(&params, "delta") {
                    return Self::PlanDelta {
                        thread_id: s(&params, "threadId"),
                        turn_id: s(&params, "turnId"),
                        item_id: s(&params, "itemId"),
                        delta,
                    };
                }
            }
            "item/reasoning/summaryTextDelta" => {
                if let Some(delta) = s(&params, "delta") {
                    return Self::ReasoningSummaryTextDelta {
                        thread_id: s(&params, "threadId"),
                        turn_id: s(&params, "turnId"),
                        item_id: s(&params, "itemId"),
                        delta,
                    };
                }
            }
            "item/reasoning/textDelta" => {
                if let Some(delta) = s(&params, "delta") {
                    return Self::ReasoningTextDelta {
                        thread_id: s(&params, "threadId"),
                        turn_id: s(&params, "turnId"),
                        item_id: s(&params, "itemId"),
                        delta,
                    };
                }
            }
            "item/commandExecution/outputDelta" => {
                if let (Some(item_id), Some(delta)) = (s(&params, "itemId"), s(&params, "delta")) {
                    return Self::CommandExecutionOutputDelta {
                        thread_id: s(&params, "threadId"),
                        turn_id: s(&params, "turnId"),
                        item_id,
                        delta,
                    };
                }
            }
            "item/fileChange/outputDelta" => {
                if let (Some(item_id), Some(delta)) = (s(&params, "itemId"), s(&params, "delta")) {
                    return Self::FileChangeOutputDelta {
                        thread_id: s(&params, "threadId"),
                        turn_id: s(&params, "turnId"),
                        item_id,
                        delta,
                    };
                }
            }
            "model/rerouted" => {
                return Self::ModelRerouted {
                    from_model: s(&params, "fromModel"),
                    to_model: s(&params, "toModel"),
                    reason: s(&params, "reason"),
                };
            }
            "serverRequest/resolved" => {
                let request_id = params
                    .get("requestId")
                    .and_then(|v| serde_json::from_value::<RpcId>(v.clone()).ok());
                return Self::ServerRequestResolved {
                    thread_id: s(&params, "threadId"),
                    request_id,
                };
            }
            "error" => {
                let message = params
                    .get("error")
                    .and_then(|e| e.get("message"))
                    .and_then(Value::as_str)
                    .or_else(|| params.get("message").and_then(Value::as_str))
                    .unwrap_or("codex app-server error")
                    .to_string();
                let will_retry = params
                    .get("willRetry")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                return Self::Error {
                    message,
                    will_retry,
                    raw: params,
                };
            }
            _ => {}
        }
        Self::Unknown { method, params }
    }
}

// ----- Server-Initiated Requests ----------------------------------------------------------------

#[derive(Debug, Clone)]
pub enum CodexServerRequest {
    CommandExecutionApproval {
        item_id: String,
        thread_id: Option<String>,
        turn_id: Option<String>,
        command: Option<String>,
        cwd: Option<String>,
        reason: Option<String>,
        raw: Value,
    },
    FileChangeApproval {
        item_id: String,
        thread_id: Option<String>,
        turn_id: Option<String>,
        reason: Option<String>,
        grant_root: Option<String>,
        raw: Value,
    },
    PermissionsApproval {
        item_id: String,
        thread_id: Option<String>,
        turn_id: Option<String>,
        cwd: Option<String>,
        reason: Option<String>,
        permissions: Value,
        raw: Value,
    },
    McpElicitation {
        thread_id: Option<String>,
        turn_id: Option<String>,
        server_name: Option<String>,
        mode: String,
        message: String,
        requested_schema: Option<Value>,
        url: Option<String>,
        raw: Value,
    },
    ToolRequestUserInput {
        item_id: Option<String>,
        thread_id: Option<String>,
        turn_id: Option<String>,
        questions: Vec<Value>,
        raw: Value,
    },
    Unknown {
        method: String,
        params: Value,
    },
}

impl CodexServerRequest {
    pub fn parse(method: String, params: Value) -> Self {
        let s = |k: &str| {
            params
                .get(k)
                .and_then(Value::as_str)
                .map(ToString::to_string)
        };
        match method.as_str() {
            "item/commandExecution/requestApproval" => Self::CommandExecutionApproval {
                item_id: s("itemId").unwrap_or_default(),
                thread_id: s("threadId"),
                turn_id: s("turnId"),
                command: s("command"),
                cwd: s("cwd"),
                reason: s("reason"),
                raw: params,
            },
            "item/fileChange/requestApproval" => Self::FileChangeApproval {
                item_id: s("itemId").unwrap_or_default(),
                thread_id: s("threadId"),
                turn_id: s("turnId"),
                reason: s("reason"),
                grant_root: s("grantRoot"),
                raw: params,
            },
            "item/permissions/requestApproval" => Self::PermissionsApproval {
                item_id: s("itemId").unwrap_or_default(),
                thread_id: s("threadId"),
                turn_id: s("turnId"),
                cwd: s("cwd"),
                reason: s("reason"),
                permissions: params.get("permissions").cloned().unwrap_or(Value::Null),
                raw: params,
            },
            "mcpServer/elicitation/request" => Self::McpElicitation {
                thread_id: s("threadId"),
                turn_id: s("turnId"),
                server_name: s("serverName"),
                mode: s("mode").unwrap_or_else(|| "form".into()),
                message: s("message").unwrap_or_else(|| "Input requested".into()),
                requested_schema: params.get("requestedSchema").cloned(),
                url: s("url"),
                raw: params,
            },
            "item/tool/requestUserInput" | "tool/requestUserInput" => Self::ToolRequestUserInput {
                item_id: s("itemId"),
                thread_id: s("threadId"),
                turn_id: s("turnId"),
                questions: params
                    .get("questions")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default(),
                raw: params,
            },
            _ => Self::Unknown { method, params },
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn outgoing_request_omits_jsonrpc_field() {
        let req = OutgoingRequest {
            method: "initialize",
            id: RpcId::Int(1),
            params: Some(json!({ "clientInfo": { "name": "oort", "version": "0.1.0" } })),
        };
        let v = serde_json::to_value(&req).unwrap();
        assert!(v.get("jsonrpc").is_none());
        assert_eq!(v["method"], "initialize");
        assert_eq!(v["id"], 1);
    }

    #[test]
    fn classifies_incoming_frames() {
        let resp = IncomingFrame::parse(json!({ "id": 1, "result": { "ok": true } })).unwrap();
        assert!(matches!(
            resp,
            IncomingFrame::Response {
                id: RpcId::Int(1),
                ..
            }
        ));

        let req = IncomingFrame::parse(json!({
            "id": "srv-1",
            "method": "item/commandExecution/requestApproval",
            "params": { "itemId": "i1", "command": "ls" }
        }))
        .unwrap();
        assert!(matches!(
            req,
            IncomingFrame::ServerRequest {
                id: RpcId::Str(_),
                ..
            }
        ));

        let notif = IncomingFrame::parse(json!({
            "method": "item/agentMessage/delta",
            "params": { "delta": "hi" }
        }))
        .unwrap();
        assert!(matches!(notif, IncomingFrame::Notification { .. }));
    }

    #[test]
    fn unknown_notification_and_item_degrade_gracefully() {
        let n = CodexNotification::parse("future/newEvent".into(), json!({ "x": 1 }));
        assert!(
            matches!(n, CodexNotification::Unknown { method, .. } if method == "future/newEvent")
        );

        let item: ThreadItem = serde_json::from_value(json!({
            "type": "futureWidgetItem",
            "id": "w1",
            "payload": { "a": 1 }
        }))
        .unwrap();
        assert!(matches!(item, ThreadItem::Unknown(_)));
    }

    #[test]
    fn parses_real_world_codex_app_server_fixtures() {
        // Fixture 1: item/started commandExecution
        let n = CodexNotification::parse(
            "item/started".into(),
            json!({
                "threadId": "thr_1",
                "turnId": "turn_1",
                "item": {
                    "type": "commandExecution",
                    "id": "call_1",
                    "command": "cargo test",
                    "cwd": "/repo",
                    "status": "inProgress",
                    "commandActions": []
                }
            }),
        );
        assert!(matches!(
            n,
            CodexNotification::ItemStarted {
                item: ThreadItem::CommandExecution { command, .. },
                ..
            } if command == "cargo test"
        ));

        // Fixture 2: thread/goal/updated
        let g = CodexNotification::parse(
            "thread/goal/updated".into(),
            json!({
                "threadId": "thr_1",
                "goal": {
                    "threadId": "thr_1",
                    "objective": "Ship Phase 3",
                    "status": "active",
                    "tokenBudget": 100000,
                    "tokensUsed": 4200,
                    "timeUsedSeconds": 18
                }
            }),
        );
        assert!(matches!(
            g,
            CodexNotification::ThreadGoalUpdated { goal, .. }
                if goal.objective == "Ship Phase 3" && goal.tokens_used == Some(4200)
        ));

        // Fixture 3: thread/tokenUsage/updated
        let u = CodexNotification::parse(
            "thread/tokenUsage/updated".into(),
            json!({
                "threadId": "thr_1",
                "turnId": "turn_1",
                "tokenUsage": {
                    "total": {
                        "totalTokens": 1500,
                        "inputTokens": 1000,
                        "cachedInputTokens": 200,
                        "outputTokens": 500,
                        "reasoningOutputTokens": 100
                    },
                    "modelContextWindow": 200000
                }
            }),
        );
        assert!(matches!(
            u,
            CodexNotification::ThreadTokenUsageUpdated { token_usage, .. }
                if token_usage.model_context_window == Some(200_000)
                    && token_usage.total.as_ref().is_some_and(|t| t.input_tokens == 1000)
        ));
    }
}
