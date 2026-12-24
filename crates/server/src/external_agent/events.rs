//! Backend-agnostic upward event stream emitted by external agent drivers (#176).
//!
//! Protocol adapters (such as `crate::acp`) translate their native wire notifications and
//! bidirectional requests into [`ExternalEvent`] so Oort's session runner, approval flow,
//! filesystem proxy, and terminal manager stay completely independent of wire protocols.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::driver::{ExternalConfigOption, ExternalTurnOutcome, GoalSnapshot};

/// One event delivered from an external agent backend to Oort's session runner.
pub enum ExternalEvent {
    Update(ExternalUpdate),
    Permission(ExternalPermissionRequest),
    Elicitation(ExternalElicitationRequest),
    ElicitationComplete,
    FsRead(ExternalFsReadRequest),
    FsWrite(ExternalFsWriteRequest),
    TerminalCreate(ExternalTerminalCreateRequest),
    TerminalOutput(ExternalTerminalOutputRequest),
    TerminalWaitForExit(ExternalTerminalWaitForExitRequest),
    TerminalKill(ExternalTerminalKillRequest),
    TerminalRelease(ExternalTerminalReleaseRequest),
}

/// Non-interactive session update from an external agent.
#[derive(Debug, Clone)]
pub enum ExternalUpdate {
    AgentThoughtDelta(String),
    AgentTextDelta(String),
    AgentImage {
        mime_type: String,
        data_base64: String,
    },
    ToolCall(ExternalToolCallUpdate),
    ToolCallUpdate(ExternalToolCallUpdate),
    Plan(Vec<ExternalPlanEntry>),
    CurrentMode(String),
    AvailableCommands(Vec<Value>),
    ConfigOptions(Vec<ExternalConfigOption>),
    Usage(ExternalUsageUpdate),
    SessionInfo(ExternalSessionInfoUpdate),
    /// The account's latest quota (replaces the previous snapshot).
    RateLimits(ExternalRateLimits),
    /// The agent began a turn of its own, with no prompt from Oort (e.g. a goal continuation,
    /// #183). Backends that send this also send [`ExternalUpdate::TurnEnded`], so the runner ends
    /// such a turn on it instead of guessing from a quiet period.
    TurnStarted,
    /// A turn the agent began by itself ([`ExternalUpdate::TurnStarted`]) ended.
    TurnEnded(ExternalTurnOutcome),
    /// The agent began summarizing its own context (#183).
    CompactionStarted,
    /// The agent's context was summarized. Oort's history is left as it is.
    Compacted,
    /// Something to tell the user that changes nothing in the history.
    Notice(ExternalNotice),
    /// The agent no longer waits for the request with this [key](ExternalPermissionRequest::key)
    /// (answered elsewhere, timed out, cancelled): its card goes away.
    RequestResolved(String),
    /// Activity of a subagent the agent spawned (#181), mirrored into a read-only child session.
    Subagent {
        /// The backend's id of the subagent (e.g. its Codex thread id).
        child_id: String,
        event: Box<ExternalSubagentEvent>,
    },
}

/// A notice from an external agent: a waiting status, or (`Info`, `Warning`) kept in the chat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExternalNotice {
    /// A failed request is being retried (rate limit, network): the turn is not stuck.
    Retrying(String),
    /// An MCP server is starting (`done: false`), or no longer is.
    McpStartup {
        name: String,
        done: bool,
    },
    Info(String),
    Warning(String),
}

/// Who a subagent is and which of the parent's tool calls it belongs to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExternalSubagentInfo {
    /// The parent's tool call (external id) that shows this subagent, once known.
    pub tool_call_id: Option<String>,
    /// The subagent that spawned this one (nested subagents), `None` for the agent itself.
    pub parent_child_id: Option<String>,
    /// Display name (an agent path such as `/root/research`, or a nickname).
    pub label: Option<String>,
    pub role: Option<String>,
    pub model: Option<String>,
}

