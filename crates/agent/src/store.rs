//! Database-agnostic session persistence.
//!
//! The append-only design maps directly onto storage: a step only ever *appends* messages and
//! checkpoints, and rewrites a small session row (status, queued steers, usage). A
//! [`SessionJournal`] tracks what has been written and turns each step into a [`StepDelta`],
//! which backends commit atomically, so stored sessions are always at a step boundary
//! (never with half-answered tool calls).

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use async_trait::async_trait;
use oort_llm::{Message, ToolCall, ToolDefinition, Usage};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::sync::Mutex;

use crate::config_store::{ApprovalPolicyKind, SessionMode};
use crate::error::AgentError;
use crate::hook::LoopHook;
use crate::io::SessionNotice;
use crate::metrics::LlmCallStats;
use crate::session_list::{SessionGroups, SessionGroupsQuery, SessionListQuery, SessionPage};
use crate::state::{
    AgentState, CompactionCheckpoint, Phase, StateParts, ToolDecision, UsageLedger,
};

pub type SessionId = String;

/// Coarse session status, as stored and listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    Idle,
    /// `Ready` or `ToolsPending`: there is work to do (also what a crashed session looks like).
    Running,
    NeedsApproval,
    Halted,
}

impl SessionStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Running => "running",
            Self::NeedsApproval => "needs_approval",
            Self::Halted => "halted",
        }
    }

    pub fn parse(s: &str) -> Result<Self, StoreError> {
        Ok(match s {
            "idle" => Self::Idle,
            "running" => Self::Running,
            "needs_approval" => Self::NeedsApproval,
            "halted" => Self::Halted,
            other => return Err(StoreError::Corrupt(format!("unknown status {other:?}"))),
        })
    }
}

/// Who chose the session's title.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TitleSource {
    /// Not decided yet (empty, or a placeholder such as the preset's name).
    #[default]
    Default,
    /// Generated.
    Auto,
    /// Chosen by the user or the creating client; generation never replaces it.
    Manual,
}

impl TitleSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Auto => "auto",
            Self::Manual => "manual",
        }
    }

    pub fn parse(s: &str) -> Result<Self, StoreError> {
        Ok(match s {
            "default" => Self::Default,
            "auto" => Self::Auto,
            "manual" => Self::Manual,
            other => {
                return Err(StoreError::Corrupt(format!(
                    "unknown title source {other:?}"
                )));
            }
        })
    }
}

/// Tool calls awaiting execution. `decisions` is `None` before hooks ran (`ToolsPending`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PendingCalls {
    pub calls: Vec<ToolCall>,
    pub decisions: Option<BTreeMap<String, ToolDecision>>,
}

/// The mutable part of a session (everything except the append-only logs).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionSnapshot {
    pub status: SessionStatus,
    pub halt_reason: Option<String>,
    pub pending_calls: Option<PendingCalls>,
    pub pending_steers: Vec<Message>,
    pub compaction_requested: bool,
    pub turn: u32,
    pub usage: UsageLedger,
    #[serde(default)]
    pub loaded_skills: Vec<String>,
}

impl SessionSnapshot {
    pub fn from_state(state: &AgentState) -> Self {
        let (status, halt_reason, pending_calls) = match &state.phase {
            Phase::Ready => (SessionStatus::Running, None, None),
            Phase::ToolsPending { calls } => (
                SessionStatus::Running,
                None,
                Some(PendingCalls {
                    calls: calls.clone(),
                    decisions: None,
                }),
            ),
            Phase::AwaitingApproval { calls, decisions } => (
                SessionStatus::NeedsApproval,
                None,
                Some(PendingCalls {
                    calls: calls.clone(),
                    decisions: Some(decisions.clone()),
                }),
            ),
            Phase::Idle => (SessionStatus::Idle, None, None),
            Phase::Halted { reason } => (SessionStatus::Halted, Some(reason.clone()), None),
        };
        Self {
            status,
            halt_reason,
            pending_calls,
            pending_steers: state.pending_steers.iter().cloned().collect(),
            compaction_requested: state.compaction_requested,
            turn: state.turn,
            usage: state.usage.clone(),
            loaded_skills: state.loaded_skills.iter().cloned().collect(),
        }
    }

