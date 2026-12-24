//! Backend-agnostic external-agent driver contract (#176).
//!
//! Isolates Oort's session orchestration (`Runner`, turn loop, usage booking, live state) from
//! wire-level agent protocols so ACP (`crate::acp::driver::AcpDriverSession`) and future direct
//! protocol backends (such as `codex app-server`) share the exact same orchestration layer.
//!
//! Includes first-class optional Goal modeling (`GoalCapability`, `GoalSnapshot`, `GoalAction`)
//! even though standard ACP agents do not currently expose goals, so `codex app-server` and
//! future ACP goal extensions (e.g. `codex-acp` PR #583) plug into the same session state and
//! control contract without reshaping the runner later.

use async_trait::async_trait;
use oort_storage::pricing::TokenCounts;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;

/// Prompt media capabilities supported by an external agent session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalPromptCapabilities {
    pub image: bool,
    pub embedded_context: bool,
    pub audio: bool,
}

/// Supported control actions for an external agent's session goal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalActionKind {
    Set,
    Pause,
    Resume,
    Clear,
}

/// Goal management capability advertised by an external agent backend.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoalCapability {
    #[serde(default = "default_goal_version")]
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control_method: Option<String>,
    #[serde(default)]
    pub actions: Vec<GoalActionKind>,
}

fn default_goal_version() -> u32 {
    1
}

impl GoalCapability {
    pub fn supports(&self, action: GoalActionKind) -> bool {
        self.actions.contains(&action)
    }

    /// Parses an optional `_meta.goal` capability descriptor (matching the `codex-acp` PR #583
    /// shape `{ "version": 1, "controlMethod": "_session/goal", "actions": [...] }`).
    pub fn from_meta(meta: Option<&Map<String, Value>>) -> Option<Self> {
        let raw = meta?.get("goal")?.as_object()?;
        let version = raw
            .get("version")
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
            .unwrap_or(1);
        let control_method = raw
            .get("controlMethod")
            .or_else(|| raw.get("control_method"))
            .and_then(Value::as_str)
            .map(ToString::to_string);
        let actions = raw
            .get("actions")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|v| serde_json::from_value::<GoalActionKind>(v.clone()).ok())
                    .collect()
            })
            .unwrap_or_default();
        Some(Self {
            version,
            control_method,
            actions,
        })
    }
}

/// Lifecycle state of an active external-agent session goal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalStatus {
    Active,
    Paused,
    Completed,
    Cancelled,
    #[serde(other)]
    Other,
}

/// Backend-agnostic snapshot of a session's current goal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GoalSnapshot {
    pub objective: String,
    pub status: GoalStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<Value>,
}

impl GoalSnapshot {
    /// Parses a `_meta.goal` state update payload:
    /// - `None` when `_meta` has no `"goal"` key (unrelated update)
    /// - `Some(None)` when `"goal": null` (active goal cleared)
    /// - `Some(Some(snapshot))` when `"goal"` carries a structured goal object
    pub fn parse_meta_update(meta: Option<&Map<String, Value>>) -> Option<Option<Self>> {
        let value = meta?.get("goal")?;
        if value.is_null() {
            return Some(None);
        }
        let obj = value.as_object()?;
        let objective = obj.get("objective").and_then(Value::as_str)?.to_string();
        let status = obj
            .get("status")
            .and_then(|v| serde_json::from_value::<GoalStatus>(v.clone()).ok())
            .unwrap_or(GoalStatus::Active);
        let progress = obj
            .get("progress")
            .and_then(Value::as_str)
            .map(ToString::to_string);
        let extra = obj.get("meta").cloned();
        Some(Some(Self {
            objective,
            status,
            progress,
            meta: extra,
        }))
    }
}

/// Control request targeting an external agent's session goal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum GoalAction {
    Set { objective: String },
    Pause,
    Resume,
    Clear,
}

impl GoalAction {
    pub fn kind(&self) -> GoalActionKind {
        match self {
            Self::Set { .. } => GoalActionKind::Set,
            Self::Pause => GoalActionKind::Pause,
            Self::Resume => GoalActionKind::Resume,
            Self::Clear => GoalActionKind::Clear,
        }
    }
}

