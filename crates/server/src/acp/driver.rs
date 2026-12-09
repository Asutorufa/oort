//! Backend-agnostic external-agent driver contract (#176, Phase 1).
//!
//! Isolates Oort's session orchestration (`Runner`, turn loop, usage booking, live state) from
//! wire-level agent protocols so ACP (`AcpDriverSession`) and future direct protocol backends
//! (such as `codex app-server`) can share the same orchestration layer.
//!
//! Includes first-class optional Goal modeling (`GoalCapability`, `GoalSnapshot`, `GoalAction`)
//! even though standard ACP agents do not currently expose goals, so `codex app-server` and
//! future ACP goal extensions (e.g. `codex-acp` PR #583) plug into the same session state and
//! control contract without reshaping the runner later.

use async_trait::async_trait;
use oort_acp::protocol::{
    AudioContent, BlobResourceContents, ContentBlock, EmbeddedResource, EmbeddedResourceResource,
    ImageContent, InitializeResponse, PromptCapabilities, StopReason, TextResourceContents, Usage,
    text_block,
};
use oort_acp::{AcpClient, AcpError, SteerOutcome};
use oort_storage::pricing::TokenCounts;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;

use crate::acp::usage;

/// Prompt media capabilities supported by an external agent session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalPromptCapabilities {
    pub image: bool,
    pub embedded_context: bool,
    pub audio: bool,
}

impl From<&PromptCapabilities> for ExternalPromptCapabilities {
    fn from(caps: &PromptCapabilities) -> Self {
        Self {
            image: caps.image,
            embedded_context: caps.embedded_context,
            audio: caps.audio,
        }
    }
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

impl ExternalCapabilities {
    pub fn from_acp_init(init: &InitializeResponse) -> Self {
        let caps = &init.agent_capabilities;
        Self {
            steering: oort_acp::steering_supported(init),
            load_session: caps.load_session,
            fork_session: caps.session_capabilities.fork.is_some(),
            close_session: caps.session_capabilities.close.is_some(),
            prompt: ExternalPromptCapabilities::from(&caps.prompt_capabilities),
            goal: GoalCapability::from_meta(caps.meta.as_ref()),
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

    pub fn into_acp_content_block(self) -> ContentBlock {
        match self {
            Self::Text(text) => text_block(text),
            Self::Image {
                data_base64,
                mime_type,
            } => ContentBlock::Image(ImageContent::new(data_base64, mime_type)),
            Self::Audio {
                data_base64,
                mime_type,
            } => ContentBlock::Audio(AudioContent::new(data_base64, mime_type)),
            Self::TextResource {
                uri,
                mime_type,
                text,
            } => {
                let mut res = TextResourceContents::new(text, uri);
                if let Some(m) = mime_type {
                    res = res.mime_type(m);
                }
                ContentBlock::Resource(EmbeddedResource::new(
                    EmbeddedResourceResource::TextResourceContents(res),
                ))
            }
            Self::BlobResource {
                uri,
                mime_type,
                data_base64,
            } => {
                let mut res = BlobResourceContents::new(data_base64, uri);
                if let Some(m) = mime_type {
                    res = res.mime_type(m);
                }
                ContentBlock::Resource(EmbeddedResource::new(
                    EmbeddedResourceResource::BlobResourceContents(res),
                ))
            }
        }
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
            _ => None,
        }
    }
}

impl From<StopReason> for ExternalStopReason {
    fn from(reason: StopReason) -> Self {
        match reason {
            StopReason::EndTurn => Self::EndTurn,
            StopReason::Cancelled => Self::Cancelled,
            StopReason::MaxTokens => Self::MaxTokens,
            StopReason::MaxTurnRequests => Self::MaxTurnRequests,
            StopReason::Refusal => Self::Refusal,
            other => Self::Other(format!("{other:?}")),
        }
    }
}

/// Normalized end-of-turn token and cost consumption reported by an external backend.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ExternalTurnUsage {
    pub tokens: TokenCounts,
    pub reported_cost_usd: Option<f64>,
}

impl ExternalTurnUsage {
    pub fn from_acp_usage(u: &Usage) -> Self {
        Self {
            tokens: usage::turn_tokens(u),
            reported_cost_usd: None,
        }
    }
}

/// Result of a completed external-agent turn.
#[derive(Debug, Clone)]
pub struct ExternalTurnOutcome {
    pub stop_reason: ExternalStopReason,
    pub usage: Option<ExternalTurnUsage>,
}

impl ExternalTurnOutcome {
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

impl From<SteerOutcome> for ExternalSteerOutcome {
    fn from(outcome: SteerOutcome) -> Self {
        match outcome {
            SteerOutcome::Injected => Self::Injected,
            SteerOutcome::StartedNewTurn => Self::StartedNewTurn,
            SteerOutcome::PromptRequired => Self::PromptRequired,
            SteerOutcome::Failed => Self::Failed,
        }
    }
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

impl From<AcpError> for ExternalDriverError {
    fn from(err: AcpError) -> Self {
        match err {
            AcpError::Closed => Self::Closed,
            AcpError::Transport(msg) => Self::Transport(msg),
            other => Self::Backend(other.to_string()),
        }
    }
}

/// Backend-agnostic live session interface consumed by Oort's external-agent runner.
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
}

/// ACP implementation of [`ExternalSession`], wrapping [`oort_acp::AcpClient`].
pub struct AcpDriverSession {
    agent_id: String,
    agent_name: String,
    remote_session_id: String,
    client: AcpClient,
    capabilities: ExternalCapabilities,
}

impl AcpDriverSession {
    pub fn new(
        agent_id: String,
        agent_name: String,
        remote_session_id: String,
        client: AcpClient,
        init: &InitializeResponse,
    ) -> Self {
        Self {
            agent_id,
            agent_name,
            remote_session_id,
            client,
            capabilities: ExternalCapabilities::from_acp_init(init),
        }
    }
}

#[async_trait]
impl ExternalSession for AcpDriverSession {
    fn backend_kind(&self) -> &'static str {
        "acp"
    }