/// One event of a subagent.
#[derive(Debug, Clone)]
pub enum ExternalSubagentEvent {
    /// The subagent became known or its details changed.
    Linked(ExternalSubagentInfo),
    /// Input the subagent was given (its task or a follow-up), shown as a user message.
    Prompt(String),
    TurnStarted,
    /// Its turn ended; `error` when it failed.
    TurnEnded {
        interrupted: bool,
        error: Option<String>,
    },
    /// Its own streaming output (text, thinking, tool calls).
    Update(Box<ExternalUpdate>),
}

/// Normalized tool category used for approval policies and UI display.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExternalToolKind {
    Read,
    Edit,
    Delete,
    Move,
    Search,
    Execute,
    Think,
    Fetch,
    SwitchMode,
    #[default]
    Other,
}

impl ExternalToolKind {
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Edit => "edit",
            Self::Delete => "delete",
            Self::Move => "move",
            Self::Search => "search",
            Self::Execute => "execute",
            Self::Think => "think",
            Self::Fetch => "fetch",
            Self::SwitchMode => "switch_mode",
            Self::Other => "other",
        }
    }
}

/// Normalized lifecycle status of an external agent tool call.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExternalToolStatus {
    #[default]
    Pending,
    InProgress,
    Completed,
    Failed,
}

/// One content block carried by a tool call or tool call update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExternalToolContent {
    Text(String),
    Image {
        mime_type: String,
        data_base64: String,
    },
    Diff {
        path: PathBuf,
        old_text: Option<String>,
        new_text: String,
    },
    Terminal {
        terminal_id: String,
    },
}

/// File path (and optional line number) touched by an external tool call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalToolLocation {
    pub path: PathBuf,
    pub line: Option<u32>,
}

impl ExternalToolLocation {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            line: None,
        }
    }
}

/// Incremental update to an external tool call.
#[derive(Debug, Clone, Default)]
pub struct ExternalToolCallUpdate {
    pub id: String,
    pub title: Option<String>,
    pub name: Option<String>,
    pub kind: Option<ExternalToolKind>,
    pub status: Option<ExternalToolStatus>,
    pub content: Option<Vec<ExternalToolContent>>,
    pub locations: Option<Vec<ExternalToolLocation>>,
    pub raw_input: Option<Value>,
    pub raw_output: Option<Value>,
    pub meta: Option<Map<String, Value>>,
}

/// Merged state of an external tool call tracked during a turn.
#[derive(Debug, Clone, Default)]
pub struct ExternalToolCall {
    pub id: String,
    pub title: String,
    pub name: Option<String>,
    pub kind: ExternalToolKind,
    pub status: ExternalToolStatus,
    pub content: Vec<ExternalToolContent>,
    pub locations: Vec<ExternalToolLocation>,
    pub raw_input: Option<Value>,
    pub raw_output: Option<Value>,
}

impl ExternalToolCall {
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            ..Default::default()
        }
    }

    pub fn from_update(u: &ExternalToolCallUpdate) -> Self {
        let mut c = Self::new(u.id.clone(), "");
        c.apply_update(u.clone());
        c
    }

    pub fn apply_update(&mut self, u: ExternalToolCallUpdate) {
        if let Some(title) = u.title {
            self.title = title;
        }
        if let Some(name) = u.name {
            self.name = Some(name);
        }
        if let Some(kind) = u.kind {
            self.kind = kind;
        }
        if let Some(status) = u.status {
            self.status = status;
        }
        if let Some(content) = u.content {
            self.content = content;
        }
        if let Some(locations) = u.locations {
            self.locations = locations;
        }
        if let Some(raw_input) = u.raw_input {
            self.raw_input = Some(raw_input);
        }
        if let Some(raw_output) = u.raw_output {
            self.raw_output = Some(raw_output);
        }
    }
}

/// Status of a plan step reported by an external agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExternalPlanStatus {
    Pending,
    InProgress,
    Completed,
}