/// Normalized capability set exposed by an external agent session.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalCapabilities {
    pub steering: bool,
    pub load_session: bool,
    pub fork_session: bool,
    pub close_session: bool,
    pub prompt: ExternalPromptCapabilities,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<GoalCapability>,
}

/// One selectable session mode advertised by an external agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalModeInfo {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// Current and available session modes (serialized using the same wire shape as ACP).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalModeState {
    pub current_mode_id: String,
    #[serde(default)]
    pub available_modes: Vec<ExternalModeInfo>,
}

impl ExternalModeState {
    pub fn new(current_mode_id: impl Into<String>, available_modes: Vec<ExternalModeInfo>) -> Self {
        Self {
            current_mode_id: current_mode_id.into(),
            available_modes,
        }
    }
}

/// A value for a session configuration option: a select option's value id, or a boolean.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExternalConfigValue {
    Id(String),
    Bool(bool),
}

impl ExternalConfigValue {
    pub fn id(v: impl Into<String>) -> Self {
        Self::Id(v.into())
    }

    pub fn bool(value: bool) -> Self {
        Self::Bool(value)
    }

    pub fn from_json(v: &Value) -> Option<Self> {
        match v {
            Value::String(s) => Some(Self::Id(s.clone())),
            Value::Bool(b) => Some(Self::Bool(*b)),
            _ => None,
        }
    }

    pub fn to_json(&self) -> Value {
        match self {
            Self::Id(v) => Value::String(v.clone()),
            Self::Bool(b) => Value::Bool(*b),
        }
    }
}

/// One selectable value of a `select` config option, with its optional group name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalConfigChoice {
    pub value: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
}

/// Normalized session configuration option (model, thought level, toggles, …).
///
/// Uses the exact same JSON wire shape as `oort_acp::protocol::ConfigOption` so the web UI and
/// stored agent probes remain 100% compatible.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalConfigOption {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(flatten)]
    pub kind: ExternalConfigKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ExternalConfigKind {
    Select {
        current_value: String,
        options: Vec<ExternalConfigChoice>,
    },
    Boolean {
        current_value: bool,
    },
}

impl ExternalConfigOption {
    pub fn accepts(&self, value: &ExternalConfigValue) -> bool {
        match (&self.kind, value) {
            (ExternalConfigKind::Select { options, .. }, ExternalConfigValue::Id(v)) => {
                options.iter().any(|o| &o.value == v)
            }
            (ExternalConfigKind::Boolean { .. }, ExternalConfigValue::Bool(_)) => true,
            _ => false,
        }
    }

    pub fn current(&self) -> ExternalConfigValue {
        match &self.kind {
            ExternalConfigKind::Select { current_value, .. } => {
                ExternalConfigValue::Id(current_value.clone())
            }
            ExternalConfigKind::Boolean { current_value } => {
                ExternalConfigValue::Bool(*current_value)
            }
        }
    }

    pub fn set_current(&mut self, value: &ExternalConfigValue) {
        match (&mut self.kind, value) {
            (
                ExternalConfigKind::Select {
                    current_value,
                    options,
                },
                ExternalConfigValue::Id(v),
            ) if options.iter().any(|o| &o.value == v) => *current_value = v.clone(),
            (ExternalConfigKind::Boolean { current_value }, ExternalConfigValue::Bool(b)) => {
                *current_value = *b;
            }
            _ => {}
        }
    }
}

/// Backend-agnostic prompt/steering input block built from Oort messages, mentions, and attachments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExternalInputBlock {
    Text(String),
    Image {
        data_base64: String,
        mime_type: String,
    },
    Audio {
        data_base64: String,
        mime_type: String,
    },
    TextResource {
        uri: String,
        mime_type: Option<String>,
        text: String,
    },
    BlobResource {
        uri: String,
        mime_type: Option<String>,
        data_base64: String,
    },
}

impl ExternalInputBlock {
    pub fn text(s: impl Into<String>) -> Self {
        Self::Text(s.into())
    }
}

/// Normalized reason an external-agent turn ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExternalStopReason {
    EndTurn,
    Cancelled,
    MaxTokens,
    MaxTurnRequests,
    Refusal,
    /// The backend reported the turn as failed; carries its error message.
    Failed(String),
    Other(String),
}

