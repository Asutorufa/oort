//! JSON contract of the HTTP API (mirrored by `web/src/types.ts`).

use std::ops::Range;

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use oort_agent::compact::CompactionPolicy;
use oort_agent::{
    AgentEvent, AgentState, ApprovalDecision, ApprovalPolicyKind, ContextBreakdown, LlmCallStats,
    Phase, RequestSummary, SessionMeta, SessionStatus, StoreError, ToolDecision, UsageLedger,
};
use oort_llm::{ContentPart, Message, Role, ToolCall, ToolDefinition, Usage};
use serde::{Deserialize, Serialize};

use crate::config::SessionConfig;
use crate::hub::LiveTurn;

// ----- requests ------------------------------------------------------------------------------

/// `POST /api/sessions`. Fields left out come from the preset (if any), then defaults.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct CreateSessionRequest {
    #[serde(default)]
    pub title: Option<String>,
    /// A private chat (#278): kept in memory only, erased soon after its page closes.
    #[serde(default)]
    pub ephemeral: bool,
    /// Runs the session on this external ACP agent (#118) instead of Oort's own loop; the
    /// provider, model, tools and skills fields are then ignored.
    #[serde(default)]
    pub acp_agent_id: Option<String>,
    /// Initial config options (`session/set_config_option`) for an ACP session: option id → a
    /// select value id or a boolean.
    #[serde(default)]
    pub acp_config: Option<std::collections::BTreeMap<String, serde_json::Value>>,
    /// Initial mode (`session/set_mode`) for an ACP session; empty: the agent's `default_mode`.
    /// Config options left out of `acp_config` start from the agent's `default_model` and
    /// `default_thought_level`.
    #[serde(default)]
    pub acp_mode: Option<String>,
    #[serde(default)]
    pub preset_id: Option<String>,
    #[serde(default)]
    pub provider_id: Option<String>,
    /// Empty: the preset's model, then the provider's default model.
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub mcp_server_ids: Option<Vec<String>>,
    /// Adds the MCP servers of active plugins (schedules and triggers): a plugin's tools come
    /// with it. One that cannot start is left out rather than failing the run. Not in the API.
    #[serde(skip)]
    pub plugin_mcp: bool,
    #[serde(default)]
    pub builtin_tools: Option<bool>,
    #[serde(default)]
    pub system_prompt: Option<String>,
    #[serde(default)]
    pub approval_policy: Option<ApprovalPolicyKind>,
    #[serde(default)]
    pub max_context_tokens: Option<u64>,
    #[serde(default)]
    pub max_tokens: Option<u32>,
    /// Thinking level (`default`: the preset's, then the provider's).
    #[serde(default)]
    pub reasoning_effort: Option<oort_agent::ReasoningEffort>,
    /// Optional provider-hosted server tools override.
    #[serde(default)]
    pub enabled_server_tools: Option<oort_agent::ServerToolConfig>,
    /// Skill ids (DB ids or `file:<name>`) whose index is frozen into the session.
    #[serde(default)]
    pub skill_ids: Option<Vec<String>>,
    /// Builtin tool groups (`self_config`, `core_ux`, `memory`, `utilities`, `subagent`,
    /// `workspace`).
    #[serde(default)]
    pub builtin_groups: Option<Vec<String>>,
    /// Required with the `workspace` group: an existing directory.
    #[serde(default)]
    pub workspace_root: Option<String>,
    /// SSH host of `workspace_root` (#100): the path is then a directory on that host.
    #[serde(default)]
    pub workspace_ssh_host_id: Option<String>,
    /// Optional first-class Project ID (#62): binds multi-root workspace, defaults, and instructions.
    #[serde(default)]
    pub project_id: Option<String>,
    /// `"worktree"` isolates the session in its own Git worktree and branch (#106); `"none"`
    /// (default) works in the folder itself.
    #[serde(default)]
    pub isolation: Option<String>,
    /// Branch or commit the worktree starts from (default: the repository's current branch).
    #[serde(default)]
    pub worktree_base_ref: Option<String>,
    /// Alias of the Project root to isolate (default: the primary local root).
    #[serde(default)]
    pub worktree_root: Option<String>,
    /// Set by the server: what the worktree's branch is named after (default: the title).
    #[serde(skip)]
    pub worktree_hint: Option<String>,
    /// Session kind (`"chat"`, `"issue"`, `"discussion"`).
    #[serde(default)]
    pub kind: Option<String>,
    /// Trigger mode (`"always"`, `"mention_only"`).
    #[serde(default)]
    pub trigger_mode: Option<String>,
    /// Offer `render_widget` (default true).
    #[serde(default)]
    pub widgets: Option<bool>,
    /// Widget preference (default: the preset's, then `auto`); `off` removes `render_widget`.
    #[serde(default)]
    pub visuals: Option<oort_agent::Visuals>,
    /// Sticker packs the model may use (#45; default: the preset's, then every pack switched
    /// on for the AI); `[]` turns stickers off.
    #[serde(default)]
    pub sticker_packs: Option<Vec<String>>,
    /// Optional first user message (starts the first turn immediately).
    #[serde(default)]
    pub message: Option<String>,
    /// Attachments of the first message (images, PDF, text/code).
    #[serde(default)]
    pub attachment_ids: Vec<String>,
    /// Workspace file paths explicitly referenced with `@file`.
    #[serde(default)]
    pub mentioned_files: Vec<String>,
    /// Plan or Act (#201; default: the preset's, then `act`).
    #[serde(default)]
    pub session_mode: Option<oort_agent::SessionMode>,
    /// Set by the server for a session that takes a task over (#200).
    #[serde(skip)]
    pub handoff: Option<crate::manager::HandoffSeed>,
    /// Set by the server when a session is spawned by another session via `create_session` (#230).
    #[serde(skip)]
    pub spawn_depth: u32,
    /// Set by the server for a trigger with `auto_run` off (#280): the session is stored idle with
    /// its first message, and no loop or agent starts until the user writes.
    #[serde(skip)]
    pub defer_run: bool,
}