    /// Inverse of the phase mapping in [`Self::from_state`].
    pub fn phase(&self) -> Result<Phase, StoreError> {
        let corrupt = |m: &str| Err(StoreError::Corrupt(m.into()));
        Ok(match (self.status, &self.pending_calls) {
            (SessionStatus::Running, None) => Phase::Ready,
            (
                SessionStatus::Running,
                Some(PendingCalls {
                    calls,
                    decisions: None,
                }),
            ) => Phase::ToolsPending {
                calls: calls.clone(),
            },
            (
                SessionStatus::NeedsApproval,
                Some(PendingCalls {
                    calls,
                    decisions: Some(d),
                }),
            ) => Phase::AwaitingApproval {
                calls: calls.clone(),
                decisions: d.clone(),
            },
            (SessionStatus::Idle, None) => Phase::Idle,
            (SessionStatus::Halted, None) => Phase::Halted {
                reason: self.halt_reason.clone().unwrap_or_default(),
            },
            _ => return corrupt("status and pending_calls are inconsistent"),
        })
    }
}

/// Parameters for a new session row.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct NewSession {
    /// Explicit id; the backend generates one when `None`.
    pub id: Option<SessionId>,
    pub title: String,
    #[serde(default)]
    pub title_source: TitleSource,
    pub provider: String,
    pub model: String,
    /// Immutable, application-defined session configuration (request parameters, policies, …).
    /// It is part of what keeps a resumed session's requests byte-identical.
    #[serde(default)]
    pub config: serde_json::Value,
    /// Mutable later via [`SessionStore::set_approval_policy`].
    #[serde(default)]
    pub approval_policy: ApprovalPolicyKind,
    #[serde(default)]
    pub lineage: Lineage,
    /// Mutable later via [`SessionStore::set_reasoning_effort`].
    #[serde(default)]
    pub reasoning_effort: crate::ReasoningEffort,
    /// Mutable later via [`SessionStore::set_server_tools`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled_server_tools: Option<oort_llm::ServerToolConfig>,
    /// Mutable later via [`SessionStore::set_session_mode`].
    #[serde(default)]
    pub session_mode: SessionMode,
}

fn default_session_kind() -> String {
    "chat".to_string()
}

fn default_trigger_mode() -> String {
    "always".to_string()
}

/// Who owns the workspace after an agent handoff (#200).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HandoffStatus {
    /// Works on the task it was handed (or got it back).
    Active,
    /// Another session took the workspace over.
    HandedOff,
    /// Delivered its result to the session it came from.
    Returned,
}

impl HandoffStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::HandedOff => "handed_off",
            Self::Returned => "returned",
        }
    }

    pub fn parse(s: &str) -> Result<Self, StoreError> {
        Ok(match s {
            "active" => Self::Active,
            "handed_off" => Self::HandedOff,
            "returned" => Self::Returned,
            other => {
                return Err(StoreError::Corrupt(format!(
                    "unknown handoff status {other:?}"
                )));
            }
        })
    }
}

/// How a handoff (#200) shares the files.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HandoffWorktreeMode {
    /// The same directory (or worktree), owned by the receiving session until it returns.
    #[default]
    Takeover,
    /// A new Git worktree, so that both sessions can work in parallel.
    ForkWorktree,
}

impl HandoffWorktreeMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Takeover => "takeover",
            Self::ForkWorktree => "fork_worktree",
        }
    }

    pub fn parse(s: &str) -> Result<Self, StoreError> {
        Ok(match s {
            "takeover" => Self::Takeover,
            "fork_worktree" => Self::ForkWorktree,
            other => {
                return Err(StoreError::Corrupt(format!(
                    "unknown handoff worktree mode {other:?}"
                )));
            }
        })
    }
}

