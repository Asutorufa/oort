//! Cross-session inspection and orchestration tools (#230).
//!
//! Shared by both native Oort sessions (registered in-process when the `session_control` tool
//! group is enabled) and external agents (`ACP` / `codex app-server`, exposed through the
//! internal MCP bridge in `crate::acp::bridge` when authorized by a [`BridgeGrant`]).

use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use oort_agent::{
    LocalTool, LocalToolExecutor, SessionMeta, SessionStatus, Tool, ToolContext, ToolError,
    ToolOutput,
};
use oort_llm::ToolDefinition;
use serde_json::{Value, json};

use crate::external_agent::{BridgeGrant, MAX_SESSION_SPAWN_DEPTH, TargetScope};
use crate::manager::SessionManager;
use crate::session_tools::{HistoryTarget, READ_SESSION_MESSAGES, ReadSessionMessages};

mod create;
mod messaging;

pub use create::CreateSessionTool;
pub use messaging::SendMessageTool;
pub(crate) use messaging::without_sender_header;

pub const LIST_SESSIONS: &str = "list_sessions";
pub const CREATE_SESSION: &str = "create_session";
pub const SEND_MESSAGE: &str = "send_message";
pub const STOP_SESSION: &str = "stop_session";
pub const WAIT_SESSION: &str = "wait_session";

const DEFAULT_LIST_LIMIT: usize = 25;
const MAX_LIST_LIMIT: usize = 100;
const DEFAULT_WAIT_TIMEOUT_SECS: u64 = 30;
const MAX_WAIT_TIMEOUT_SECS: u64 = 300;
const WAIT_POLL_INTERVAL: Duration = Duration::from_millis(100);

/// Authorization and isolation context for session-control tool calls.
#[derive(Clone)]
pub struct SessionControlScope {
    pub manager: Weak<SessionManager>,
    pub caller_session_id: String,
    pub project_id: Option<String>,
    pub target_scope: TargetScope,
    pub spawn_depth: u32,
    /// `send_message`.
    pub allow_send: bool,
    /// `create_session` and `stop_session` (never at [`MAX_SESSION_SPAWN_DEPTH`] or deeper).
    pub allow_lifecycle: bool,
}

impl SessionControlScope {
    pub fn from_bridge_grant(manager: &Arc<SessionManager>, grant: &BridgeGrant) -> Self {
        Self {
            manager: Arc::downgrade(manager),
            caller_session_id: grant.session_id.clone(),
            project_id: grant.project_id.clone(),
            target_scope: grant.target_scope,
            spawn_depth: grant.spawn_depth,
            allow_send: grant.can_send_messages(),
            allow_lifecycle: grant.can_manage_lifecycle(),
        }
    }

    pub fn for_native(
        manager: Weak<SessionManager>,
        caller_session_id: String,
        project_id: Option<String>,
        spawn_depth: u32,
    ) -> Self {
        Self {
            manager,
            caller_session_id,
            project_id,
            target_scope: TargetScope::SameProject,
            spawn_depth,
            allow_send: true,
            allow_lifecycle: spawn_depth < MAX_SESSION_SPAWN_DEPTH,
        }
    }

    fn upgrade(&self) -> Result<Arc<SessionManager>, ToolError> {
        self.manager
            .upgrade()
            .ok_or_else(|| ToolError::Failed("session manager is no longer available".into()))
    }

    fn check_send(&self) -> Result<(), ToolError> {
        if !self.allow_send {
            return Err(ToolError::Failed(
                "sending messages to other sessions is not authorized for this session".into(),
            ));
        }
        Ok(())
    }

    fn check_lifecycle(&self) -> Result<(), ToolError> {
        if !self.allow_lifecycle || self.spawn_depth >= MAX_SESSION_SPAWN_DEPTH {
            return Err(ToolError::Failed(
                "creating and stopping sessions is not authorized for this session".into(),
            ));
        }
        Ok(())
    }

    fn check_not_self(&self, target_id: &str, action: &str) -> Result<(), ToolError> {
        if target_id == self.caller_session_id {
            return Err(ToolError::InvalidArguments(format!(
                "`{action}` cannot target the caller's own session (`{target_id}`)"
            )));
        }
        Ok(())
    }