impl ExternalStopReason {
    pub fn stop_note(&self) -> Option<String> {
        match self {
            Self::MaxTokens => {
                Some("\n\n_(The agent stopped: output token limit reached.)_".into())
            }
            Self::MaxTurnRequests => {
                Some("\n\n_(The agent stopped: turn request limit reached.)_".into())
            }
            Self::Refusal => Some("\n\n_(The agent refused to continue.)_".into()),
            Self::Failed(msg) => Some(format!("\n\n_(The agent failed: {})_", msg.trim())),
            _ => None,
        }
    }
}

/// Normalized end-of-turn token and cost consumption reported by an external backend.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ExternalTurnUsage {
    pub tokens: TokenCounts,
    pub reported_cost_usd: Option<f64>,
}

/// Result of a completed external-agent turn.
#[derive(Debug, Clone)]
pub struct ExternalTurnOutcome {
    pub stop_reason: ExternalStopReason,
    pub usage: Option<ExternalTurnUsage>,
}

impl ExternalTurnOutcome {
    /// Adds what an earlier turn of the same prompt used.
    pub fn add_usage(&mut self, earlier: Option<ExternalTurnUsage>) {
        let Some(earlier) = earlier else { return };
        let Some(usage) = &mut self.usage else {
            self.usage = Some(earlier);
            return;
        };
        let (sum, more) = (&mut usage.tokens, earlier.tokens);
        sum.input += more.input;
        sum.cached_input += more.cached_input;
        sum.cache_write += more.cache_write;
        sum.output += more.output;
        sum.thinking += more.thinking;
        if let Some(cost) = earlier.reported_cost_usd {
            *usage.reported_cost_usd.get_or_insert(0.0) += cost;
        }
    }

    pub fn new(stop_reason: ExternalStopReason) -> Self {
        Self {
            stop_reason,
            usage: None,
        }
    }
}

/// Result of attempting to steer an in-flight external-agent turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExternalSteerOutcome {
    Injected,
    StartedNewTurn,
    PromptRequired,
    Unsupported,
    Failed,
}

/// Errors returned by an [`ExternalSession`] driver.
#[derive(Debug, thiserror::Error)]
pub enum ExternalDriverError {
    #[error("unsupported operation: {0}")]
    Unsupported(String),
    #[error("agent connection closed")]
    Closed,
    #[error("{0}")]
    Transport(String),
    #[error("{0}")]
    Backend(String),
}

impl ExternalDriverError {
    pub fn is_connection_drop(&self) -> bool {
        matches!(self, Self::Closed | Self::Transport(_))
    }
}

/// Backend-agnostic live session interface consumed by Oort's external-agent runner and runtime.
#[async_trait]
pub trait ExternalSession: Send + Sync {
    /// Short identifier for the protocol driver (`"acp"`, `"codex_app_server"`, …).
    fn backend_kind(&self) -> &'static str;

    /// Oort's configured external agent record id.
    fn agent_id(&self) -> &str;

    /// Human-readable agent name.
    fn agent_name(&self) -> &str;

    /// Remote session / thread identifier assigned by the backend.
    fn remote_session_id(&self) -> &str;

    /// Normalized capabilities advertised by this session.
    fn capabilities(&self) -> ExternalCapabilities;

    /// Raw capability JSON exposed in the UI view.
    fn raw_capabilities(&self) -> Value {
        serde_json::to_value(self.capabilities()).unwrap_or(Value::Null)
    }

    /// Whether the agent is in a turn right now, for backends that report turn boundaries
    /// (`ExternalUpdate::TurnStarted` / `TurnEnded`); `None` for those that do not. The runner
    /// ends an unprompted turn of such a backend only at its boundary, never by guessing from a
    /// quiet period (#185).
    fn turn_active(&self) -> Option<bool> {
        None
    }

    /// Whether the underlying transport/process has already terminated.
    fn is_closed(&self) -> bool;

    /// Cancellation token that fires when the underlying connection closes.
    fn closed_token(&self) -> CancellationToken;

