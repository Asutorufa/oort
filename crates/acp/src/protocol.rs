//! The subset of ACP v1 (<https://agentclientprotocol.com>) a client needs, as lenient serde
//! types: unknown fields are ignored and unknown `session/update` kinds are kept as
//! [`SessionUpdate::Unknown`], so newer agents keep working.
//!
//! Field names follow the published schema (`agent-client-protocol-schema`, camelCase JSON).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The protocol version this client speaks.
pub const PROTOCOL_VERSION: u16 = 1;

pub mod method {
    pub const INITIALIZE: &str = "initialize";
    pub const AUTHENTICATE: &str = "authenticate";
    pub const SESSION_NEW: &str = "session/new";
    pub const SESSION_LOAD: &str = "session/load";
    pub const SESSION_PROMPT: &str = "session/prompt";
    pub const SESSION_CANCEL: &str = "session/cancel";
    pub const SESSION_SET_MODE: &str = "session/set_mode";
    pub const SESSION_SET_CONFIG_OPTION: &str = "session/set_config_option";
    pub const SESSION_UPDATE: &str = "session/update";
    pub const SESSION_REQUEST_PERMISSION: &str = "session/request_permission";
}

// ----- initialize ------------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeRequest {
    pub protocol_version: u16,
    pub client_capabilities: ClientCapabilities,
    pub client_info: Implementation,
}