/// `PATCH /api/sessions/:id`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct PatchSessionRequest {
    #[serde(default)]
    pub title: Option<String>,
    /// Switches an ACP session's mode (`session/set_mode`, #118).
    #[serde(default)]
    pub acp_mode: Option<String>,
    /// Sets an ACP session's config options (`session/set_config_option`): option id → a select
    /// value id or a boolean.
    #[serde(default)]
    pub acp_config: Option<std::collections::BTreeMap<String, serde_json::Value>>,
    #[serde(default)]
    pub approval_policy: Option<ApprovalPolicyKind>,
    /// Changes the thinking level from the next request on (history is untouched).
    #[serde(default)]
    pub reasoning_effort: Option<oort_agent::ReasoningEffort>,
    /// Switches the model (same provider) from the next request on.
    #[serde(default)]
    pub model: Option<String>,
    /// Updates session-level provider-hosted server tools override from the next request on.
    #[serde(default)]
    pub enabled_server_tools: Option<oort_agent::ServerToolConfig>,
    /// Keeps the session at the top of the list.
    #[serde(default)]
    pub pinned: Option<bool>,
    /// Leaves the session out of the default list.
    #[serde(default)]
    pub archived: Option<bool>,
    /// Updates the session's `workspace_root` and notifies connected MCP servers via `notifications/roots/list_changed`.
    #[serde(default)]
    pub workspace_root: Option<String>,
    /// SSH host of `workspace_root` (`""` = local, #100).
    #[serde(default)]
    pub workspace_ssh_host_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct InvokedSkill {
    pub name: String,
    #[serde(default)]
    pub arguments: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum InputRequest {
    /// Soft insert (also how a new message is sent to an idle session).
    Steer {
        #[serde(default)]
        text: String,
        /// Uploaded images sent with the message (at most 6); the text may then be empty.
        #[serde(default)]
        attachment_ids: Vec<String>,
        /// Skills attached explicitly (chips / `/name`), appended to this message.
        #[serde(default)]
        invoked_skills: Vec<InvokedSkill>,
        /// Workspace file paths explicitly referenced with `@file`.
        #[serde(default)]
        mentioned_files: Vec<String>,
    },
    /// Hard interrupt of the current turn.
    Interrupt {
        #[serde(default)]
        text: String,
        #[serde(default)]
        attachment_ids: Vec<String>,
        #[serde(default)]
        invoked_skills: Vec<InvokedSkill>,
        #[serde(default)]
        mentioned_files: Vec<String>,
    },
    Approval {
        call_id: String,
        #[serde(flatten)]
        decision: ApprovalDecision,
    },
    Compact,
}

/// Request body for `POST /api/sessions/{id}/fork`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ForkSessionRequest {
    /// Keep `messages[..up_to_seq]` from the source session (defaults to all messages).
    #[serde(default)]
    pub up_to_seq: Option<usize>,
    /// Optional user message to send immediately on the forked session (used for editing a message).
    #[serde(default)]
    pub message: Option<String>,
    /// Uploaded attachments sent with `message`.
    #[serde(default)]
    pub attachment_ids: Vec<String>,
    /// Explicit skills invoked with `message`.
    #[serde(default)]
    pub invoked_skills: Vec<InvokedSkill>,
    /// Optional explicit title override for the forked session.
    #[serde(default)]
    pub title: Option<String>,
}