/// Where a session sits in a subagent tree, and its immutable tool environment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lineage {
    /// Set for subagent sessions (hidden from the top-level list).
    pub parent_session_id: Option<SessionId>,
    /// The parent's tool call that spawned it (`skill:<id>` for skill-run subagents).
    pub parent_tool_call_id: Option<String>,
    pub depth: u32,
    /// Root directory of the workspace tools (only when the `workspace` group is enabled).
    pub workspace_root: Option<String>,
    /// Builtin tool groups enabled at creation.
    pub builtin_groups: Vec<String>,
    /// The session this one was forked from. A fork reads that session's cached tool outputs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forked_from: Option<SessionId>,
    /// Root session ID shared by all sibling branches of the same conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch_root_id: Option<SessionId>,
    /// Exact `seq` index where this branch diverged from `forked_from`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork_point_seq: Option<u64>,
    /// First-class Project ID when bound to a project (#62).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    /// SSH host of a standalone session's `workspace_root` (`None` = local, #100).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_ssh_host_id: Option<String>,
    /// Session kind (`"chat"`, `"issue"`, `"discussion"`).
    #[serde(default = "default_session_kind")]
    pub kind: String,
    /// Trigger mode (`"always"`, `"mention_only"`).
    #[serde(default = "default_trigger_mode")]
    pub trigger_mode: String,
    /// The isolated Git worktree the session works in (#106), while it is active.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<WorktreeBinding>,
    /// The session that handed its task to this one (#200).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff_from_session_id: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff_status: Option<HandoffStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff_worktree_mode: Option<HandoffWorktreeMode>,
    /// HEAD of the workspace at the handoff: what a return is diffed against.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff_base_commit: Option<String>,
    /// Every folder of a standalone session with several (from its preset), aliases resolved;
    /// `workspace_root` is the primary one's path. Empty: one root at most.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workspace_roots: Vec<crate::config_store::WorkspaceRootSpec>,
}

impl Lineage {
    /// Another session works in this one's files (#200): it took them over, or got them back.
    pub fn lacks_workspace(&self) -> bool {
        match self.handoff_status {
            Some(HandoffStatus::HandedOff) => true,
            Some(HandoffStatus::Returned) => {
                self.handoff_worktree_mode == Some(HandoffWorktreeMode::Takeover)
            }
            Some(HandoffStatus::Active) | None => false,
        }
    }

    /// Forgets the handoff (an independent copy of the session is no part of it).
    pub fn clear_handoff(&mut self) {
        self.handoff_from_session_id = None;
        self.handoff_status = None;
        self.handoff_worktree_mode = None;
        self.handoff_base_commit = None;
    }
}

/// A session's isolated Git worktree (#106): the root `root_alias` (`""` for a standalone
/// session's `workspace_root`) is served from `path` instead of `source_path`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeBinding {
    pub id: String,
    /// Alias of the Project root that is isolated (`""` for a standalone session).
    #[serde(default)]
    pub root_alias: String,
    /// The repository the worktree was created from.
    pub source_path: String,
    /// The worktree directory the session's tools use.
    pub path: String,
    pub branch: String,
    pub base_ref: String,
    pub base_commit: String,
}

impl Default for Lineage {
    fn default() -> Self {
        Self {
            parent_session_id: None,
            parent_tool_call_id: None,
            depth: 0,
            workspace_root: None,
            builtin_groups: Vec::new(),
            forked_from: None,
            branch_root_id: None,
            fork_point_seq: None,
            project_id: None,
            workspace_ssh_host_id: None,
            kind: default_session_kind(),
            trigger_mode: default_trigger_mode(),
            worktree: None,
            handoff_from_session_id: None,
            handoff_status: None,
            handoff_worktree_mode: None,
            handoff_base_commit: None,
            workspace_roots: Vec::new(),
        }
    }
}