    fn allows_project(&self, target_project_id: Option<&str>) -> bool {
        match self.target_scope {
            TargetScope::All => true,
            TargetScope::SameProject => target_project_id == self.project_id.as_deref(),
        }
    }

    fn check_not_private(&self, target: &SessionMeta) -> Result<(), ToolError> {
        if oort_agent::is_private_session(&target.id) {
            return Err(ToolError::Failed("access denied: a private chat".into()));
        }
        Ok(())
    }

    fn check_target(&self, target: &SessionMeta) -> Result<(), ToolError> {
        self.check_not_private(target)?;
        if !self.allows_project(target.lineage.project_id.as_deref()) {
            return Err(ToolError::Failed(format!(
                "access denied: session `{}` is outside this session's project scope",
                target.id
            )));
        }
        Ok(())
    }
}

/// Normalizes persisted + in-memory session state into the status string reported to LLMs.
///
/// Note: an idle session's background loop remains in `SessionManager.active` while waiting for
/// the next prompt, so `SessionStatus::Idle` takes precedence over `active`.
pub fn live_status_str(status: SessionStatus, _active: bool, failed: bool) -> &'static str {
    match status {
        SessionStatus::Halted => "halted",
        SessionStatus::NeedsApproval => "waiting_approval",
        SessionStatus::Running if failed => "error",
        SessionStatus::Running => "running",
        SessionStatus::Idle if failed => "error",
        SessionStatus::Idle => "idle",
    }
}

fn require_scope(scope: &Option<SessionControlScope>) -> Result<&SessionControlScope, ToolError> {
    scope
        .as_ref()
        .ok_or_else(|| ToolError::Failed("no active session manager available".into()))
}

fn require_nonempty_str<'a>(args: &'a Value, key: &str) -> Result<&'a str, ToolError> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ToolError::InvalidArguments(format!("missing string argument `{key}`")))
}

fn optional_nonempty_str(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

// ----- list_sessions -------------------------------------------------------------------------

pub struct ListSessions {
    pub scope: Option<SessionControlScope>,
}

impl Tool for ListSessions {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::new(
            LIST_SESSIONS,
            "List existing Oort sessions along with their live execution state (`idle`, \
             `running`, `waiting_approval`, `error`, or `halted`). Respects the caller's \
             project isolation scope.",
            json!({
                "type": "object",
                "properties": {
                    "project_id": {
                        "type": "string",
                        "description": "Optional project ID filter."
                    },
                    "status": {
                        "type": "string",
                        "enum": ["idle", "running", "waiting_approval", "error", "halted"],
                        "description": "Optional live execution status filter."
                    },
                    "query": {
                        "type": "string",
                        "description": "Optional case-insensitive substring filter on session title or ID."
                    },
                    "include_archived": {
                        "type": "boolean",
                        "description": "Include archived sessions (default false)."
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 100,
                        "description": "Maximum number of sessions to return (default 25, max 100)."
                    }
                }
            }),
        )
    }

    fn is_read_only(&self) -> bool {
        true
    }
}