    fn agent_id(&self) -> &str {
        &self.agent_id
    }

    fn agent_name(&self) -> &str {
        &self.agent_name
    }

    fn remote_session_id(&self) -> &str {
        &self.remote_session_id
    }

    fn capabilities(&self) -> ExternalCapabilities {
        self.capabilities.clone()
    }

    fn is_closed(&self) -> bool {
        self.client.is_closed()
    }

    fn closed_token(&self) -> CancellationToken {
        self.client.closed()
    }

    async fn prompt(
        &self,
        blocks: Vec<ExternalInputBlock>,
    ) -> Result<ExternalTurnOutcome, ExternalDriverError> {
        let acp_blocks = blocks
            .into_iter()
            .map(ExternalInputBlock::into_acp_content_block)
            .collect();
        let resp = self
            .client
            .prompt(&self.remote_session_id, acp_blocks)
            .await?;
        Ok(ExternalTurnOutcome {
            stop_reason: resp.stop_reason.into(),
            usage: resp.usage.as_ref().map(ExternalTurnUsage::from_acp_usage),
        })
    }

    async fn steer(
        &self,
        blocks: Vec<ExternalInputBlock>,
    ) -> Result<ExternalSteerOutcome, ExternalDriverError> {
        let acp_blocks = blocks
            .into_iter()
            .map(ExternalInputBlock::into_acp_content_block)
            .collect();
        let outcome = self
            .client
            .steer(&self.remote_session_id, acp_blocks)
            .await?;
        Ok(outcome.into())
    }

    async fn cancel(&self) -> Result<(), ExternalDriverError> {
        self.client.cancel(&self.remote_session_id).await?;
        Ok(())
    }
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

    #[test]
    fn converts_input_blocks_to_acp_content_blocks() {
        let blocks = vec![
            ExternalInputBlock::text("hello"),
            ExternalInputBlock::Image {
                data_base64: "AAAA".into(),
                mime_type: "image/png".into(),
            },
            ExternalInputBlock::Audio {
                data_base64: "BBBB".into(),
                mime_type: "audio/wav".into(),
            },
            ExternalInputBlock::TextResource {
                uri: "file:///a.rs".into(),
                mime_type: Some("text/plain".into()),
                text: "fn main() {}".into(),
            },
            ExternalInputBlock::BlobResource {
                uri: "file:///b.bin".into(),
                mime_type: Some("application/octet-stream".into()),
                data_base64: "CCCC".into(),
            },
        ];
        let acp: Vec<ContentBlock> = blocks
            .into_iter()
            .map(ExternalInputBlock::into_acp_content_block)
            .collect();
        assert_eq!(acp.len(), 5);
        assert!(matches!(acp[0], ContentBlock::Text(_)));
        assert!(matches!(acp[1], ContentBlock::Image(_)));
        assert!(matches!(acp[2], ContentBlock::Audio(_)));
        assert!(matches!(acp[3], ContentBlock::Resource(_)));
        assert!(matches!(acp[4], ContentBlock::Resource(_)));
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