/// Session metadata (one row of `sessions`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionMeta {
    pub id: SessionId,
    pub title: String,
    pub title_source: TitleSource,
    pub provider: String,
    pub model: String,
    pub config: serde_json::Value,
    pub approval_policy: ApprovalPolicyKind,
    pub lineage: Lineage,
    /// Session override of the provider's thinking level.
    pub reasoning_effort: crate::ReasoningEffort,
    /// Session override of provider-hosted server tools.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled_server_tools: Option<oort_llm::ServerToolConfig>,
    /// Plan (read-only) or Act (#201).
    #[serde(default)]
    pub session_mode: SessionMode,
    pub status: SessionStatus,
    pub turn: u32,
    pub message_count: u64,
    /// Kept at the top of the session list.
    #[serde(default)]
    pub pinned: bool,
    /// Left out of the session list unless asked for.
    #[serde(default)]
    pub archived: bool,
    /// Non-active sibling branch in a branch group (omitted from default sidebar list).
    #[serde(default)]
    pub is_branch_hidden: bool,
    /// Total sibling branches in this conversation's branch group (1 if unbranched).
    #[serde(default = "default_branch_count")]
    pub branch_count: u32,
    /// Unix milliseconds.
    pub created_at: i64,
    pub updated_at: i64,
}

fn default_branch_count() -> u32 {
    1
}

/// Scope for [`SessionStore::search_session_history`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistorySearchScope {
    #[default]
    Current,
    All,
}

/// Parameters for [`SessionStore::search_session_history`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HistorySearchQuery {
    pub session_id: SessionId,
    pub query: String,
    pub scope: HistorySearchScope,
    pub before_compaction_only: bool,
    pub roles: Vec<String>,
    pub limit: usize,
}

/// One message hit returned by [`SessionStore::search_session_history`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistorySearchHit {
    pub session_id: SessionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_title: Option<String>,
    #[serde(default)]
    pub is_subagent: bool,
    pub seq: u64,
    pub role: String,
    pub created_at: i64,
    pub compacted: bool,
    pub snippet: String,
}

/// One stored message returned by [`SessionStore::read_session_messages`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistoryMessage {
    pub seq: u64,
    pub role: String,
    pub created_at: i64,
    pub message: Message,
}

/// One session matched by [`SessionStore::search_sessions`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionSearchHit {
    pub meta: SessionMeta,
    /// Short excerpt around the matching message body (`None` when matched by title only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snippet: Option<String>,
    /// Sequence number of the matching message, when matched in the conversation body.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_seq: Option<u64>,
    pub score: f64,
}

/// A fully loaded session.
#[derive(Debug, Clone)]
pub struct StoredSession {
    pub meta: SessionMeta,
    pub state: AgentState,
    /// `message_usage[seq]`: usage of the LLM call that produced that message (assistant only).
    pub message_usage: Vec<Option<Usage>>,
}

/// What one step changed.
#[derive(Debug, Clone, PartialEq)]
pub struct StepDelta {
    /// Seq of `messages[0]`; equals the number of messages already stored.
    pub first_seq: u64,
    pub messages: Vec<(Message, Option<Usage>)>,
    /// 1-based epoch of `checkpoints[0]`.
    pub first_epoch: u32,
    pub checkpoints: Vec<CompactionCheckpoint>,
    /// Measurements of the LLM calls made in this step (keyed by the produced message's seq).
    pub llm_calls: Vec<LlmCallStats>,
    pub snapshot: SessionSnapshot,
}

impl StepDelta {
    pub fn is_empty(&self) -> bool {
        self.messages.is_empty() && self.checkpoints.is_empty()
    }
}

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("session not found: {0}")]
    NotFound(SessionId),
    /// An optimistic check failed (e.g. a seq was already written by someone else).
    #[error("conflict: {0}")]
    Conflict(String),
    /// Stored data violates an invariant.
    #[error("corrupt session data: {0}")]
    Corrupt(String),
    #[error("storage backend error: {0}")]
    Backend(String),
}

impl From<StoreError> for AgentError {
    fn from(e: StoreError) -> Self {
        AgentError::Storage(e.to_string())
    }
}