#[async_trait]
impl LocalTool for ListSessions {
    async fn run(&self, args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let scope = require_scope(&self.scope)?;
        let m = scope.upgrade()?;

        let requested_project = optional_nonempty_str(&args, "project_id");
        if let Some(pid) = requested_project.as_deref()
            && !scope.allows_project(Some(pid))
        {
            return Err(ToolError::Failed(format!(
                "access denied: project `{pid}` is outside this session's project scope"
            )));
        }
        let status_filter = optional_nonempty_str(&args, "status");
        if let Some(st) = status_filter.as_deref()
            && !matches!(
                st,
                "idle" | "running" | "waiting_approval" | "error" | "halted"
            )
        {
            return Err(ToolError::InvalidArguments(format!(
                "invalid `status` `{st}`; expected idle, running, waiting_approval, error, or halted"
            )));
        }
        let query = optional_nonempty_str(&args, "query").map(|q| q.to_ascii_lowercase());
        let include_archived = args
            .get("include_archived")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .map(|n| (n as usize).clamp(1, MAX_LIST_LIMIT))
            .unwrap_or(DEFAULT_LIST_LIMIT);

        let all = m
            .list()
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;
        let mut sessions: Vec<Value> = all
            .into_iter()
            .filter(|s| !s.meta.is_branch_hidden && s.meta.lineage.parent_session_id.is_none())
            .filter(|s| include_archived || !s.meta.archived)
            .filter(|s| scope.allows_project(s.meta.lineage.project_id.as_deref()))
            .filter(|s| {
                requested_project
                    .as_deref()
                    .is_none_or(|pid| s.meta.lineage.project_id.as_deref() == Some(pid))
            })
            .filter(|s| {
                let st = live_status_str(s.meta.status, s.active, s.failed);
                status_filter.as_deref().is_none_or(|want| want == st)
            })
            .filter(|s| {
                query.as_deref().is_none_or(|needle| {
                    s.meta.title.to_ascii_lowercase().contains(needle)
                        || s.meta.id.to_ascii_lowercase().contains(needle)
                })
            })
            .map(|s| {
                let status = live_status_str(s.meta.status, s.active, s.failed);
                json!({
                    "id": s.meta.id,
                    "title": s.meta.title,
                    "status": status,
                    "is_current": s.meta.id == scope.caller_session_id,
                    "project_id": s.meta.lineage.project_id,
                    "provider": s.meta.provider,
                    "model": s.meta.model,
                    "message_count": s.meta.message_count,
                    "archived": s.meta.archived,
                    "updated_at": s.meta.updated_at,
                })
            })
            .collect();
        let total = sessions.len();
        sessions.truncate(limit);

        let payload = json!({
            "total": total,
            "sessions": sessions,
        });
        serde_json::to_string(&payload)
            .map(ToolOutput::ok)
            .map_err(|e| ToolError::Failed(e.to_string()))
    }
}

// ----- scoped read_session_messages (for MCP bridge) -----------------------------------------

/// Wraps [`ReadSessionMessages`] with [`SessionControlScope`] project-isolation enforcement.
pub struct ScopedReadSessionMessages {
    pub scope: SessionControlScope,
}

impl Tool for ScopedReadSessionMessages {
    fn definition(&self) -> ToolDefinition {
        ReadSessionMessages { target: None }.definition()
    }

    fn is_read_only(&self) -> bool {
        true
    }
}

#[async_trait]
impl LocalTool for ScopedReadSessionMessages {
    async fn run(&self, args: Value, ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let m = self.scope.upgrade()?;
        let target_id = optional_nonempty_str(&args, "session_id")
            .unwrap_or_else(|| self.scope.caller_session_id.clone());
        let stored = m
            .store()
            .load_state(&target_id)
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;
        self.scope.check_target(&stored.meta)?;

        let inner = ReadSessionMessages {
            target: Some(HistoryTarget {
                store: Arc::clone(m.store()),
                session_id: self.scope.caller_session_id.clone(),
                can_read_all_sessions: true,
            }),
        };
        inner.run(args, ctx).await
    }
}

// ----- stop_session --------------------------------------------------------------------------

pub struct StopSessionTool {
    pub scope: Option<SessionControlScope>,
}

impl Tool for StopSessionTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::new(
            STOP_SESSION,
            "Cancel the currently running turn on another Oort session. Cannot target the \
             caller's own session.",
            json!({
                "type": "object",
                "properties": {
                    "session_id": {
                        "type": "string",
                        "description": "Target session ID to stop."
                    }
                },
                "required": ["session_id"]
            }),
        )
    }

    fn is_read_only(&self) -> bool {
        false
    }
}

#[async_trait]
impl LocalTool for StopSessionTool {
    async fn run(&self, args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let scope = require_scope(&self.scope)?;
        scope.check_lifecycle()?;
        let session_id = require_nonempty_str(&args, "session_id")?;
        scope.check_not_self(session_id, STOP_SESSION)?;

        let m = scope.upgrade()?;
        let stored = m
            .store()
            .load_state(session_id)
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;
        scope.check_target(&stored.meta)?;

        let cancelled = m
            .cancel(session_id)
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;

        let payload = json!({
            "session_id": session_id,
            "stopped": cancelled,
        });
        serde_json::to_string(&payload)
            .map(ToolOutput::ok)
            .map_err(|e| ToolError::Failed(e.to_string()))
    }
}

// ----- wait_session --------------------------------------------------------------------------

pub struct WaitSessionTool {
    pub scope: Option<SessionControlScope>,
}