/// One step in an agent-reported plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalPlanEntry {
    pub content: String,
    pub status: ExternalPlanStatus,
}

/// Context occupancy and running cost reported mid-turn or between turns.
#[derive(Debug, Clone)]
pub struct ExternalUsageUpdate {
    /// Raw JSON snapshot stored for the UI context bar (`sessions.acp_usage`), without `_meta`.
    pub raw_json: Value,
    /// Running session cost in USD, if reported in USD with a finite value.
    pub cost_usd: Option<f64>,
}

/// Metadata updates for a session (title and/or goal snapshot).
#[derive(Debug, Clone, Default)]
pub struct ExternalSessionInfoUpdate {
    pub title: Option<String>,
    /// `None` = unchanged, `Some(None)` = goal cleared, `Some(Some(g))` = active goal updated.
    pub goal: Option<Option<GoalSnapshot>>,
}

/// One quota window of an agent's account, such as 5 hours or 7 days.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ExternalRateLimitWindow {
    pub used_percent: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_minutes: Option<i64>,
    /// Unix seconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<i64>,
}

/// Prepaid credits of an agent's account.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ExternalCredits {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_credits: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unlimited: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub balance: Option<String>,
}

/// An agent account's rate limits, as `SessionDetail.acp.rate_limits` shows them.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ExternalRateLimits {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primary: Option<ExternalRateLimitWindow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secondary: Option<ExternalRateLimitWindow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credits: Option<ExternalCredits>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit_name: Option<String>,
    /// Why usage is blocked, e.g. `rate_limit_reached`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reached: Option<String>,
}

/// High-level policy choice for answering a permission request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExternalPermissionChoice {
    AllowOnce,
    AllowAlways,
    RejectOnce,
}

/// Kind of permission option advertised by the agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExternalPermissionKind {
    AllowOnce,
    AllowAlways,
    RejectOnce,
    RejectAlways,
}

impl ExternalPermissionKind {
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::AllowOnce => "allow_once",
            Self::AllowAlways => "allow_always",
            Self::RejectOnce => "reject_once",
            Self::RejectAlways => "reject_always",
        }
    }
}

/// One permission option presented on an approval card (wire-compatible with ACP UI).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalPermissionOption {
    pub option_id: String,
    pub name: String,
    pub kind: ExternalPermissionKind,
}

/// Outcome sent back to the agent for a permission request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExternalPermissionOutcome {
    Selected(String),
    Cancelled,
}

/// Picks the option that best matches `choice` (falling back to the nearest kind).
pub fn pick_permission_option(
    options: &[ExternalPermissionOption],
    choice: ExternalPermissionChoice,
) -> ExternalPermissionOutcome {
    use ExternalPermissionKind::*;
    let order: &[ExternalPermissionKind] = match choice {
        ExternalPermissionChoice::AllowAlways => &[AllowAlways, AllowOnce],
        ExternalPermissionChoice::AllowOnce => &[AllowOnce, AllowAlways],
        ExternalPermissionChoice::RejectOnce => &[RejectOnce, RejectAlways],
    };
    order
        .iter()
        .find_map(|kind| options.iter().find(|o| o.kind == *kind))
        .map(|o| ExternalPermissionOutcome::Selected(o.option_id.clone()))
        .unwrap_or(ExternalPermissionOutcome::Cancelled)
}

/// Finds a permission option by its `option_id` or wire kind name (`allow_always`, …).
pub fn permission_option_named(
    options: &[ExternalPermissionOption],
    answer: &str,
) -> Option<ExternalPermissionOutcome> {
    options
        .iter()
        .find(|o| o.option_id == answer || o.kind.wire_name() == answer)
        .map(|o| ExternalPermissionOutcome::Selected(o.option_id.clone()))
}