    /// Executes a user turn with normalized input blocks.
    async fn prompt(
        &self,
        blocks: Vec<ExternalInputBlock>,
    ) -> Result<ExternalTurnOutcome, ExternalDriverError>;

    /// Attempts to inject a mid-turn steering message into the active turn.
    async fn steer(
        &self,
        blocks: Vec<ExternalInputBlock>,
    ) -> Result<ExternalSteerOutcome, ExternalDriverError>;

    /// Requests cancellation of the currently active turn.
    async fn cancel(&self) -> Result<(), ExternalDriverError>;

    /// Switches the active session mode.
    async fn set_mode(&self, _mode: &str) -> Result<(), ExternalDriverError> {
        Err(ExternalDriverError::Unsupported(format!(
            "backend `{}` does not support switching session modes",
            self.backend_kind()
        )))
    }

    /// Updates a session configuration option (model, thought level, toggle, …).
    /// Returns the updated option list when the backend answers with it synchronously.
    async fn set_config_option(
        &self,
        _config_id: &str,
        _value: ExternalConfigValue,
    ) -> Result<Vec<ExternalConfigOption>, ExternalDriverError> {
        Err(ExternalDriverError::Unsupported(format!(
            "backend `{}` does not support session config options",
            self.backend_kind()
        )))
    }

    /// Forks the live session at `cwd`, returning the new remote session id.
    async fn fork_session(&self, _cwd: &str) -> Result<String, ExternalDriverError> {
        Err(ExternalDriverError::Unsupported(format!(
            "backend `{}` does not support session forking",
            self.backend_kind()
        )))
    }

    /// Controls the session's active goal (`set`, `pause`, `resume`, `clear`).
    ///
    /// Backends without goal support return [`ExternalDriverError::Unsupported`].
    async fn control_goal(
        &self,
        _action: GoalAction,
    ) -> Result<Option<GoalSnapshot>, ExternalDriverError> {
        Err(ExternalDriverError::Unsupported(format!(
            "backend `{}` does not support session goals",
            self.backend_kind()
        )))
    }

    /// A title for the conversation that opened with `opening`, generated by the agent itself
    /// (best effort, at most once per session; `None` when the backend does not, or already did).
    async fn generate_title(&self, _opening: &str) -> Result<Option<String>, ExternalDriverError> {
        Ok(None)
    }

    /// Names the agent's own conversation (e.g. Codex's thread name), keeping its history in sync.
    async fn set_title(&self, _title: &str) -> Result<(), ExternalDriverError> {
        Ok(())
    }

    /// Closes the live session/transport. When `force` is true, skips graceful close handshakes.
    async fn close(&self, _force: bool) {}
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use serde_json::json;

    use super::*;

    struct MockSession {
        closed: CancellationToken,
        goal: Mutex<Option<GoalSnapshot>>,
        supports_goal: bool,
    }

    impl MockSession {
        fn new(supports_goal: bool) -> Self {
            Self {
                closed: CancellationToken::new(),
                goal: Mutex::new(None),
                supports_goal,
            }
        }
    }

    #[async_trait]
    impl ExternalSession for MockSession {
        fn backend_kind(&self) -> &'static str {
            "mock"
        }

        fn agent_id(&self) -> &str {
            "agent-1"
        }

        fn agent_name(&self) -> &str {
            "Mock Agent"
        }

        fn remote_session_id(&self) -> &str {
            "remote-1"
        }

        fn capabilities(&self) -> ExternalCapabilities {
            ExternalCapabilities {
                steering: true,
                goal: self.supports_goal.then(|| GoalCapability {
                    version: 1,
                    control_method: Some("_session/goal".into()),
                    actions: vec![
                        GoalActionKind::Set,
                        GoalActionKind::Pause,
                        GoalActionKind::Resume,
                        GoalActionKind::Clear,
                    ],
                }),
                ..Default::default()
            }
        }

        fn is_closed(&self) -> bool {
            self.closed.is_cancelled()
        }

        fn closed_token(&self) -> CancellationToken {
            self.closed.clone()
        }

        async fn prompt(
            &self,
            _blocks: Vec<ExternalInputBlock>,
        ) -> Result<ExternalTurnOutcome, ExternalDriverError> {
            Ok(ExternalTurnOutcome::new(ExternalStopReason::EndTurn))
        }