/// Request body for `POST /api/sessions/{id}/messages/{seq}/edit`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct EditMessageRequest {
    #[serde(default)]
    pub content: String,
    #[serde(default, alias = "attachments")]
    pub attachment_ids: Vec<String>,
    #[serde(default, alias = "mentions")]
    pub mentioned_files: Vec<String>,
    #[serde(default)]
    pub invoked_skills: Vec<InvokedSkill>,
    /// Optional provider ID or kind override for the new branch.
    #[serde(default, alias = "provider_id")]
    pub provider: Option<String>,
    /// Optional model override for the new branch.
    #[serde(default)]
    pub model: Option<String>,
    /// Cancel an active run before editing (defaults to true).
    #[serde(default)]
    pub cancel_active: Option<bool>,
}

/// Request body for `POST /api/sessions/{id}/messages/{seq}/regenerate`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct RegenerateMessageRequest {
    /// Optional provider ID or kind override for the regenerated branch.
    #[serde(default, alias = "provider_id")]
    pub provider: Option<String>,
    /// Optional model override for the regenerated branch.
    #[serde(default)]
    pub model: Option<String>,
    /// Optional thinking/reasoning effort override.
    #[serde(default, alias = "reasoning_effort")]
    pub thinking_effort: Option<oort_agent::ReasoningEffort>,
    /// Cancel an active run before regenerating (defaults to true).
    #[serde(default)]
    pub cancel_active: Option<bool>,
}

/// Request body for `POST /api/sessions/{id}/branches/switch`.
#[derive(Debug, Clone, Deserialize)]
pub struct SwitchBranchRequest {
    pub target_session_id: String,
}

/// One selectable sibling branch at a divergence point.
#[derive(Debug, Clone, Serialize)]
pub struct BranchEntry {
    pub session_id: String,
    pub model: String,
    pub provider: String,
    pub created_at: i64,
}

/// One fork point along the current session's visible history where `branches.len() > 1`.
#[derive(Debug, Clone, Serialize)]
pub struct BranchPoint {
    pub fork_point_seq: usize,
    pub active_index: usize,
    pub branches: Vec<BranchEntry>,
}

/// Response for `GET /api/sessions/{id}/branches`.
#[derive(Debug, Clone, Serialize)]
pub struct SessionBranchesResponse {
    pub branch_root_id: String,
    pub active_session_id: String,
    pub total_branches: usize,
    pub branch_points: Vec<BranchPoint>,
}

/// One search result from `GET /api/sessions/search`.
#[derive(Debug, Clone, Serialize)]
pub struct SessionSearchResult {
    #[serde(flatten)]
    pub summary: SessionSummary,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snippet: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matched_seq: Option<u64>,
    pub score: f64,
}

// ----- responses -----------------------------------------------------------------------------

/// The Named Bot a session talks to (#256): enough to show its avatar and name. Left out for
/// sessions made without a bot, and for bots since deleted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SessionBot {
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar_kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar_ref: Option<String>,
}