/// Bidirectional permission request from an external agent.
pub struct ExternalPermissionRequest {
    pub tool_call: ExternalToolCallUpdate,
    pub options: Vec<ExternalPermissionOption>,
    /// The backend's id of the request, matched by [`ExternalUpdate::RequestResolved`].
    pub key: Option<String>,
    respond: Box<dyn FnOnce(ExternalPermissionOutcome) + Send>,
}

impl ExternalPermissionRequest {
    pub fn new(
        tool_call: ExternalToolCallUpdate,
        options: Vec<ExternalPermissionOption>,
        respond: impl FnOnce(ExternalPermissionOutcome) + Send + 'static,
    ) -> Self {
        Self {
            tool_call,
            options,
            key: None,
            respond: Box::new(respond),
        }
    }

    pub fn with_key(mut self, key: Option<String>) -> Self {
        self.key = key;
        self
    }

    pub fn respond(self, outcome: ExternalPermissionOutcome) {
        (self.respond)(outcome);
    }
}

/// Mode of an interactive user-input elicitation request.
#[derive(Debug, Clone)]
pub enum ExternalElicitationMode {
    Form { requested_schema: Value },
    Url { url: String },
    Other(Value),
}

/// User's response to an elicitation request.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum ExternalElicitationAction {
    Accept {
        #[serde(skip_serializing_if = "Option::is_none")]
        content: Option<BTreeMap<String, Value>>,
    },
    Decline,
    Cancel,
}

/// Bidirectional user-input elicitation request from an external agent.
pub struct ExternalElicitationRequest {
    pub message: String,
    pub mode: ExternalElicitationMode,
    /// The backend's id of the request, matched by [`ExternalUpdate::RequestResolved`].
    pub key: Option<String>,
    respond: Box<dyn FnOnce(ExternalElicitationAction) + Send>,
}

impl ExternalElicitationRequest {
    pub fn new(
        message: String,
        mode: ExternalElicitationMode,
        respond: impl FnOnce(ExternalElicitationAction) + Send + 'static,
    ) -> Self {
        Self {
            message,
            mode,
            key: None,
            respond: Box::new(respond),
        }
    }

    pub fn with_key(mut self, key: Option<String>) -> Self {
        self.key = key;
        self
    }

    pub fn respond(self, action: ExternalElicitationAction) {
        (self.respond)(action);
    }
}

/// Client-side `fs/read_text_file` request from an external agent.
pub struct ExternalFsReadRequest {
    pub path: PathBuf,
    pub line: Option<u32>,
    pub limit: Option<u32>,
    respond: Box<dyn FnOnce(Result<String, String>) + Send>,
}

impl ExternalFsReadRequest {
    pub fn new(
        path: PathBuf,
        line: Option<u32>,
        limit: Option<u32>,
        respond: impl FnOnce(Result<String, String>) + Send + 'static,
    ) -> Self {
        Self {
            path,
            line,
            limit,
            respond: Box::new(respond),
        }
    }

    pub fn respond(self, content: String) {
        (self.respond)(Ok(content));
    }

    pub fn fail(self, error: impl Into<String>) {
        (self.respond)(Err(error.into()));
    }
}

/// Client-side `fs/write_text_file` request from an external agent.
pub struct ExternalFsWriteRequest {
    pub path: PathBuf,
    pub content: String,
    respond: Box<dyn FnOnce(Result<(), String>) + Send>,
}

impl ExternalFsWriteRequest {
    pub fn new(
        path: PathBuf,
        content: String,
        respond: impl FnOnce(Result<(), String>) + Send + 'static,
    ) -> Self {
        Self {
            path,
            content,
            respond: Box::new(respond),
        }
    }

    pub fn respond(self) {
        (self.respond)(Ok(()));
    }

    pub fn fail(self, error: impl Into<String>) {
        (self.respond)(Err(error.into()));
    }
}

/// Exit status of a client-managed terminal command.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExternalTerminalExitStatus {
    pub exit_code: Option<u32>,
    pub signal: Option<String>,
}

