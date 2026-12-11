//! Thread items carried by `item/*` notifications and `thread/read`.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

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
        receiver_thread_ids: Vec<String>,
        new_thread_id: Option<String>,
        prompt: Option<String>,
        model: Option<String>,
        reasoning_effort: Option<String>,
        agent_status: Option<Value>,
        raw: Value,
    },
    SubAgentActivity {
        id: String,
        agent_path: String,
        agent_thread_id: String,
        kind: String,
        model: Option<String>,
        reasoning_effort: Option<String>,
        raw: Value,
    },
    DynamicToolCall {
        id: String,
        tool: String,
        namespace: Option<String>,
        status: String,
        arguments: Value,
        content_items: Option<Value>,
        success: Option<bool>,
        duration_ms: Option<u64>,
        raw: Value,
    },
    ImageGeneration {
        id: String,
        status: String,
        revised_prompt: Option<String>,
        saved_path: Option<String>,
        failure: Option<Value>,
        raw: Value,
    },
    EnteredReviewMode {
        id: String,
        review: String,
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
    /// A review turn's findings, as the TUI renders them.
    ExitedReviewMode {
        id: String,
        review: String,
    },
    ContextCompaction {
        id: String,
    },
    Sleep {
        id: String,
        duration_ms: Option<u64>,
        started_at_ms: Option<u64>,
        completed_at_ms: Option<u64>,
        raw: Value,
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
            "collabAgentToolCall" | "collabToolCall" => {
                let mut receiver_thread_ids = str_list("receiverThreadIds");
                let receiver_thread_id = s("receiverThreadId");
                let new_thread_id = s("newThreadId");
                if receiver_thread_ids.is_empty() {
                    if let Some(id) = receiver_thread_id.as_ref() {
                        receiver_thread_ids.push(id.clone());
                    }
                    if let Some(id) = new_thread_id.as_ref()
                        && !receiver_thread_ids.contains(id)
                    {
                        receiver_thread_ids.push(id.clone());
                    }
                }
                Self::CollabToolCall {
                    id,
                    tool: s("tool").unwrap_or_else(|| "collab".into()),
                    status: s("status").unwrap_or_else(|| "inProgress".into()),
                    sender_thread_id: s("senderThreadId"),
                    receiver_thread_id,
                    receiver_thread_ids,
                    new_thread_id,
                    prompt: s("prompt"),
                    model: s("model"),
                    reasoning_effort: s("reasoningEffort"),
                    agent_status: obj
                        .get("agentsStates")
                        .or_else(|| obj.get("agentStatus"))
                        .cloned()
                        .filter(|a| !a.is_null()),
                    raw: v,
                }
            }
            "subAgentActivity" => Self::SubAgentActivity {
                id,
                agent_path: s("agentPath").unwrap_or_default(),
                agent_thread_id: s("agentThreadId").unwrap_or_default(),
                kind: s("kind").unwrap_or_else(|| "started".into()),
                model: s("model"),
                reasoning_effort: s("reasoningEffort"),
                raw: v,
            },
            "dynamicToolCall" => Self::DynamicToolCall {
                id,
                tool: s("tool").unwrap_or_else(|| "dynamic_tool".into()),
                namespace: s("namespace"),
                status: s("status").unwrap_or_else(|| "inProgress".into()),
                arguments: obj
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| Value::Object(Map::new())),
                content_items: obj.get("contentItems").cloned().filter(|c| !c.is_null()),
                success: obj.get("success").and_then(Value::as_bool),
                duration_ms: obj.get("durationMs").and_then(Value::as_u64),
                raw: v,
            },
            "imageGeneration" => Self::ImageGeneration {
                id,
                status: s("status").unwrap_or_else(|| "inProgress".into()),
                revised_prompt: s("revisedPrompt"),
                saved_path: s("savedPath"),
                failure: obj.get("failure").cloned().filter(|f| !f.is_null()),
                raw: v,
            },
            "enteredReviewMode" => Self::EnteredReviewMode {
                id,
                review: s("review").unwrap_or_default(),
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
            "exitedReviewMode" => Self::ExitedReviewMode {
                id,
                review: s("review").unwrap_or_default(),
            },
            "contextCompaction" => Self::ContextCompaction { id },
            "sleep" => Self::Sleep {
                id,
                duration_ms: obj.get("durationMs").and_then(Value::as_u64),
                started_at_ms: obj.get("startedAtMs").and_then(Value::as_u64),
                completed_at_ms: obj.get("completedAtMs").and_then(Value::as_u64),
                raw: v,
            },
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
            | Self::SubAgentActivity { raw, .. }
            | Self::DynamicToolCall { raw, .. }
            | Self::ImageGeneration { raw, .. }
            | Self::WebSearch { raw, .. }
            | Self::Sleep { raw, .. } => raw.serialize(serializer),
            Self::EnteredReviewMode { id, review } => serde_json::json!({
                "type": "enteredReviewMode",
                "id": id,
                "review": review,
            })
            .serialize(serializer),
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
            Self::ExitedReviewMode { id, review } => serde_json::json!({
                "type": "exitedReviewMode",
                "id": id,
                "review": review,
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