impl From<AgentError> for StoreError {
    fn from(e: AgentError) -> Self {
        StoreError::Corrupt(e.to_string())
    }
}

/// Canonical (deterministic) JSON for the frozen tool catalog. Stored byte-for-byte and
/// re-checked on load so a resumed session sends the exact same tool prefix.
/// A session's rebuilt prefix ([`SessionStore::update_session_prefix`]).
#[derive(Debug, Clone)]
pub struct PrefixUpdate {
    pub system_prompt: String,
    /// Name-sorted, as [`crate::FrozenToolset::definitions`] gives them.
    pub tools: Vec<ToolDefinition>,
    pub config: serde_json::Value,
    pub builtin_groups: Vec<String>,
}

pub fn canonical_tools_json(tools: &[ToolDefinition]) -> String {
    // Schemas with sorted keys whatever `serde_json` features the build unified (#120); the
    // definitions' own fields keep their declaration order, as before.
    let tools: Vec<ToolDefinition> = tools.iter().map(ToolDefinition::canonical).collect();
    serde_json::to_string(&tools).expect("tool definitions are always serializable")
}

/// Session persistence backend.
#[async_trait]
pub trait SessionStore: Send + Sync {
    /// Creates the session row and stores the state's existing messages/checkpoints.
    /// The state's tool catalog must already be frozen (see `Agent::new_state`).
    async fn create_session(
        &self,
        meta: NewSession,
        state: &AgentState,
    ) -> Result<SessionId, StoreError>;

    /// Top-level sessions (no parent), archived ones included: pinned first, then most
    /// recently updated first.
    async fn list_sessions(&self) -> Result<Vec<SessionMeta>, StoreError>;

    /// The [`Self::list_sessions`] that match `query`, one page at a time.
    async fn list_sessions_page(&self, query: &SessionListQuery)
    -> Result<SessionPage, StoreError>;

    /// The start of every sidebar group, with the groups' full sizes.
    async fn session_groups(&self, query: &SessionGroupsQuery)
    -> Result<SessionGroups, StoreError>;

    /// Full-text search across top-level session titles and message bodies.
    async fn search_sessions(
        &self,
        _query: &str,
        _limit: usize,
    ) -> Result<Vec<SessionSearchHit>, StoreError> {
        Ok(Vec::new())
    }

    /// Direct children (subagent sessions) of `id`, oldest first.
    async fn list_children(&self, id: &str) -> Result<Vec<SessionMeta>, StoreError>;

    async fn load_state(&self, id: &str) -> Result<StoredSession, StoreError>;

    /// Appends `messages[seq]`. `seq` must equal the number of stored messages.
    async fn append_message(
        &self,
        id: &str,
        seq: u64,
        message: &Message,
        usage: Option<&Usage>,
    ) -> Result<(), StoreError>;

    /// Appends checkpoint number `epoch` (1-based, contiguous).
    async fn save_compaction(
        &self,
        id: &str,
        epoch: u32,
        checkpoint: &CompactionCheckpoint,
    ) -> Result<(), StoreError>;

    async fn update_session_status(
        &self,
        id: &str,
        snapshot: &SessionSnapshot,
    ) -> Result<(), StoreError>;

    /// Stores or clears a session's last fatal loop error JSON so it survives server restarts.
    async fn set_last_error(&self, _id: &str, _error_json: Option<&str>) -> Result<(), StoreError> {
        Ok(())
    }

    /// Reads the persisted last loop error JSON for a session, if any.
    async fn get_last_error(&self, _id: &str) -> Result<Option<String>, StoreError> {
        Ok(None)
    }

    /// Records something shown between the messages of a session; no part of its history.
    async fn add_notice(&self, id: &str, notice: &SessionNotice) -> Result<(), StoreError>;

    /// The notices of a session in the order they are shown.
    async fn list_notices(&self, id: &str) -> Result<Vec<SessionNotice>, StoreError>;

