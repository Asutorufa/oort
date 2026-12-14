//! Types of the newer MCP features: elicitation, progress, tasks (2025-11-25) and the skills
//! extension (`io.modelcontextprotocol/skills`, SEP-2640).

use std::collections::BTreeMap;

use oort_agent::{ElicitationKind, ElicitationResponse};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::RpcError;

/// `_meta` key tying a message to a task.
pub const RELATED_TASK_META: &str = "io.modelcontextprotocol/related-task";
/// Identifier of the skills extension.
pub const SKILLS_EXTENSION: &str = "io.modelcontextprotocol/skills";

// ----- Tools: execution ----------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TaskSupport {
    #[default]
    Forbidden,
    Optional,
    Required,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolExecution {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_support: Option<TaskSupport>,
}

// ----- Progress ------------------------------------------------------------------------------

/// `notifications/progress` of one request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    #[serde(default)]
    pub progress: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl Progress {
    /// One line for a live tool output, e.g. `Indexing (3/10)`.
    pub fn line(&self) -> String {
        let n = |v: f64| {
            if v.fract() == 0.0 && v.abs() < 1e15 {
                format!("{}", v as i64)
            } else {
                format!("{v:.2}")
            }
        };
        let count = match self.total {
            Some(t) if t > 0.0 => format!("{}/{}", n(self.progress), n(t)),
            _ => n(self.progress),
        };
        match self.message.as_deref().map(str::trim) {
            Some(m) if !m.is_empty() && self.total.is_none() && self.progress == 0.0 => {
                m.to_string()
            }
            Some(m) if !m.is_empty() => format!("{m} ({count})"),
            _ => format!("progress: {count}"),
        }
    }
}

/// The request a `progressToken` (or `requestId`) names: this client only sends numbers.
pub fn token_id(v: &Value) -> Option<u64> {
    v.as_u64()
        .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
}

// ----- Elicitation ---------------------------------------------------------------------------

/// Decodes `elicitation/create` params (a missing `mode` is a form).
pub fn parse_elicitation(params: &Value) -> Result<(String, ElicitationKind), RpcError> {
    let message = params
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let kind = match params.get("mode").and_then(Value::as_str).unwrap_or("form") {
        "form" => ElicitationKind::Form {
            schema: params
                .get("requestedSchema")
                .cloned()
                .unwrap_or_else(|| json!({ "type": "object", "properties": {} })),
        },
        "url" => ElicitationKind::Url {
            url: params
                .get("url")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    RpcError::new(RpcError::INVALID_PARAMS, "url elicitation needs `url`")
                })?
                .to_string(),
            elicitation_id: params
                .get("elicitationId")
                .and_then(Value::as_str)
                .map(str::to_string),
        },
        other => {
            return Err(RpcError::new(
                RpcError::INVALID_PARAMS,
                format!("unsupported elicitation mode `{other}`"),
            ));
        }
    };
    Ok((message, kind))
}

/// The `elicitation/create` result for an answer.
pub fn elicitation_result(answer: &ElicitationResponse) -> Value {
    serde_json::to_value(answer).unwrap_or_else(|_| json!({ "action": "cancel" }))
}

/// The task id in a message's `_meta`, if it belongs to one.
pub fn related_task(params: &Value) -> Option<String> {
    params
        .pointer("/_meta")
        .and_then(|m| m.get(RELATED_TASK_META))
        .and_then(|t| t.get("taskId"))
        .and_then(Value::as_str)
        .map(str::to_string)
}

// ----- Tasks ---------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Working,
    InputRequired,
    Completed,
    Failed,
    Cancelled,
    #[serde(other)]
    Unknown,
}

impl TaskStatus {
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpTask {
    pub task_id: String,
    pub status: TaskStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_updated_at: Option<String>,
    /// Milliseconds the task is kept (`null`: unlimited).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttl: Option<u64>,
    /// Suggested milliseconds between `tasks/get` polls.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poll_interval: Option<u64>,
}

/// The answer to a task-augmented request: `{"task": {...}}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CreateTaskResult {
    pub task: McpTask,
}

impl CreateTaskResult {
    /// The task, if `result` is a `CreateTaskResult` (a server may answer directly instead).
    pub fn of(result: &Value) -> Option<McpTask> {
        let task = result.get("task")?;
        // A `CallToolResult` never has `task`, but stay strict: a task needs an id and status.
        serde_json::from_value(task.clone()).ok()
    }
}