        async fn steer(
            &self,
            _blocks: Vec<ExternalInputBlock>,
        ) -> Result<ExternalSteerOutcome, ExternalDriverError> {
            Ok(ExternalSteerOutcome::Injected)
        }

        async fn cancel(&self) -> Result<(), ExternalDriverError> {
            Ok(())
        }

        async fn control_goal(
            &self,
            action: GoalAction,
        ) -> Result<Option<GoalSnapshot>, ExternalDriverError> {
            if !self.supports_goal {
                return Err(ExternalDriverError::Unsupported("no goal".into()));
            }
            let mut g = self.goal.lock().unwrap();
            match action {
                GoalAction::Set { objective } => {
                    *g = Some(GoalSnapshot {
                        objective,
                        status: GoalStatus::Active,
                        progress: None,
                        meta: None,
                    });
                }
                GoalAction::Pause => {
                    if let Some(cur) = g.as_mut() {
                        cur.status = GoalStatus::Paused;
                    }
                }
                GoalAction::Resume => {
                    if let Some(cur) = g.as_mut() {
                        cur.status = GoalStatus::Active;
                    }
                }
                GoalAction::Clear => {
                    *g = None;
                }
            }
            Ok(g.clone())
        }
    }

    #[test]
    fn parses_goal_capability_from_meta() {
        assert_eq!(GoalCapability::from_meta(None), None);
        let empty = Map::new();
        assert_eq!(GoalCapability::from_meta(Some(&empty)), None);

        let meta: Map<String, Value> = serde_json::from_value(json!({
            "goal": {
                "version": 1,
                "controlMethod": "_session/goal",
                "actions": ["set", "pause", "resume", "clear"]
            }
        }))
        .unwrap();
        let cap = GoalCapability::from_meta(Some(&meta)).expect("goal capability parsed");
        assert_eq!(cap.version, 1);
        assert_eq!(cap.control_method.as_deref(), Some("_session/goal"));
        assert!(cap.supports(GoalActionKind::Set));
        assert!(cap.supports(GoalActionKind::Clear));
    }

    #[test]
    fn parses_goal_snapshot_meta_updates() {
        let unrelated: Map<String, Value> = serde_json::from_value(json!({ "other": 1 })).unwrap();
        assert_eq!(GoalSnapshot::parse_meta_update(Some(&unrelated)), None);

        let cleared: Map<String, Value> = serde_json::from_value(json!({ "goal": null })).unwrap();
        assert_eq!(GoalSnapshot::parse_meta_update(Some(&cleared)), Some(None));

        let active: Map<String, Value> = serde_json::from_value(json!({
            "goal": {
                "objective": "Ship Phase 1 cleanly",
                "status": "paused",
                "progress": "3/4 checks done"
            }
        }))
        .unwrap();
        let snap = GoalSnapshot::parse_meta_update(Some(&active))
            .flatten()
            .expect("goal snapshot parsed");
        assert_eq!(snap.objective, "Ship Phase 1 cleanly");
        assert_eq!(snap.status, GoalStatus::Paused);
        assert_eq!(snap.progress.as_deref(), Some("3/4 checks done"));
    }

    #[tokio::test]
    async fn mock_session_supports_goal_lifecycle_and_default_rejection() {
        let session: Box<dyn ExternalSession> = Box::new(MockSession::new(true));
        let set = session
            .control_goal(GoalAction::Set {
                objective: "Refactor driver".into(),
            })
            .await
            .unwrap()
            .unwrap();
        assert_eq!(set.status, GoalStatus::Active);

        let paused = session
            .control_goal(GoalAction::Pause)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(paused.status, GoalStatus::Paused);

        let resumed = session
            .control_goal(GoalAction::Resume)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(resumed.status, GoalStatus::Active);

        let cleared = session.control_goal(GoalAction::Clear).await.unwrap();
        assert!(cleared.is_none());

        let no_goal: Box<dyn ExternalSession> = Box::new(MockSession::new(false));
        let err = no_goal.control_goal(GoalAction::Pause).await.unwrap_err();
        assert!(matches!(err, ExternalDriverError::Unsupported(_)));
    }
}