    /// Copies the notices of the first `messages` messages of `from` to its fork `to`.
    async fn copy_notices(&self, from: &str, to: &str, messages: usize) -> Result<(), StoreError>;

    /// Appends the measurements of one LLM call (its assistant message must be stored).
    async fn save_llm_call(&self, id: &str, stats: &LlmCallStats) -> Result<(), StoreError>;

    /// LLM call measurements in seq order.
    async fn list_llm_calls(&self, id: &str) -> Result<Vec<LlmCallStats>, StoreError>;

    /// A rename by the user: the title becomes [`TitleSource::Manual`].
    async fn set_title(&self, id: &str, title: &str) -> Result<(), StoreError>;

    /// Stores a generated title unless the user chose one or the session is a subagent's.
    /// Returns whether it was stored.
    async fn set_auto_title(&self, id: &str, title: &str) -> Result<bool, StoreError>;

    /// Fills an empty, undecided title with a placeholder that generation may still replace.
    /// Returns whether it was stored.
    async fn set_provisional_title(&self, id: &str, title: &str) -> Result<bool, StoreError>;

    /// Replaces the title only while it is still `(expected, source)`: the compare-and-swap of
    /// an explicit regeneration, so a rename made meanwhile wins. Returns whether it was stored.
    async fn replace_title(
        &self,
        id: &str,
        title: &str,
        expected: &str,
        source: TitleSource,
    ) -> Result<bool, StoreError>;

    /// The approval policy is not part of the request prefix, so it may change at any time.
    async fn set_approval_policy(
        &self,
        id: &str,
        policy: ApprovalPolicyKind,
    ) -> Result<(), StoreError>;

    /// Switches between Plan and Act (#201): enforced by the host, never part of the prefix.
    async fn set_session_mode(&self, _id: &str, _mode: SessionMode) -> Result<(), StoreError> {
        Ok(())
    }

    /// Moves workspace ownership between the sessions of a handoff (#200), all or nothing.
    async fn set_handoff_status(
        &self,
        _changes: &[(&str, Option<HandoffStatus>)],
    ) -> Result<(), StoreError> {
        Ok(())
    }

    /// The sessions this one handed its task to (#200), oldest first.
    async fn list_handoff_children(&self, _id: &str) -> Result<Vec<SessionMeta>, StoreError> {
        Ok(Vec::new())
    }

    /// The model id of later requests (`sessions.model`); the stored config keeps the original.
    async fn set_model(&self, id: &str, model: &str) -> Result<(), StoreError>;

    /// Replaces the frozen prefix on request ("Refresh tools & prompt"): system prompt, tool
    /// catalog (stored canonically), config and builtin groups change together, atomically.
    /// History and compactions are untouched; the provider's prefix cache starts over.
    async fn update_session_prefix(
        &self,
        _id: &str,
        _update: &PrefixUpdate,
    ) -> Result<(), StoreError> {
        Err(StoreError::Conflict(
            "this store cannot refresh a session prefix".into(),
        ))
    }

    /// Request parameters outside the cached prefix (history, system, tools stay byte-identical),
    /// so the thinking level may change between turns.
    async fn set_reasoning_effort(
        &self,
        id: &str,
        effort: crate::ReasoningEffort,
    ) -> Result<(), StoreError>;

    /// Updates session-level provider-hosted server tools override.
    async fn set_server_tools(
        &self,
        _id: &str,
        _tools: Option<&oort_llm::ServerToolConfig>,
    ) -> Result<(), StoreError> {
        Ok(())
    }

    /// Pins or archives the session (`None` leaves a flag as it is). Organizing is not
    /// activity: `updated_at` does not move.
    async fn set_organization(
        &self,
        id: &str,
        pinned: Option<bool>,
        archived: Option<bool>,
    ) -> Result<(), StoreError>;

    /// Updates the session's `workspace_root` (used for MCP roots and workspace tools).
    async fn set_workspace_root(
        &self,
        _id: &str,
        _workspace_root: Option<&str>,
    ) -> Result<(), StoreError> {
        Ok(())
    }