/// Snapshot of a client-managed terminal's output.
#[derive(Debug, Clone)]
pub struct ExternalTerminalOutput {
    pub output: String,
    pub truncated: bool,
    pub exit_status: Option<ExternalTerminalExitStatus>,
}

/// Request to spawn a client-managed terminal command.
pub struct ExternalTerminalCreateRequest {
    pub command: String,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub env: Vec<(String, String)>,
    pub output_byte_limit: Option<u64>,
    respond: Box<dyn FnOnce(Result<String, String>) + Send>,
}

impl ExternalTerminalCreateRequest {
    pub fn new(
        command: String,
        args: Vec<String>,
        cwd: Option<PathBuf>,
        env: Vec<(String, String)>,
        output_byte_limit: Option<u64>,
        respond: impl FnOnce(Result<String, String>) + Send + 'static,
    ) -> Self {
        Self {
            command,
            args,
            cwd,
            env,
            output_byte_limit,
            respond: Box::new(respond),
        }
    }

    pub fn respond(self, terminal_id: String) {
        (self.respond)(Ok(terminal_id));
    }

    pub fn fail(self, error: impl Into<String>) {
        (self.respond)(Err(error.into()));
    }
}

/// Request to read buffered output from a client-managed terminal.
pub struct ExternalTerminalOutputRequest {
    pub terminal_id: String,
    respond: Box<dyn FnOnce(Result<ExternalTerminalOutput, String>) + Send>,
}

impl ExternalTerminalOutputRequest {
    pub fn new(
        terminal_id: String,
        respond: impl FnOnce(Result<ExternalTerminalOutput, String>) + Send + 'static,
    ) -> Self {
        Self {
            terminal_id,
            respond: Box::new(respond),
        }
    }

    pub fn respond(self, output: ExternalTerminalOutput) {
        (self.respond)(Ok(output));
    }

    pub fn fail(self, error: impl Into<String>) {
        (self.respond)(Err(error.into()));
    }
}

/// Request to wait until a client-managed terminal exits.
pub struct ExternalTerminalWaitForExitRequest {
    pub terminal_id: String,
    respond: Box<dyn FnOnce(Result<ExternalTerminalExitStatus, String>) + Send>,
}

impl ExternalTerminalWaitForExitRequest {
    pub fn new(
        terminal_id: String,
        respond: impl FnOnce(Result<ExternalTerminalExitStatus, String>) + Send + 'static,
    ) -> Self {
        Self {
            terminal_id,
            respond: Box::new(respond),
        }
    }

    pub fn respond(self, status: ExternalTerminalExitStatus) {
        (self.respond)(Ok(status));
    }

    pub fn fail(self, error: impl Into<String>) {
        (self.respond)(Err(error.into()));
    }
}

/// Request to terminate a client-managed terminal command.
pub struct ExternalTerminalKillRequest {
    pub terminal_id: String,
    respond: Box<dyn FnOnce(Result<(), String>) + Send>,
}

impl ExternalTerminalKillRequest {
    pub fn new(
        terminal_id: String,
        respond: impl FnOnce(Result<(), String>) + Send + 'static,
    ) -> Self {
        Self {
            terminal_id,
            respond: Box::new(respond),
        }
    }

    pub fn respond(self) {
        (self.respond)(Ok(()));
    }

    pub fn fail(self, error: impl Into<String>) {
        (self.respond)(Err(error.into()));
    }
}

/// Request to release a client-managed terminal handle.
pub struct ExternalTerminalReleaseRequest {
    pub terminal_id: String,
    respond: Box<dyn FnOnce(Result<(), String>) + Send>,
}

impl ExternalTerminalReleaseRequest {
    pub fn new(
        terminal_id: String,
        respond: impl FnOnce(Result<(), String>) + Send + 'static,
    ) -> Self {
        Self {
            terminal_id,
            respond: Box::new(respond),
        }
    }

    pub fn respond(self) {
        (self.respond)(Ok(()));
    }

    pub fn fail(self, error: impl Into<String>) {
        (self.respond)(Err(error.into()));
    }
}