// ----- Skills extension ----------------------------------------------------------------------

/// One file of a skill.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillResource {
    pub uri: String,
    /// `sha256:` + 64 lowercase hex digits of the raw bytes.
    pub digest: String,
    pub size: u64,
}

/// A skill's files: listed (complete), or `"dynamic"` (not content-bound).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SkillResources {
    Listed(Vec<SkillResource>),
    Dynamic(DynamicMarker),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DynamicMarker {
    Dynamic,
}

/// A `skills/list` / `skills/get` entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpSkill {
    /// The `SKILL.md` URI (`skill://…/SKILL.md`).
    pub uri: String,
    /// The `SKILL.md` frontmatter as JSON (`name` and `description` always present).
    #[serde(default)]
    pub frontmatter: BTreeMap<String, Value>,
    pub resources: SkillResources,
    #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Value>,
}

impl McpSkill {
    pub fn name(&self) -> &str {
        self.frontmatter
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
    }

    pub fn description(&self) -> &str {
        self.frontmatter
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or_default()
    }

    pub fn files(&self) -> Option<&[SkillResource]> {
        match &self.resources {
            SkillResources::Listed(r) => Some(r),
            SkillResources::Dynamic(_) => None,
        }
    }

    /// The `SKILL.md` file entry.
    pub fn skill_md(&self) -> Option<&SkillResource> {
        self.files()?.iter().find(|r| r.uri == self.uri)
    }

    /// What an approval is bound to: every file's URI, digest and size. `None` for a
    /// `"dynamic"` skill, which cannot be approved by content.
    pub fn fingerprint(&self) -> Option<String> {
        let mut files: Vec<_> = self.files()?.iter().collect();
        files.sort_by(|a, b| a.uri.cmp(&b.uri));
        let mut h = Sha256::new();
        for f in files {
            h.update(f.uri.as_bytes());
            h.update([0]);
            h.update(f.digest.as_bytes());
            h.update([0]);
            h.update(f.size.to_string().as_bytes());
            h.update(b"\n");
        }
        Some(format!("sha256:{}", hex(&h.finalize())))
    }

    /// Checks the entry's own invariants (URI shape, name, file list).
    pub fn validate(&self) -> Result<(), String> {
        let name = self.name();
        if name.is_empty() {
            return Err(format!("skill `{}` has no name", self.uri));
        }
        let Some(path) = self
            .uri
            .strip_prefix("skill://")
            .and_then(|p| p.strip_suffix("/SKILL.md"))
        else {
            return Err(format!("`{}` is not a skill:// SKILL.md URI", self.uri));
        };
        if path.rsplit('/').next() != Some(name) {
            return Err(format!(
                "skill `{name}`: the last segment of `{}` must be its name",
                self.uri
            ));
        }
        if let Some(files) = self.files() {
            let root = format!("skill://{path}/");
            if let Some(f) = files.iter().find(|f| !f.uri.starts_with(&root)) {
                return Err(format!("skill `{name}`: `{}` is outside the skill", f.uri));
            }
            if self.skill_md().is_none() {
                return Err(format!("skill `{name}`: SKILL.md is not in its resources"));
            }
            let total: u64 = files.iter().map(|f| f.size).sum();
            if files.len() > MAX_SKILL_FILES || total > MAX_SKILL_BYTES {
                return Err(format!("skill `{name}` is too large"));
            }
        }
        Ok(())
    }
}

/// Limits every host must support (and this one enforces).
pub const MAX_SKILL_FILES: usize = 512;
pub const MAX_SKILL_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListSkillsResult {
    #[serde(default)]
    pub skills: Vec<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

/// Checks `bytes` against a file entry's size and digest.
pub fn verify_digest(file: &SkillResource, bytes: &[u8]) -> Result<(), String> {
    if bytes.len() as u64 != file.size {
        return Err(format!(
            "`{}`: {} bytes, expected {}",
            file.uri,
            bytes.len(),
            file.size
        ));
    }
    let got = format!("sha256:{}", hex(&Sha256::digest(bytes)));
    if got != file.digest.to_ascii_lowercase() {
        return Err(format!("`{}`: digest mismatch", file.uri));
    }
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}