/// Oort does not offer the optional `fs/*` and `terminal/*` client methods: agents use their own
/// tools, and Oort observes their effects (tool calls, the workspace's Git diff).
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientCapabilities {
    pub fs: FsCapabilities,
    pub terminal: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FsCapabilities {
    pub read_text_file: bool,
    pub write_text_file: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Implementation {
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default)]
    pub version: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeResponse {
    #[serde(default)]
    pub protocol_version: u16,
    #[serde(default)]
    pub agent_capabilities: AgentCapabilities,
    #[serde(default)]
    pub auth_methods: Vec<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_info: Option<Implementation>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentCapabilities {
    #[serde(default)]
    pub load_session: bool,
    #[serde(default)]
    pub prompt_capabilities: PromptCapabilities,
    #[serde(default)]
    pub mcp_capabilities: McpCapabilities,
    /// Newer, optional session methods (`resume`, `fork`, `list`, …) as advertised.
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub session_capabilities: Value,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptCapabilities {
    #[serde(default)]
    pub image: bool,
    #[serde(default)]
    pub audio: bool,
    #[serde(default)]
    pub embedded_context: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpCapabilities {
    #[serde(default)]
    pub http: bool,
    #[serde(default)]
    pub sse: bool,
}

// ----- sessions --------------------------------------------------------------------------------

/// An MCP server the agent should connect to (`session/new.mcpServers`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum McpServer {
    Http {
        #[serde(rename = "type")]
        kind: McpHttpKind,
        name: String,
        url: String,
        headers: Vec<NameValue>,
    },
    Stdio {
        name: String,
        command: String,
        args: Vec<String>,
        env: Vec<NameValue>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpHttpKind {
    Http,
    Sse,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NameValue {
    pub name: String,
    pub value: String,
}

impl NameValue {
    pub fn list(map: &BTreeMap<String, String>) -> Vec<Self> {
        map.iter()
            .map(|(name, value)| Self {
                name: name.clone(),
                value: value.clone(),
            })
            .collect()
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NewSessionRequest {
    pub cwd: String,
    pub mcp_servers: Vec<McpServer>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadSessionRequest {
    pub session_id: String,
    pub cwd: String,
    pub mcp_servers: Vec<McpServer>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewSessionResponse {
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modes: Option<SessionModeState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_options: Option<Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadSessionResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modes: Option<SessionModeState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_options: Option<Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionModeState {
    pub current_mode_id: String,
    #[serde(default)]
    pub available_modes: Vec<SessionMode>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionMode {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptRequest {
    pub session_id: String,
    pub prompt: Vec<ContentBlock>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptResponse {
    /// `end_turn`, `max_tokens`, `max_turn_requests`, `refusal` or `cancelled`.
    #[serde(default)]
    pub stop_reason: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CancelNotification {
    pub session_id: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetModeRequest {
    pub session_id: String,
    pub mode_id: String,
}

// ----- session config options (model, thought level, ...) -------------------------------------

/// `session/set_config_option`: `value` is a select option's value id, or a boolean for a
/// boolean option (sent with `"type": "boolean"`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetConfigOptionRequest {
    pub session_id: String,
    pub config_id: String,
    #[serde(flatten)]
    pub value: ConfigValue,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ConfigValue {
    Bool {
        #[serde(rename = "type")]
        kind: BooleanTag,
        value: bool,
    },
    Id {
        value: String,
    },
}

impl ConfigValue {
    pub fn id(v: impl Into<String>) -> Self {
        Self::Id { value: v.into() }
    }
    pub fn bool(value: bool) -> Self {
        Self::Bool {
            kind: BooleanTag::Boolean,
            value,
        }
    }

    /// From a plain JSON scalar: a string is a value id, a boolean a toggle.
    pub fn from_json(v: &Value) -> Option<Self> {
        match v {
            Value::String(s) => Some(Self::id(s.clone())),
            Value::Bool(b) => Some(Self::bool(*b)),
            _ => None,
        }
    }

    /// The plain JSON scalar ([`Self::from_json`]'s inverse).
    pub fn to_json(&self) -> Value {
        match self {
            Self::Id { value } => Value::String(value.clone()),
            Self::Bool { value, .. } => Value::Bool(*value),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BooleanTag {
    Boolean,
}

/// One selectable value of a `select` option, with the group it is listed under (if any).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigChoice {
    pub value: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
}

/// A session configuration option the agent advertises (`configOptions`), normalized: grouped
/// select options are flattened with their group name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigOption {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// `mode`, `model`, `model_config`, `thought_level`, or an agent's own (`_…`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(flatten)]
    pub kind: ConfigKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ConfigKind {
    Select {
        current_value: String,
        options: Vec<ConfigChoice>,
    },
    Boolean {
        current_value: bool,
    },
}

impl ConfigOption {
    /// Whether `value` is one this option accepts.
    pub fn accepts(&self, value: &ConfigValue) -> bool {
        match (&self.kind, value) {
            (ConfigKind::Select { options, .. }, ConfigValue::Id { value }) => {
                options.iter().any(|o| &o.value == value)
            }
            (ConfigKind::Boolean { .. }, ConfigValue::Bool { .. }) => true,
            _ => false,
        }
    }

    pub fn current(&self) -> ConfigValue {
        match &self.kind {
            ConfigKind::Select { current_value, .. } => ConfigValue::id(current_value.clone()),
            ConfigKind::Boolean { current_value } => ConfigValue::bool(*current_value),
        }
    }
}

/// Parses an agent's `configOptions` array leniently: entries Oort does not understand are
/// skipped, as the spec asks of clients.
pub fn parse_config_options(v: &Value) -> Vec<ConfigOption> {
    let str_of = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    let choice = |o: &Value, group: Option<&str>| -> Option<ConfigChoice> {
        Some(ConfigChoice {
            value: str_of(o, "value")?,
            name: str_of(o, "name").or_else(|| str_of(o, "value"))?,
            description: str_of(o, "description"),
            group: group.map(str::to_string),
        })
    };
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|o| {
            let kind = match o.get("type").and_then(Value::as_str) {
                Some("select") => {
                    let mut options = vec![];
                    for item in o
                        .get("options")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                    {
                        if let Some(inner) = item.get("options").and_then(Value::as_array) {
                            let group = str_of(item, "name").or_else(|| str_of(item, "group"));
                            options
                                .extend(inner.iter().filter_map(|c| choice(c, group.as_deref())));
                        } else if let Some(c) = choice(item, None) {
                            options.push(c);
                        }
                    }
                    ConfigKind::Select {
                        current_value: str_of(o, "currentValue")?,
                        options,
                    }
                }
                Some("boolean") => ConfigKind::Boolean {
                    current_value: o.get("currentValue")?.as_bool()?,
                },
                _ => return None,
            };
            Some(ConfigOption {
                id: str_of(o, "id")?,
                name: str_of(o, "name").or_else(|| str_of(o, "id"))?,
                description: str_of(o, "description"),
                category: str_of(o, "category"),
                kind,
            })
        })
        .collect()
}

// ----- content ---------------------------------------------------------------------------------

/// Prompt content sent to the agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentBlock {
    Text {
        text: String,
    },
    Image {
        data: String,
        #[serde(rename = "mimeType")]
        mime_type: String,
    },
    Resource {
        resource: EmbeddedResource,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmbeddedResource {
    pub uri: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
}

/// The text of a content block received from the agent (`text`, embedded text resources and
/// resource links), if it has one.
pub fn content_text(block: &Value) -> Option<String> {
    match block.get("type").and_then(Value::as_str)? {
        "text" => block
            .get("text")
            .and_then(Value::as_str)
            .map(str::to_string),
        "resource" => block
            .pointer("/resource/text")
            .and_then(Value::as_str)
            .map(str::to_string),
        "resource_link" => block
            .get("uri")
            .and_then(Value::as_str)
            .map(|u| format!("[{u}]")),
        _ => None,
    }
}

// ----- session/update --------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionNotification {
    pub session_id: String,
    pub update: SessionUpdate,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "sessionUpdate", rename_all = "snake_case")]
pub enum SessionUpdate {
    UserMessageChunk(ContentChunk),
    AgentMessageChunk(ContentChunk),
    AgentThoughtChunk(ContentChunk),
    ToolCall(ToolCallUpdate),
    ToolCallUpdate(ToolCallUpdate),
    Plan(Plan),
    AvailableCommandsUpdate(AvailableCommands),
    CurrentModeUpdate(CurrentMode),
    ConfigOptionUpdate(Value),
    SessionInfoUpdate(Value),
    UsageUpdate(Value),
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ContentChunk {
    pub content: Value,
}

/// A `tool_call` (all fields set) or `tool_call_update` (only the changed ones).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCallUpdate {
    pub tool_call_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// `read`, `edit`, `delete`, `move`, `search`, `execute`, `think`, `fetch`, `other`, …
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// `pending`, `in_progress`, `completed` or `failed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<Vec<Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locations: Option<Vec<Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_input: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_output: Option<Value>,
}

impl ToolCallUpdate {
    /// `completed` or `failed`.
    pub fn is_terminal(&self) -> bool {
        matches!(self.status.as_deref(), Some("completed" | "failed"))
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Plan {
    #[serde(default)]
    pub entries: Vec<PlanEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanEntry {
    pub content: String,
    #[serde(default)]
    pub priority: String,
    /// `pending`, `in_progress` or `completed`.
    #[serde(default)]
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AvailableCommands {
    #[serde(default)]
    pub available_commands: Vec<AvailableCommand>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AvailableCommand {
    pub name: String,
    #[serde(default)]
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CurrentMode {
    pub current_mode_id: String,
}

// ----- session/request_permission --------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestPermissionRequest {
    pub session_id: String,
    pub tool_call: ToolCallUpdate,
    #[serde(default)]
    pub options: Vec<PermissionOption>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionOption {
    pub option_id: String,
    #[serde(default)]
    pub name: String,
    /// `allow_once`, `allow_always`, `reject_once` or `reject_always`.
    pub kind: String,
}

/// The client's answer to `session/request_permission`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionOutcome {
    Selected(String),
    Cancelled,
}

impl PermissionOutcome {
    pub fn to_response(&self) -> Value {
        match self {
            Self::Selected(id) => {
                serde_json::json!({ "outcome": { "outcome": "selected", "optionId": id } })
            }
            Self::Cancelled => serde_json::json!({ "outcome": { "outcome": "cancelled" } }),
        }
    }
}

/// What the user (or a policy) decided about a permission request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionChoice {
    AllowOnce,
    AllowAlways,
    RejectOnce,
}

/// The agent's option that best matches `choice` (falling back to the nearest kind).
pub fn pick_option(options: &[PermissionOption], choice: PermissionChoice) -> PermissionOutcome {
    let order: &[&str] = match choice {
        PermissionChoice::AllowAlways => &["allow_always", "allow_once"],
        PermissionChoice::AllowOnce => &["allow_once", "allow_always"],
        PermissionChoice::RejectOnce => &["reject_once", "reject_always"],
    };
    order
        .iter()
        .find_map(|kind| options.iter().find(|o| o.kind == *kind))
        .map(|o| PermissionOutcome::Selected(o.option_id.clone()))
        .unwrap_or(PermissionOutcome::Cancelled)
}

// ----- JSON-RPC --------------------------------------------------------------------------------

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
    pub const INTERNAL: i64 = -32603;

    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn config_options_parse_leniently() {
        let v = json!([
            {"id": "model", "name": "Model", "category": "model", "type": "select", "currentValue": "a",
             "options": [{"value": "a", "name": "A"}, {"value": "b", "name": "B", "description": "big"}]},
            {"id": "effort", "name": "Effort", "category": "thought_level", "type": "select", "currentValue": "low",
             "options": [{"group": "g", "name": "Levels", "options": [{"value": "low", "name": "Low"}]}]},
            {"id": "fast", "name": "Fast", "type": "boolean", "currentValue": true},
            {"id": "weird", "name": "Weird", "type": "slider", "currentValue": 3},
            {"name": "no id", "type": "boolean", "currentValue": false}
        ]);
        let o = parse_config_options(&v);
        assert_eq!(o.len(), 3);
        assert_eq!(o[0].category.as_deref(), Some("model"));
        let ConfigKind::Select { options, .. } = &o[1].kind else {
            panic!()
        };
        assert_eq!(options[0].group.as_deref(), Some("Levels"));
        assert!(o[0].accepts(&ConfigValue::id("b")));
        assert!(!o[0].accepts(&ConfigValue::id("z")));
        assert!(o[2].accepts(&ConfigValue::bool(false)));
        assert_eq!(
            serde_json::to_value(SetConfigOptionRequest {
                session_id: "s".into(),
                config_id: "fast".into(),
                value: ConfigValue::bool(false),
            })
            .unwrap(),
            json!({"sessionId": "s", "configId": "fast", "type": "boolean", "value": false})
        );
        assert_eq!(
            serde_json::to_value(SetConfigOptionRequest {
                session_id: "s".into(),
                config_id: "model".into(),
                value: ConfigValue::id("b"),
            })
            .unwrap(),
            json!({"sessionId": "s", "configId": "model", "value": "b"})
        );
    }

    #[test]
    fn parses_updates_leniently() {
        let n: SessionNotification = serde_json::from_value(json!({
            "sessionId": "s1",
            "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "hi"}}
        }))
        .unwrap();
        let SessionUpdate::AgentMessageChunk(c) = n.update else {
            panic!()
        };
        assert_eq!(content_text(&c.content).as_deref(), Some("hi"));

        let n: SessionNotification = serde_json::from_value(json!({
            "sessionId": "s1",
            "update": {"sessionUpdate": "something_new", "x": 1}
        }))
        .unwrap();
        assert_eq!(n.update, SessionUpdate::Unknown);

        let n: SessionNotification = serde_json::from_value(json!({
            "sessionId": "s1",
            "update": {"sessionUpdate": "tool_call", "toolCallId": "t1", "title": "Read", "kind": "read", "status": "pending", "rawInput": {"path": "a"}}
        }))
        .unwrap();
        let SessionUpdate::ToolCall(t) = n.update else {
            panic!()
        };
        assert_eq!(t.tool_call_id, "t1");
        assert!(!t.is_terminal());
    }

    #[test]
    fn mcp_servers_serialize_like_the_schema() {
        let stdio = McpServer::Stdio {
            name: "fs".into(),
            command: "npx".into(),
            args: vec!["-y".into()],
            env: vec![NameValue {
                name: "A".into(),
                value: "b".into(),
            }],
        };
        assert_eq!(
            serde_json::to_value(&stdio).unwrap(),
            json!({"name": "fs", "command": "npx", "args": ["-y"], "env": [{"name": "A", "value": "b"}]})
        );
        let http = McpServer::Http {
            kind: McpHttpKind::Http,
            name: "oort".into(),
            url: "http://x".into(),
            headers: vec![],
        };
        assert_eq!(
            serde_json::to_value(&http).unwrap(),
            json!({"type": "http", "name": "oort", "url": "http://x", "headers": []})
        );
    }

    #[test]
    fn picks_nearest_permission_option() {
        let opts = vec![
            PermissionOption {
                option_id: "a1".into(),
                name: "Allow".into(),
                kind: "allow_once".into(),
            },
            PermissionOption {
                option_id: "r1".into(),
                name: "Reject".into(),
                kind: "reject_once".into(),
            },
        ];
        assert_eq!(
            pick_option(&opts, PermissionChoice::AllowAlways),
            PermissionOutcome::Selected("a1".into())
        );
        assert_eq!(
            pick_option(&opts, PermissionChoice::RejectOnce),
            PermissionOutcome::Selected("r1".into())
        );
        assert_eq!(
            pick_option(&[], PermissionChoice::AllowOnce),
            PermissionOutcome::Cancelled
        );
    }
}