impl Tool for WaitSessionTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::new(
            WAIT_SESSION,
            "Wait up to `timeout_sec` seconds until a target session is no longer `running` \
             (reaches `idle`, `waiting_approval`, `error`, or `halted`). Cancellable.",
            json!({
                "type": "object",
                "properties": {
                    "session_id": {
                        "type": "string",
                        "description": "Target session ID to wait on."
                    },
                    "timeout_sec": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 300,
                        "description": "Maximum seconds to wait (default 30, max 300)."
                    }
                },
                "required": ["session_id"]
            }),
        )
    }

    fn is_read_only(&self) -> bool {
        true
    }
}

#[async_trait]
impl LocalTool for WaitSessionTool {
    async fn run(&self, args: Value, ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let scope = require_scope(&self.scope)?;
        let session_id = require_nonempty_str(&args, "session_id")?;
        let timeout_sec = args
            .get("timeout_sec")
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_WAIT_TIMEOUT_SECS)
            .clamp(1, MAX_WAIT_TIMEOUT_SECS);

        let m = scope.upgrade()?;
        let stored = m
            .store()
            .load_state(session_id)
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;
        scope.check_target(&stored.meta)?;

        let deadline = Instant::now() + Duration::from_secs(timeout_sec);
        let ids = vec![session_id.to_string()];
        loop {
            let stored = m
                .store()
                .load_state(session_id)
                .await
                .map_err(|e| ToolError::Failed(e.to_string()))?;
            let view = m.runtime_view(&ids).await;
            let active = view.active.contains(session_id);
            let err = view.errors.get(session_id);
            let status = live_status_str(stored.meta.status, active, err.is_some());
            if status != "running" {
                let payload = json!({
                    "session_id": session_id,
                    "status": status,
                    "timed_out": false,
                    "message_count": stored.meta.message_count,
                    "error": err.map(|e| &e.message),
                });
                return serde_json::to_string(&payload)
                    .map(ToolOutput::ok)
                    .map_err(|e| ToolError::Failed(e.to_string()));
            }
            let now = Instant::now();
            if now >= deadline {
                let payload = json!({
                    "session_id": session_id,
                    "status": status,
                    "timed_out": true,
                    "message_count": stored.meta.message_count,
                });
                return serde_json::to_string(&payload)
                    .map(ToolOutput::ok)
                    .map_err(|e| ToolError::Failed(e.to_string()));
            }
            let sleep_for = WAIT_POLL_INTERVAL.min(deadline - now);
            tokio::select! {
                _ = ctx.cancel.cancelled() => {
                    return Err(ToolError::Cancelled);
                }
                _ = tokio::time::sleep(sleep_for) => {}
            }
        }
    }
}

/// Builds a [`LocalToolExecutor`] with the authorized session-control tools: `allow_send` adds
/// `send_message`, `allow_lifecycle` adds `create_session` and `stop_session`.
///
/// `include_read_messages` should be `true` for the MCP bridge (which does not otherwise register
/// `read_session_messages`) and `false` for native sessions (which already register it via
/// `session_tools::executor`).
pub fn executor(
    scope: Option<SessionControlScope>,
    allow_send: bool,
    allow_lifecycle: bool,
    include_read_messages: bool,
) -> LocalToolExecutor {
    let mut ex = LocalToolExecutor::new()
        .with_tool(Arc::new(ListSessions {
            scope: scope.clone(),
        }))
        .with_tool(Arc::new(WaitSessionTool {
            scope: scope.clone(),
        }));
    if include_read_messages && let Some(s) = scope.clone() {
        ex = ex.with_tool(Arc::new(ScopedReadSessionMessages { scope: s }));
    }
    if allow_send {
        ex = ex.with_tool(Arc::new(SendMessageTool {
            scope: scope.clone(),
        }));
    }
    if allow_lifecycle {
        ex = ex
            .with_tool(Arc::new(CreateSessionTool {
                scope: scope.clone(),
            }))
            .with_tool(Arc::new(StopSessionTool { scope }));
    }
    ex
}

/// Session-control tool names by the capability that offers them. The MCP bridge's `TOOLS`
/// holds their `tools/list` order.
pub const READ_TOOLS: [&str; 3] = [LIST_SESSIONS, READ_SESSION_MESSAGES, WAIT_SESSION];
pub const SEND_TOOLS: [&str; 1] = [SEND_MESSAGE];
pub const LIFECYCLE_TOOLS: [&str; 2] = [CREATE_SESSION, STOP_SESSION];