impl SessionBot {
    /// `None` unless the preset is (still) a bot.
    pub fn of(p: &oort_agent::PresetRecord) -> Option<Self> {
        p.bot.is_bot.then(|| Self {
            id: p.id.clone(),
            name: p.name.clone(),
            display_name: p.bot.display_name.clone(),
            avatar_kind: p.bot.avatar_kind.clone(),
            avatar_ref: p.bot.avatar_ref.clone(),
        })
    }

    /// The bot a session's frozen config names (`memory.bot_id`), if any.
    pub fn id_of(meta: &SessionMeta) -> Option<&str> {
        meta.config.get("memory")?.get("bot_id")?.as_str()
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionSummary {
    #[serde(flatten)]
    pub meta: SessionMeta,
    /// The Named Bot the session talks to (#256).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bot: Option<SessionBot>,
    /// The latest scheduled or triggered run in the session (#53, #205).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub automation: Option<oort_storage::automation::SessionAutomation>,
    pub active: bool,
    /// The last loop exited with an error (details in the session detail's `last_error`).
    pub failed: bool,
}

/// `GET /api/sessions`: the plain list, or one page of it with `paged=true`.
#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
pub enum SessionListResponse {
    List(Vec<SessionSummary>),
    Page(SessionPageResponse),
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionPageResponse {
    pub items: Vec<SessionSummary>,
    /// Matches on all pages.
    pub total: u64,
    pub has_more: bool,
    /// Pass as `cursor` for the next page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionGroupTotal {
    pub key: String,
    pub total: u64,
}

/// `GET /api/sessions/groups` (#275).
#[derive(Debug, Clone, Serialize)]
pub struct SessionGroupsResponse {
    pub groups: Vec<SessionGroupTotal>,
    pub items: Vec<SessionSummary>,
    pub archived_total: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct RawMessage {
    pub seq: usize,
    pub role: Role,
    pub content: Vec<ContentPart>,
    pub usage: Option<Usage>,
    /// Reasoning time of the call that produced this message.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking_ms: Option<u64>,
}

/// Which part of the history a response carries.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct HistoryWindow {
    /// Seq of the first message included.
    pub oldest_seq: usize,
    /// Messages in the whole history.
    pub total_count: usize,
    /// Older messages exist (`GET /api/sessions/:id/messages?before_seq=`).
    pub has_more: bool,
}

impl HistoryWindow {
    pub fn new(oldest_seq: usize, total_count: usize) -> Self {
        Self {
            oldest_seq,
            total_count,
            has_more: oldest_seq > 0,
        }
    }
}

/// `GET /api/sessions/:id/messages`.
#[derive(Debug, Clone, Serialize)]
pub struct MessagePage {
    pub messages: Vec<RawMessage>,
    /// The calls that produced `messages`.
    pub per_turn: Vec<TurnUsage>,
    #[serde(flatten)]
    pub window: HistoryWindow,
}

/// Messages `from..to` of the history, with what was recorded about each.
pub fn raw_messages(
    messages: &[Message],
    usage: &[Option<Usage>],
    calls: &[LlmCallStats],
    from: usize,
    to: usize,
) -> Vec<RawMessage> {
    messages
        .iter()
        .enumerate()
        .take(to)
        .skip(from)
        .map(|(seq, m)| RawMessage {
            seq,
            role: m.role,
            content: m.content.clone(),
            usage: usage.get(seq).cloned().flatten(),
            thinking_ms: calls
                .iter()
                .find(|s| s.seq == seq)
                .and_then(|s| s.thinking_ms),
        })
        .collect()
}

/// The steps of the latest `update_plan` call or approved plan (#201), which a windowed history
/// may not include.
pub(crate) fn latest_plan(messages: &[Message]) -> Option<serde_json::Value> {
    messages
        .iter()
        .rev()
        .flat_map(|m| m.content.iter().rev())
        .find_map(|p| match p {
            ContentPart::ToolCall(c) if c.name == "update_plan" => {
                c.arguments.get("steps").filter(|s| s.is_array()).cloned()
            }
            ContentPart::ToolResult(r) => crate::plan_mode::approved_steps(r)
                .and_then(|steps| serde_json::to_value(steps).ok()),
            _ => None,
        })
}

#[derive(Debug, Clone, Serialize)]
pub struct CheckpointView {
    pub epoch: usize,
    pub up_to_seq: usize,
    pub summary: Message,
}

#[derive(Debug, Clone, Serialize)]
pub struct PendingApproval {
    pub call: ToolCall,
    pub reason: String,
    /// `approval` (approve / deny) or `input` (answer with `decision: "answer"`).
    pub kind: &'static str,
    /// What the card shows: a diff, the command, the skill or server settings.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview: Option<serde_json::Value>,
}

/// Usage of one LLM call, normalized across providers.
#[derive(Debug, Clone, Serialize)]
pub struct TurnUsage {
    pub turn: usize,
    /// Seq of the assistant message this call produced.
    pub seq: usize,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_creation_tokens: u64,
    /// All prompt tokens (cached or not), whatever the provider's accounting.
    pub prompt_tokens: u64,
    /// `cache_read_tokens / prompt_tokens`.
    pub cache_hit_rate: f64,
    /// Time to first streamed content (calls made before metrics existed have none).
    pub ttft_ms: Option<u64>,
    pub latency_ms: Option<u64>,
    pub request: Option<RequestSummary>,
    /// Number of provider-executed server tool calls in this response (`web_search_call`, etc.).
    /// When non-zero, `prompt_tokens` is cumulative across the provider's internal tool loop.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub server_tool_calls: usize,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

#[derive(Debug, Clone, Serialize)]
pub struct UsageView {
    pub ledger: UsageLedger,
    /// The calls that produced the messages in `raw`.
    pub per_turn: Vec<TurnUsage>,
    /// Sums over every call of the session, whatever the window.
    pub total: UsageTotal,
    /// Σ cache_read / Σ prompt over all turns.
    pub cache_hit_rate: f64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct UsageTotal {
    pub calls: usize,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_creation_tokens: u64,
    pub prompt_tokens: u64,
}

/// The calls whose message seq is in `window`, numbered within the whole session, and the
/// sums over all of them.
pub fn call_usage(
    policy: &CompactionPolicy,
    messages: &[Message],
    usage: &[Option<Usage>],
    calls: &[LlmCallStats],
    window: Range<usize>,
) -> (Vec<TurnUsage>, UsageTotal) {
    let mut per_turn = Vec::new();
    let mut total = UsageTotal::default();
    for (seq, u) in usage.iter().enumerate() {
        let Some(u) = u else { continue };
        let p = policy.context_tokens(u);
        let c = u.cache_read_tokens.unwrap_or(0);
        let written = u.cache_creation_tokens.unwrap_or(0);
        total.calls += 1;
        total.input_tokens += u.input_tokens;
        total.output_tokens += u.output_tokens;
        total.cache_read_tokens += c;
        total.cache_creation_tokens += written;
        total.prompt_tokens += p;
        if !window.contains(&seq) {
            continue;
        }
        let call = calls.iter().find(|s| s.seq == seq);
        let server_tool_calls = messages.get(seq).map_or(0, |m| {
            m.content
                .iter()
                .filter(|part| matches!(part, ContentPart::ServerToolUse { .. }))
                .count()
        });
        per_turn.push(TurnUsage {
            turn: total.calls,
            seq,
            input_tokens: u.input_tokens,
            output_tokens: u.output_tokens,
            cache_read_tokens: c,
            cache_creation_tokens: written,
            prompt_tokens: p,
            cache_hit_rate: ratio(c, p),
            ttft_ms: call.and_then(|s| s.ttft_ms),
            latency_ms: call.map(|s| s.latency_ms),
            request: call.map(|s| s.request.clone()),
            server_tool_calls,
        });
    }
    (per_turn, total)
}

#[derive(Debug, Clone, Serialize)]
pub struct ContextView {
    /// Prompt tokens of the latest call in the current epoch (`None` right after compaction).
    pub tokens: Option<u64>,
    pub max_tokens: u64,
    pub compaction_threshold: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ActiveView {
    /// Raw seq where the uncompacted tail starts (0 without compaction).
    pub from_seq: usize,
    pub messages: Vec<Message>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionDetail {
    #[serde(flatten)]
    pub meta: SessionMeta,
    /// A private chat (#278).
    pub ephemeral: bool,
    pub active: bool,
    /// Why the loop last stopped with an error (an LLM 429, a network failure, …). Cleared when
    /// the loop starts again; while it is set the session is not resumed automatically.
    pub last_error: Option<LoopError>,
    /// The thinking level requests use: the session's, or the provider's when it is `default`.
    pub effective_reasoning_effort: oort_agent::ReasoningEffort,
    /// Vendor of this session's provider (for UI capability detection, e.g. web search toggle).
    pub provider_vendor: oort_agent::Vendor,
    /// Effective provider-hosted server tools (session override or provider defaults).
    pub effective_server_tools: oort_agent::ServerToolConfig,
    pub settings: SessionConfig,
    pub phase: Phase,
    pub system_prompt: String,
    pub tools: Vec<ToolDefinition>,
    /// The agent has `save_attachment`, so it can open attached files that are not sent to the
    /// model (#270).
    pub can_open_files: bool,
    pub pending_approvals: Vec<PendingApproval>,
    pub pending_steers: usize,
    /// The text of the queued messages (`pending_steers`), oldest first.
    pub queued: Vec<String>,
    /// Skills whose body is loaded in the current epoch (explicit invocation).
    pub loaded_skills: Vec<String>,
    /// The whole history, or its latest part (`?tail=`; see `history`).
    pub raw: Vec<RawMessage>,
    pub history: HistoryWindow,
    pub plan: Option<serde_json::Value>,
    pub checkpoints: Vec<CheckpointView>,
    pub active_view: ActiveView,
    pub usage: UsageView,
    pub context: ContextView,
    /// What fills the context window, as of the latest call.
    pub context_breakdown: Option<ContextBreakdown>,
    /// The external ACP agent driving the session (#118): name, mode, modes, commands.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub acp: Option<serde_json::Value>,
    /// The sessions this one took its task from or handed it to (#200).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub handoff: Option<crate::handoff::HandoffView>,
    /// The latest scheduled or triggered run in the session (#53, #205).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub automation: Option<oort_storage::automation::SessionAutomation>,
    /// The Named Bot the session talks to (#256).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bot: Option<SessionBot>,
}

/// A loop that exited with an error, kept so clients can show it and offer a retry.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoopError {
    pub message: String,
    /// Unix milliseconds.
    pub at: i64,
    /// When the loop is retried automatically (provider setting), in Unix milliseconds.
    pub retry_at: Option<i64>,
    /// Automatic retries already made for this failure streak, and the provider's limit.
    pub attempt: u32,
    pub max_attempts: u32,
}

impl SessionDetail {
    pub fn build(
        meta: SessionMeta,
        active: bool,
        settings: SessionConfig,
        state: &AgentState,
        usage: &[Option<Usage>],
        calls: &[LlmCallStats],
        window_from: Option<usize>,
    ) -> Self {
        let policy = settings.policy();
        let total = state.messages().len();
        let from = window_from.unwrap_or(0).min(total);
        let raw = raw_messages(state.messages(), usage, calls, from, total);

        // A full snapshot also keeps a call whose message is not in the history.
        let window = from..window_from.map_or(usage.len(), |_| total);
        let (per_turn, usage_total) = call_usage(&policy, state.messages(), usage, calls, window);

        let pending_approvals = match &state.phase {
            Phase::AwaitingApproval { calls, decisions } => calls
                .iter()
                .filter_map(|c| match decisions.get(&c.id) {
                    Some(ToolDecision::NeedHumanApproval { reason }) => Some(PendingApproval {
                        call: c.clone(),
                        reason: reason.clone(),
                        kind: "approval",
                        preview: None,
                    }),
                    Some(ToolDecision::NeedUserInput { reason }) => Some(PendingApproval {
                        call: c.clone(),
                        reason: reason.clone(),
                        kind: "input",
                        preview: None,
                    }),
                    _ => None,
                })
                .collect(),
            _ => vec![],
        };

        Self {
            ephemeral: oort_agent::is_private_session(&meta.id),
            active,
            last_error: None,
            effective_reasoning_effort: Default::default(),
            provider_vendor: Default::default(),
            effective_server_tools: Default::default(),
            phase: state.phase.clone(),
            system_prompt: state.system_prompt().to_string(),
            can_open_files: state.tool_snapshot().is_some_and(|t| {
                t.iter()
                    .any(|d| d.name == crate::save_attachment::SAVE_ATTACHMENT)
            }),
            tools: state.tool_snapshot().map(<[_]>::to_vec).unwrap_or_default(),
            pending_approvals,
            pending_steers: state.pending_steers.len(),
            queued: state.pending_steers.iter().map(Message::text).collect(),
            loaded_skills: state.loaded_skills.iter().cloned().collect(),
            raw,
            history: HistoryWindow::new(from, total),
            plan: latest_plan(state.messages()),
            checkpoints: state
                .checkpoints()
                .iter()
                .enumerate()
                .map(|(i, c)| CheckpointView {
                    epoch: i + 1,
                    up_to_seq: c.up_to_index,
                    summary: c.summary_message.clone(),
                })
                .collect(),
            active_view: ActiveView {
                from_seq: state.latest_checkpoint().map_or(0, |c| c.up_to_index),
                // A copy of the history: windowed responses leave it out.
                messages: if window_from.is_some() {
                    Vec::new()
                } else {
                    state.active_view()
                },
            },
            usage: UsageView {
                ledger: state.usage.clone(),
                per_turn,
                cache_hit_rate: ratio(usage_total.cache_read_tokens, usage_total.prompt_tokens),
                total: usage_total,
            },
            context: ContextView {
                tokens: state.last_context_usage().map(|u| policy.context_tokens(u)),
                max_tokens: policy.max_context_tokens,
                compaction_threshold: (policy.max_context_tokens as f64 * policy.trigger_ratio)
                    as u64,
            },
            context_breakdown: None,
            acp: None,
            handoff: None,
            automation: None,
            bot: None,
            settings,
            meta,
        }
    }
}

fn ratio(a: u64, b: u64) -> f64 {
    if b == 0 { 0.0 } else { a as f64 / b as f64 }
}

/// One SSE message. `data:` is this JSON; `id:` is `{boot}:{seq}` so a reconnecting client
/// (`Last-Event-ID`) can resume within the same server process.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Envelope {
    /// First message of every connection. `resumed`: missed events follow and the client
    /// keeps its state; otherwise it must refetch the snapshot and adopt `live`.
    Hello {
        seq: u64,
        boot: String,
        resumed: bool,
        status: SessionStatus,
        active: bool,
        live: LiveTurn,
    },
    Agent {
        seq: u64,
        event: AgentEvent,
    },
    /// The background loop stopped (shutdown, cancel, halt, or a fatal error).
    LoopExited {
        seq: u64,
        error: Option<String>,
    },
    /// A `render_widget` call was committed (`widget` is its arguments; also in the history).
    Widget {
        seq: u64,
        call_id: String,
        widget: serde_json::Value,
    },
    /// Title or approval policy changed.
    SessionUpdated {
        seq: u64,
        title: String,
        approval_policy: ApprovalPolicyKind,
        reasoning_effort: oort_agent::ReasoningEffort,
        model: String,
    },
    /// The session switched between Plan and Act (#201).
    SessionModeChanged {
        seq: u64,
        mode: oort_agent::SessionMode,
    },
    /// A terminal in this session was created, updated (takeover/exit), or removed (#127).
    TerminalUpdated {
        seq: u64,
        terminal: oort_terminal::TerminalInfo,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        removed: bool,
    },
    /// The session was deleted; the stream ends.
    Deleted {
        seq: u64,
    },
    /// The subscriber fell behind and missed events: refetch the snapshot.
    Lagged {
        skipped: u64,
    },
}

impl Envelope {
    pub fn seq(&self) -> Option<u64> {
        match self {
            Self::Hello { seq, .. }
            | Self::Agent { seq, .. }
            | Self::LoopExited { seq, .. }
            | Self::Widget { seq, .. }
            | Self::SessionUpdated { seq, .. }
            | Self::SessionModeChanged { seq, .. }
            | Self::TerminalUpdated { seq, .. }
            | Self::Deleted { seq } => Some(*seq),
            Self::Lagged { .. } => None,
        }
    }
}

/// `GET /api/sessions/:id/export` (no secrets).
#[derive(Debug, Clone, Serialize)]
pub struct SessionExport {
    pub format: &'static str,
    pub exported_at: i64,
    pub meta: SessionMeta,
    pub settings: SessionConfig,
    pub provider: Option<ProviderSummary>,
    pub system_prompt: String,
    pub frozen_tools: Vec<ToolDefinition>,
    pub messages: Vec<RawMessage>,
    pub compactions: Vec<CheckpointView>,
    pub llm_calls: Vec<LlmCallStats>,
    pub phase: Phase,
    pub pending_steers: Vec<Message>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProviderSummary {
    pub id: String,
    pub name: String,
    pub kind: oort_agent::ProviderKind,
    pub base_url: Option<String>,
}

// ----- errors --------------------------------------------------------------------------------

/// The cached full text of a truncated tool result.
#[derive(Debug, Serialize)]
pub struct ToolOutputView {
    pub id: String,
    pub tool_name: String,
    pub content: String,
    pub total_chars: usize,
    pub total_lines: usize,
}

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("not found: {0}")]
    NotFound(String),
    #[error("{0}")]
    BadRequest(String),
    #[error("{0}")]
    Conflict(String),
    /// A request without (valid) credentials, on endpoints that ask for them.
    #[error("{0}")]
    Unauthorized(String),
    #[error("{0}")]
    Forbidden(String),
    /// An upstream (LLM provider or MCP server) failed.
    #[error("{0}")]
    BadGateway(String),
    #[error("{0}")]
    Internal(String),
}

impl From<StoreError> for ApiError {
    fn from(e: StoreError) -> Self {
        match e {
            StoreError::NotFound(id) => Self::NotFound(id),
            StoreError::Conflict(m) => Self::Conflict(m),
            other => Self::Internal(other.to_string()),
        }
    }
}

impl From<oort_terminal::TerminalError> for ApiError {
    fn from(e: oort_terminal::TerminalError) -> Self {
        use oort_terminal::TerminalError as E;
        match e {
            E::Conflict(m) => Self::Conflict(m),
            E::Internal(m) => Self::Internal(m),
        }
    }
}

impl From<oort_workbench::WorkbenchError> for ApiError {
    fn from(e: oort_workbench::WorkbenchError) -> Self {
        use oort_workbench::WorkbenchError as E;
        match e {
            E::NotFound(m) => Self::NotFound(m),
            E::BadRequest(m) => Self::BadRequest(m),
            E::Conflict(m) => Self::Conflict(m),
            E::Forbidden(m) => Self::Forbidden(m),
            E::BadGateway(m) => Self::BadGateway(m),
            E::Internal(m) => Self::Internal(m),
        }
    }
}

impl From<oort_stickers::StickerError> for ApiError {
    fn from(e: oort_stickers::StickerError) -> Self {
        use oort_stickers::StickerError as E;
        match e {
            E::NotFound(m) => Self::NotFound(m),
            E::BadRequest(m) => Self::BadRequest(m),
            E::Conflict(m) => Self::Conflict(m),
            E::BadGateway(m) => Self::BadGateway(m),
            E::Internal(m) => Self::Internal(m),
        }
    }
}

impl From<oort_project_docs::DocsError> for ApiError {
    fn from(e: oort_project_docs::DocsError) -> Self {
        use oort_project_docs::DocsError as E;
        match e {
            E::NotFound(m) => Self::NotFound(m),
            E::BadRequest(m) => Self::BadRequest(m),
            E::Conflict(m) => Self::Conflict(m),
            E::Internal(m) => Self::Internal(m),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = match self {
            Self::NotFound(_) => StatusCode::NOT_FOUND,
            Self::BadRequest(_) => StatusCode::BAD_REQUEST,
            Self::Conflict(_) => StatusCode::CONFLICT,
            Self::Unauthorized(_) => StatusCode::UNAUTHORIZED,
            Self::Forbidden(_) => StatusCode::FORBIDDEN,
            Self::BadGateway(_) => StatusCode::BAD_GATEWAY,
            Self::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        };
        (
            status,
            Json(serde_json::json!({ "error": self.to_string() })),
        )
            .into_response()
    }
}
