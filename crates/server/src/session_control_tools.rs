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

use crate::api::{CreateSessionRequest, InputRequest};
use crate::config::SessionConfig;
use crate::external_agent::{BridgeGrant, MAX_SESSION_SPAWN_DEPTH, TargetScope};
use crate::manager::{ACP_PROVIDER, SessionManager};
use crate::session_tools::{HistoryTarget, READ_SESSION_MESSAGES, ReadSessionMessages};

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
    pub allow_control: bool,
}

impl SessionControlScope {
    pub fn from_bridge_grant(manager: &Arc<SessionManager>, grant: &BridgeGrant) -> Self {
        Self {
            manager: Arc::downgrade(manager),
            caller_session_id: grant.session_id.clone(),
            project_id: grant.project_id.clone(),
            target_scope: grant.target_scope,
            spawn_depth: grant.spawn_depth,
            allow_control: grant.can_control_sessions(),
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
            allow_control: spawn_depth < MAX_SESSION_SPAWN_DEPTH,
        }
    }

    fn upgrade(&self) -> Result<Arc<SessionManager>, ToolError> {
        self.manager
            .upgrade()
            .ok_or_else(|| ToolError::Failed("session manager is no longer available".into()))
    }

    fn check_control(&self) -> Result<(), ToolError> {
        if !self.allow_control || self.spawn_depth >= MAX_SESSION_SPAWN_DEPTH {
            return Err(ToolError::Failed(
                "session control write operations are not authorized for this session".into(),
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

    fn check_target(&self, target: &SessionMeta) -> Result<(), ToolError> {
        if oort_agent::is_private_session(&target.id) {
            return Err(ToolError::Failed("access denied: a private chat".into()));
        }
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

// ----- create_session ------------------------------------------------------------------------

pub struct CreateSessionTool {
    pub scope: Option<SessionControlScope>,
}

impl Tool for CreateSessionTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::new(
            CREATE_SESSION,
            "Create a new Oort session (native, ACP, or codex app-server), optionally kicking \
             off an initial turn with `message`. If no `acp_agent_id`, `preset_id`, or \
             `provider_id` is specified, inherits the caller session's backend.",
            json!({
                "type": "object",
                "properties": {
                    "title": {
                        "type": "string",
                        "description": "Optional session title."
                    },
                    "project_id": {
                        "type": "string",
                        "description": "Optional project ID (defaults to and is restricted to the caller's project when SameProject isolation is active)."
                    },
                    "preset_id": {
                        "type": "string",
                        "description": "Optional native preset ID."
                    },
                    "provider_id": {
                        "type": "string",
                        "description": "Optional native provider ID."
                    },
                    "model": {
                        "type": "string",
                        "description": "Optional model override (on an external agent: its model config option)."
                    },
                    "acp_agent_id": {
                        "type": "string",
                        "description": "Optional external ACP / codex app-server agent ID."
                    },
                    "workspace_root": {
                        "type": "string",
                        "description": "Optional workspace root path."
                    },
                    "message": {
                        "type": "string",
                        "description": "Optional initial user prompt; when provided, starts the first turn immediately."
                    }
                }
            }),
        )
    }

    fn is_read_only(&self) -> bool {
        false
    }
}

#[async_trait]
impl LocalTool for CreateSessionTool {
    async fn run(&self, args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let scope = require_scope(&self.scope)?;
        scope.check_control()?;
        let m = scope.upgrade()?;

        let requested_project = optional_nonempty_str(&args, "project_id");
        let project_id = match scope.target_scope {
            TargetScope::SameProject => {
                if let Some(pid) = requested_project.as_deref()
                    && Some(pid) != scope.project_id.as_deref()
                {
                    return Err(ToolError::Failed(format!(
                        "access denied: cannot create a session in project `{pid}` outside caller's project scope"
                    )));
                }
                scope.project_id.clone()
            }
            TargetScope::All => requested_project.or_else(|| scope.project_id.clone()),
        };

        let acp_agent_id = optional_nonempty_str(&args, "acp_agent_id");
        let preset_id = optional_nonempty_str(&args, "preset_id");
        let mut provider_id = optional_nonempty_str(&args, "provider_id");
        let mut model = optional_nonempty_str(&args, "model");
        let mut workspace_root = optional_nonempty_str(&args, "workspace_root");
        let mut inherited = None;

        // Inherit backend & workspace defaults from the caller session when omitted.
        if acp_agent_id.is_none()
            && preset_id.is_none()
            && provider_id.is_none()
            && let Ok(caller) = m.store().load_state(&scope.caller_session_id).await
        {
            if workspace_root.is_none() {
                workspace_root = caller.meta.lineage.workspace_root.clone();
            }
            if caller.meta.provider == ACP_PROVIDER {
                // The caller's agent, with its mode and config options.
                inherited = m
                    .registry()
                    .acp_agents
                    .acp_binding(&scope.caller_session_id)
                    .await
                    .ok();
            } else if let Ok(cfg) =
                serde_json::from_value::<SessionConfig>(caller.meta.config.clone())
            {
                provider_id = cfg.provider_id;
                if model.is_none() {
                    model = Some(cfg.model);
                }
            }
        }

        let message = optional_nonempty_str(&args, "message");
        let has_message = message.is_some();
        let next_depth = scope.spawn_depth.saturating_add(1);
        let mut req = CreateSessionRequest {
            title: optional_nonempty_str(&args, "title"),
            project_id,
            preset_id,
            provider_id,
            model,
            acp_agent_id,
            workspace_root,
            message,
            spawn_depth: next_depth,
            ..CreateSessionRequest::default()
        };
        if let Some(binding) = inherited {
            crate::external_agent::defaults::inherit(m.registry(), &mut req, binding).await;
        }
        // An external agent's model is one of its config options.
        if let (Some(agent_id), Some(model)) = (req.acp_agent_id.clone(), req.model.take()) {
            let rec = m
                .registry()
                .acp_agents
                .get_acp_agent(&agent_id)
                .await
                .map_err(|e| ToolError::Failed(e.to_string()))?;
            let probed = crate::external_agent::runtime::probed_config(rec.probe.as_ref())
                .unwrap_or_default();
            // An agent that was never probed: the usual id, checked when it connects.
            let model_id = match crate::external_agent::defaults::model_option_id(&rec, &probed) {
                Some(id) => id,
                None if probed.is_empty() => "model".into(),
                None => {
                    return Err(ToolError::Failed(format!(
                        "agent `{}` has no model option: leave `model` out",
                        rec.name
                    )));
                }
            };
            req.acp_config
                .get_or_insert_default()
                .insert(model_id, Value::String(model));
        }

        let session_id = m
            .create(req)
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;

        let payload = json!({
            "session_id": session_id,
            "status": if has_message { "running" } else { "idle" },
            "spawn_depth": next_depth,
        });
        serde_json::to_string(&payload)
            .map(ToolOutput::ok)
            .map_err(|e| ToolError::Failed(e.to_string()))
    }
}

// ----- send_message --------------------------------------------------------------------------

pub struct SendMessageTool {
    pub scope: Option<SessionControlScope>,
}

impl Tool for SendMessageTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::new(
            SEND_MESSAGE,
            "Send a message to an existing Oort session (`steer` queues/steers the active turn \
             or starts a new one; `interrupt` interrupts the current turn first). Cannot target \
             the caller's own session.",
            json!({
                "type": "object",
                "properties": {
                    "session_id": {
                        "type": "string",
                        "description": "Target session ID."
                    },
                    "message": {
                        "type": "string",
                        "description": "Message text to send to the target session."
                    },
                    "mode": {
                        "type": "string",
                        "enum": ["steer", "interrupt"],
                        "description": "Delivery mode: `steer` (default) or `interrupt`."
                    }
                },
                "required": ["session_id", "message"]
            }),
        )
    }

    fn is_read_only(&self) -> bool {
        false
    }
}

#[async_trait]
impl LocalTool for SendMessageTool {
    async fn run(&self, args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let scope = require_scope(&self.scope)?;
        scope.check_control()?;
        let session_id = require_nonempty_str(&args, "session_id")?;
        let text = require_nonempty_str(&args, "message")?.to_string();
        let mode = optional_nonempty_str(&args, "mode").unwrap_or_else(|| "steer".into());
        if !matches!(mode.as_str(), "steer" | "interrupt") {
            return Err(ToolError::InvalidArguments(format!(
                "invalid `mode` `{mode}`; expected `steer` or `interrupt`"
            )));
        }
        scope.check_not_self(session_id, SEND_MESSAGE)?;

        let m = scope.upgrade()?;
        let stored = m
            .store()
            .load_state(session_id)
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;
        scope.check_target(&stored.meta)?;

        let req = if mode == "interrupt" {
            InputRequest::Interrupt {
                text,
                attachment_ids: vec![],
                invoked_skills: vec![],
                mentioned_files: vec![],
            }
        } else {
            InputRequest::Steer {
                text,
                attachment_ids: vec![],
                invoked_skills: vec![],
                mentioned_files: vec![],
            }
        };
        m.input(session_id, req)
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;

        let payload = json!({
            "session_id": session_id,
            "mode": mode,
            "accepted": true,
        });
        serde_json::to_string(&payload)
            .map(ToolOutput::ok)
            .map_err(|e| ToolError::Failed(e.to_string()))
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
        scope.check_control()?;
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

/// Builds a [`LocalToolExecutor`] with the authorized session-control tools.
///
/// `include_read_messages` should be `true` for the MCP bridge (which does not otherwise register
/// `read_session_messages`) and `false` for native sessions (which already register it via
/// `session_tools::executor`).
pub fn executor(
    scope: Option<SessionControlScope>,
    allow_control: bool,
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
    if allow_control {
        ex = ex
            .with_tool(Arc::new(CreateSessionTool {
                scope: scope.clone(),
            }))
            .with_tool(Arc::new(SendMessageTool {
                scope: scope.clone(),
            }))
            .with_tool(Arc::new(StopSessionTool { scope }));
    }
    ex
}

/// All session-control tool names in canonical `tools/list` order.
pub const READ_TOOLS: [&str; 3] = [LIST_SESSIONS, READ_SESSION_MESSAGES, WAIT_SESSION];
pub const CONTROL_TOOLS: [&str; 3] = [CREATE_SESSION, SEND_MESSAGE, STOP_SESSION];