    /// Searches stored messages (including pre-compaction turns) via FTS5 / LIKE.
    async fn search_session_history(
        &self,
        _query: &HistorySearchQuery,
    ) -> Result<Vec<HistorySearchHit>, StoreError> {
        Ok(Vec::new())
    }

    /// Reads an inclusive `[from_seq, to_seq]` range of stored messages without mutating state.
    async fn read_session_messages(
        &self,
        _session_id: &str,
        _from_seq: u64,
        _to_seq: u64,
    ) -> Result<Vec<HistoryMessage>, StoreError> {
        Ok(Vec::new())
    }

    /// Lists all sessions belonging to the same branch group (`branch_root_id == root_id` or `id == root_id`),
    /// ordered oldest first.
    async fn list_branch_group(&self, _root_id: &str) -> Result<Vec<SessionMeta>, StoreError> {
        Ok(Vec::new())
    }

    /// Sets `branch_root_id` on an unbranched session when its first sibling branch is created.
    async fn set_branch_root(&self, _id: &str, _root_id: &str) -> Result<(), StoreError> {
        Ok(())
    }

    /// Atomically marks `target_session_id` as the active visible branch for `root_id` and hides siblings.
    async fn switch_active_branch(
        &self,
        _root_id: &str,
        _target_session_id: &str,
    ) -> Result<(), StoreError> {
        Ok(())
    }

    /// Removes the session and all its logs. The only way history is ever deleted.
    async fn delete_session(&self, id: &str) -> Result<(), StoreError>;

    /// Applies a whole step. Backends with transactions should override this to make it atomic.
    async fn commit_step(&self, id: &str, delta: &StepDelta) -> Result<(), StoreError> {
        for (i, (msg, usage)) in delta.messages.iter().enumerate() {
            self.append_message(id, delta.first_seq + i as u64, msg, usage.as_ref())
                .await?;
        }
        for (i, cp) in delta.checkpoints.iter().enumerate() {
            self.save_compaction(id, delta.first_epoch + i as u32, cp)
                .await?;
        }
        for stats in &delta.llm_calls {
            self.save_llm_call(id, stats).await?;
        }
        self.update_session_status(id, &delta.snapshot).await
    }
}

/// Rebuilds an [`AgentState`] from stored pieces (shared by backends).
pub fn assemble_state(
    system_prompt: String,
    frozen_tools_json: &str,
    messages: Vec<Message>,
    checkpoints: Vec<CompactionCheckpoint>,
    snapshot: SessionSnapshot,
) -> Result<AgentState, StoreError> {
    let tools: Vec<ToolDefinition> = serde_json::from_str(frozen_tools_json)
        .map_err(|e| StoreError::Corrupt(format!("frozen_tools: {e}")))?;
    if canonical_tools_json(&tools) != frozen_tools_json {
        return Err(StoreError::Corrupt(
            "frozen_tools is not in canonical form".into(),
        ));
    }
    let phase = snapshot.phase()?;
    Ok(AgentState::from_parts(StateParts {
        system_prompt,
        tool_snapshot: Some(tools),
        messages,
        checkpoints,
        phase,
        pending_steers: VecDeque::from(snapshot.pending_steers),
        compaction_requested: snapshot.compaction_requested,
        turn: snapshot.turn,
        usage: snapshot.usage,
        loaded_skills: snapshot.loaded_skills.into_iter().collect(),
    })?)
}

/// Tracks how much of an [`AgentState`] is already persisted and produces [`StepDelta`]s.
#[derive(Debug, Clone)]
pub struct SessionJournal {
    messages: usize,
    checkpoints: usize,
    llm_calls: u64,
    last_snapshot: Option<SessionSnapshot>,
}

impl SessionJournal {
    /// A journal for a state that is fully persisted (just created or just loaded).
    pub fn new(state: &AgentState) -> Self {
        Self {
            messages: state.messages().len(),
            checkpoints: state.checkpoints().len(),
            llm_calls: state.usage.llm_calls,
            last_snapshot: Some(SessionSnapshot::from_state(state)),
        }
    }

