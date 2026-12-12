//! Cross-protocol agent handoff (#200).
//!
//! - `POST /api/sessions/{id}/handoff/preview`         — drafts the brief for the next agent
//! - `POST /api/sessions/{id}/handoff`                 — starts a session on it (`A → B`)
//! - `POST /api/sessions/{id}/handoff/return/preview`  — drafts the delivery back
//! - `POST /api/sessions/{id}/handoff/return`          — delivers it to the parent (`B → A`)
//! - `POST /api/sessions/{id}/handoff/reclaim`         — takes the workspace back without one
//!
//! Only a bounded, editable text crosses between agents, always as an ordinary user message:
//! neither session's prompt, tools or earlier messages change, so prefix caches stay valid.

pub mod packet;

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Json, Path, State};
use axum::routing::post;
use oort_agent::{ApprovalPolicyKind, HandoffStatus, HandoffWorktreeMode, ReasoningEffort};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::api::{ApiError, SessionDetail, SessionSummary};
use crate::manager::SessionManager;
use crate::plan_mode::ResolvePlanRequest;

type AppState = Arc<SessionManager>;

/// What runs a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Backend {
    Native,
    Acp,
    CodexAppServer,
}

impl Backend {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::Acp => "acp",
            Self::CodexAppServer => "codex_app_server",
        }
    }
}

/// How a brief is written.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PacketMode {
    /// By the session's model, outside the conversation.
    Distilled,
    /// Assembled from the history, without a model call.
    #[default]
    Fast,
}

const DISTILL_CACHE_CAP: usize = 64;

/// Cache key for a model-written handoff or return summary.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct DistillCacheKey {
    pub session_id: String,
    pub returning: bool,
    pub message_count: usize,
    pub model: String,
}

/// Bounded in-memory LRU cache of distilled handoff/return answers so reopening the dialog
/// without new messages does not spend tokens twice.
#[derive(Debug, Default)]
pub struct DistillCache {
    entries: BTreeMap<DistillCacheKey, (u64, String)>,
    seq: u64,
}

impl DistillCache {
    pub fn get(&mut self, key: &DistillCacheKey) -> Option<String> {
        let (seq, text) = self.entries.get_mut(key)?;
        self.seq += 1;
        *seq = self.seq;
        Some(text.clone())
    }

    pub fn insert(&mut self, key: DistillCacheKey, text: String) {
        self.seq += 1;
        self.entries.insert(key, (self.seq, text));
        while self.entries.len() > DISTILL_CACHE_CAP {
            if let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, (s, _))| *s)
                .map(|(k, _)| k.clone())
            {
                self.entries.remove(&oldest);
            } else {
                break;
            }
        }
    }

    pub fn remove_session(&mut self, session_id: &str) {
        self.entries.retain(|k, _| k.session_id != session_id);
    }
}

/// Who receives the task.
#[derive(Debug, Clone, Deserialize)]
pub struct HandoffTarget {
    pub target_protocol: Backend,
    #[serde(default)]
    pub target_preset_id: Option<String>,
    /// Native: defaults to the preset's, then to the source session's.
    #[serde(default)]
    pub target_provider_id: Option<String>,
    /// The external agent (`acp`, `codex_app_server`).
    #[serde(default)]
    pub target_agent_id: Option<String>,
}

/// A reviewed plan (#201) to be carried out by the receiving agent.
#[derive(Debug, Clone, Deserialize)]
pub struct PlanHandoff {
    pub call_id: String,
    /// The user's edits, as they would approve them.
    pub review: ResolvePlanRequest,
}

#[derive(Debug, Clone, Deserialize)]
pub struct HandoffPreviewRequest {
    #[serde(flatten)]
    pub target: HandoffTarget,
    #[serde(default)]
    pub mode: PacketMode,
    /// Bypass the cached distilled summary and ask the model again.
    #[serde(default)]
    pub refresh: bool,
    #[serde(default)]
    pub worktree_mode: HandoffWorktreeMode,
    #[serde(default)]
    pub plan: Option<PlanHandoff>,
}

#[derive(Debug, Clone, Serialize)]
pub struct HandoffPreview {
    pub packet_markdown: String,
    pub estimated_tokens: u64,
    pub token_budget: u64,
    pub workspace_summary: String,
    pub branch: Option<String>,
    pub dirty_files_count: usize,
    /// The mode that wrote the brief: `fast` when a model could not.
    pub mode: PacketMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback_reason: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct HandoffRequest {
    #[serde(flatten)]
    pub target: HandoffTarget,
    #[serde(default)]
    pub target_model: Option<String>,
    #[serde(default)]
    pub reasoning_effort: Option<ReasoningEffort>,
    /// Initial config options of an external agent.
    #[serde(default)]
    pub acp_config: Option<BTreeMap<String, Value>>,
    #[serde(default)]
    pub approval_policy: Option<ApprovalPolicyKind>,
    #[serde(default)]
    pub worktree_mode: HandoffWorktreeMode,
    /// Copy uncommitted changes into a forked worktree.
    #[serde(default = "yes")]
    pub carry_uncommitted: bool,
    /// Codex: pursue the brief's goal autonomously.
    #[serde(default)]
    pub start_goal: bool,
    /// Stop the source's agent process (it starts again on the next message).
    #[serde(default)]
    pub stop_source_process: bool,
    pub packet_text: String,
    #[serde(default)]
    pub plan: Option<PlanHandoff>,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Serialize)]