    /// Everything that changed since the last [`Self::mark_committed`], or `None` if nothing did.
    pub fn delta(&self, state: &AgentState) -> Option<StepDelta> {
        let snapshot = SessionSnapshot::from_state(state);
        let new_msgs = &state.messages()[self.messages..];
        let new_cps = &state.checkpoints()[self.checkpoints..];
        if new_msgs.is_empty()
            && new_cps.is_empty()
            && self.last_snapshot.as_ref() == Some(&snapshot)
        {
            return None;
        }
        // One step makes at most one LLM call, so its usage belongs to the last new assistant message.
        let usage_owner = (state.usage.llm_calls > self.llm_calls)
            .then(|| {
                new_msgs
                    .iter()
                    .rposition(|m| m.role == oort_llm::Role::Assistant)
            })
            .flatten();
        let messages = new_msgs
            .iter()
            .enumerate()
            .map(|(i, m)| {
                let usage = (Some(i) == usage_owner)
                    .then(|| state.usage.last.clone())
                    .flatten();
                (m.clone(), usage)
            })
            .collect();
        Some(StepDelta {
            first_seq: self.messages as u64,
            messages,
            first_epoch: self.checkpoints as u32 + 1,
            checkpoints: new_cps.to_vec(),
            llm_calls: Vec::new(),
            snapshot,
        })
    }

    pub fn mark_committed(&mut self, state: &AgentState) {
        *self = Self::new(state);
    }
}

/// [`LoopHook`] that commits every step to a [`SessionStore`].
pub struct PersistenceHook {
    store: Arc<dyn SessionStore>,
    session_id: SessionId,
    journal: Mutex<SessionJournal>,
    /// LLM calls observed since the last commit (written with the step that made them).
    calls: Mutex<Vec<LlmCallStats>>,
}

impl PersistenceHook {
    /// `state` must match what is stored (freshly created or loaded).
    pub fn new(store: Arc<dyn SessionStore>, session_id: SessionId, state: &AgentState) -> Self {
        Self {
            store,
            session_id,
            journal: Mutex::new(SessionJournal::new(state)),
            calls: Mutex::default(),
        }
    }
}

#[async_trait]
impl LoopHook for PersistenceHook {
    async fn on_llm_call(&self, stats: &LlmCallStats) {
        self.calls.lock().await.push(stats.clone());
    }

    async fn after_step(&self, state: &AgentState) -> Result<(), AgentError> {
        let mut journal = self.journal.lock().await;
        if let Some(mut delta) = journal.delta(state) {
            let mut calls = self.calls.lock().await;
            delta.llm_calls = calls.clone();
            self.store.commit_step(&self.session_id, &delta).await?;
            calls.clear();
            journal.mark_committed(state);
        }
        Ok(())
    }
}

/// Overflow cache entry for long built-in tool output (`web_fetch`, `run_command`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolOutputBlob {
    pub id: String,
    pub session_id: SessionId,
    pub tool_name: String,
    pub source_hint: Option<String>,
    pub content: String,
    pub total_chars: usize,
    pub total_lines: usize,
    pub created_at: String,
}

/// Persistence for spilled tool outputs, scoped to a session (and its subagent lineage).
#[async_trait]
pub trait ToolOutputBlobStore: Send + Sync {
    async fn save_tool_output_blob(&self, blob: &ToolOutputBlob) -> Result<(), StoreError>;
    async fn get_tool_output_blob(&self, id: &str) -> Result<Option<ToolOutputBlob>, StoreError>;
    /// Returns `true` when `blob_session_id` equals `session_id` or is an ancestor session
    /// (allowing subagents to read blobs created by their parent/root session, while blocking
    /// cross-session access).
    async fn can_access_blob(
        &self,
        session_id: &str,
        blob_session_id: &str,
    ) -> Result<bool, StoreError>;
}