pub struct HandoffResponse {
    pub session: SessionSummary,
    /// The session runs, but the goal could not be started.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub goal_error: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ReturnPreviewRequest {
    #[serde(default)]
    pub mode: PacketMode,
    /// Bypass the cached distilled summary and ask the model again.
    #[serde(default)]
    pub refresh: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct DiffSummary {
    pub branch: Option<String>,
    pub files: usize,
    pub additions: usize,
    pub deletions: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct Verification {
    pub command: String,
    pub passed: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReturnPreview {
    pub parent_session_id: String,
    pub parent_title: String,
    pub return_markdown: String,
    pub estimated_tokens: u64,
    pub token_budget: u64,
    pub diff_summary: DiffSummary,
    pub verification: Vec<Verification>,
    /// The agent process of this session is running.
    pub process_alive: bool,
    pub mode: PacketMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback_reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryMode {
    SendNow,
    PrefillComposer,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ReturnRequest {
    pub return_text: String,
    pub delivery_mode: DeliveryMode,
    #[serde(default)]
    pub stop_child_process: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReturnResponse {
    pub parent_session_id: String,
    pub returned_at: i64,
    /// What was delivered, or what goes into the composer.
    pub return_text: String,
}

/// A session at the other end of a handoff.
#[derive(Debug, Clone, Serialize)]
pub struct HandoffPeer {
    pub session_id: String,
    pub title: String,
    pub backend: Backend,
    /// The external agent's name, or the model of a native session.
    pub agent: String,
    pub status: Option<HandoffStatus>,
    pub worktree_mode: Option<HandoffWorktreeMode>,
    pub running: bool,
}

/// Where a session stands in handoffs (`SessionDetail.handoff`).
#[derive(Debug, Clone, Serialize)]
pub struct HandoffView {
    pub status: Option<HandoffStatus>,
    pub worktree_mode: Option<HandoffWorktreeMode>,
    /// Another session works in this one's files.
    pub workspace_locked: bool,
    pub backend: Backend,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<HandoffPeer>,
    pub children: Vec<HandoffPeer>,
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/sessions/{id}/handoff/preview", post(preview))
        .route("/sessions/{id}/handoff", post(handoff))
        .route(
            "/sessions/{id}/handoff/return/preview",
            post(return_preview),
        )
        .route("/sessions/{id}/handoff/return", post(deliver))
        .route("/sessions/{id}/handoff/reclaim", post(reclaim))
}

async fn preview(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<HandoffPreviewRequest>,
) -> Result<Json<HandoffPreview>, ApiError> {
    Ok(Json(m.handoff_preview(&id, req).await?))
}

async fn handoff(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<HandoffRequest>,
) -> Result<Json<HandoffResponse>, ApiError> {
    Ok(Json(m.handoff(&id, req).await?))
}

async fn return_preview(
    State(m): State<AppState>,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Json<ReturnPreview>, ApiError> {
    let req = crate::routes::optional_body(&body)?;
    Ok(Json(m.return_preview(&id, req).await?))
}

async fn deliver(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<ReturnRequest>,
) -> Result<Json<ReturnResponse>, ApiError> {
    Ok(Json(m.return_handoff(&id, req).await?))
}

async fn reclaim(
    State(m): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<SessionDetail>, ApiError> {
    m.reclaim_workspace(&id).await?;
    Ok(Json(m.detail(&id).await?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(session: &str, count: usize) -> DistillCacheKey {
        DistillCacheKey {
            session_id: session.into(),
            returning: false,
            message_count: count,
            model: "m".into(),
        }
    }

    #[test]
    fn distill_cache_hits_evicts_lru_and_removes_session() {
        let mut cache = DistillCache::default();
        let k0 = key("s0", 2);
        cache.insert(k0.clone(), "v0".into());
        assert_eq!(cache.get(&k0).as_deref(), Some("v0"));

        for i in 1..=DISTILL_CACHE_CAP {
            cache.insert(key(&format!("s{i}"), 2), format!("v{i}"));
        }
        // Refresh s0 wasn't called after s1..s64, so s0 is oldest and evicted.
        assert_eq!(cache.entries.len(), DISTILL_CACHE_CAP);
        assert_eq!(cache.get(&k0), None);
        assert_eq!(cache.get(&key("s1", 2)).as_deref(), Some("v1"));

        cache.remove_session("s1");
        assert_eq!(cache.get(&key("s1", 2)), None);
    }
}
