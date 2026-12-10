//! ACP protocol adapter for [`crate::external_agent`] (#176).
//!
//! Wraps [`oort_acp::AcpClient`] as [`AcpDriverSession`] implementing [`ExternalSession`] and
//! translates [`oort_acp::AcpEvent`] streams into backend-agnostic [`ExternalEvent`] streams.

use std::collections::BTreeMap;
use std::time::Duration;

use async_trait::async_trait;
use oort_acp::protocol::{
    AudioContent, BlobResourceContents, ConfigKind, ConfigOption, ConfigValue, ContentBlock,
    CreateTerminalResponse, ElicitationAcceptAction, ElicitationAction, ElicitationContentValue,
    ElicitationMode, EmbeddedResource, EmbeddedResourceResource, ImageContent, InitializeResponse,
    KillTerminalResponse, MaybeUndefined, PermissionOption, PermissionOptionKind, PlanEntryStatus,
    PromptCapabilities, ReadTextFileResponse, ReleaseTerminalResponse, RequestPermissionOutcome,
    SelectedPermissionOutcome, SessionModeState, SessionUpdate, StopReason, TerminalExitStatus,
    TerminalId, TerminalOutputResponse, TextResourceContents, ToolCall, ToolCallContent,
    ToolCallLocation, ToolCallStatus, ToolCallUpdate, ToolKind, Usage, WaitForTerminalExitResponse,
    WriteTextFileResponse, config_view, content_image, content_text, text_block,
};
use oort_acp::{AcpClient, AcpError, AcpEvent, SteerOutcome};
use serde_json::Value;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::external_agent::driver::{
    ExternalCapabilities, ExternalConfigChoice, ExternalConfigKind, ExternalConfigOption,
    ExternalConfigValue, ExternalDriverError, ExternalInputBlock, ExternalModeInfo,
    ExternalModeState, ExternalPromptCapabilities, ExternalSession, ExternalSteerOutcome,
    ExternalStopReason, ExternalTurnOutcome, ExternalTurnUsage, GoalCapability, GoalSnapshot,
};
use crate::external_agent::events::{
    ExternalElicitationAction, ExternalElicitationMode, ExternalElicitationRequest, ExternalEvent,
    ExternalFsReadRequest, ExternalFsWriteRequest, ExternalPermissionKind,
    ExternalPermissionOption, ExternalPermissionOutcome, ExternalPermissionRequest,
    ExternalPlanEntry, ExternalPlanStatus, ExternalSessionInfoUpdate,
    ExternalTerminalCreateRequest, ExternalTerminalExitStatus, ExternalTerminalKillRequest,
    ExternalTerminalOutputRequest, ExternalTerminalReleaseRequest,
    ExternalTerminalWaitForExitRequest, ExternalToolCallUpdate, ExternalToolContent,
    ExternalToolKind, ExternalToolLocation, ExternalToolStatus, ExternalUpdate,
    ExternalUsageUpdate,
};
use crate::external_agent::usage;

pub fn prompt_capabilities_from_acp(caps: &PromptCapabilities) -> ExternalPromptCapabilities {
    ExternalPromptCapabilities {
        image: caps.image,
        embedded_context: caps.embedded_context,
        audio: caps.audio,
    }
}

pub fn capabilities_from_acp_init(init: &InitializeResponse) -> ExternalCapabilities {
    let caps = &init.agent_capabilities;
    ExternalCapabilities {
        steering: oort_acp::steering_supported(init),
        load_session: caps.load_session,
        fork_session: caps.session_capabilities.fork.is_some(),
        close_session: caps.session_capabilities.close.is_some(),
        prompt: prompt_capabilities_from_acp(&caps.prompt_capabilities),
        goal: GoalCapability::from_meta(caps.meta.as_ref()),
    }
}

pub fn mode_state_from_acp(modes: SessionModeState) -> ExternalModeState {
    ExternalModeState {
        current_mode_id: modes.current_mode_id.0.to_string(),
        available_modes: modes
            .available_modes
            .into_iter()
            .map(|m| ExternalModeInfo {
                id: m.id.0.to_string(),
                name: m.name,
                description: m.description,
            })
            .collect(),
    }
}

pub fn config_option_from_acp(opt: ConfigOption) -> ExternalConfigOption {
    ExternalConfigOption {
        id: opt.id,
        name: opt.name,
        description: opt.description,
        category: opt.category,
        kind: match opt.kind {
            ConfigKind::Select {
                current_value,
                options,
            } => ExternalConfigKind::Select {
                current_value,
                options: options
                    .into_iter()
                    .map(|c| ExternalConfigChoice {
                        value: c.value,
                        name: c.name,
                        description: c.description,
                        group: c.group,
                    })
                    .collect(),
            },
            ConfigKind::Boolean { current_value } => ExternalConfigKind::Boolean { current_value },
        },
    }
}

pub fn config_options_from_acp(options: Vec<ConfigOption>) -> Vec<ExternalConfigOption> {
    options.into_iter().map(config_option_from_acp).collect()
}

pub fn config_value_to_acp(value: &ExternalConfigValue) -> ConfigValue {
    match value {
        ExternalConfigValue::Id(v) => ConfigValue::Id(v.clone()),
        ExternalConfigValue::Bool(b) => ConfigValue::Bool(*b),
    }
}

pub fn input_block_to_acp(block: ExternalInputBlock) -> ContentBlock {
    match block {
        ExternalInputBlock::Text(text) => text_block(text),
        ExternalInputBlock::Image {
            data_base64,
            mime_type,
        } => ContentBlock::Image(ImageContent::new(data_base64, mime_type)),
        ExternalInputBlock::Audio {
            data_base64,
            mime_type,
        } => ContentBlock::Audio(AudioContent::new(data_base64, mime_type)),
        ExternalInputBlock::TextResource {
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
        ExternalInputBlock::BlobResource {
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

pub fn stop_reason_from_acp(reason: StopReason) -> ExternalStopReason {
    match reason {
        StopReason::EndTurn => ExternalStopReason::EndTurn,
        StopReason::Cancelled => ExternalStopReason::Cancelled,
        StopReason::MaxTokens => ExternalStopReason::MaxTokens,
        StopReason::MaxTurnRequests => ExternalStopReason::MaxTurnRequests,
        StopReason::Refusal => ExternalStopReason::Refusal,
        other => ExternalStopReason::Other(format!("{other:?}")),
    }
}

pub fn turn_usage_from_acp(u: &Usage) -> ExternalTurnUsage {
    ExternalTurnUsage {
        tokens: usage::normalize_turn_tokens(
            u.total_tokens,
            u.input_tokens,
            u.output_tokens,
            u.cached_read_tokens,
            u.cached_write_tokens,
            u.thought_tokens,
        ),
        reported_cost_usd: None,
    }
}

pub fn steer_outcome_from_acp(outcome: SteerOutcome) -> ExternalSteerOutcome {
    match outcome {
        SteerOutcome::Injected => ExternalSteerOutcome::Injected,
        SteerOutcome::StartedNewTurn => ExternalSteerOutcome::StartedNewTurn,
        SteerOutcome::PromptRequired => ExternalSteerOutcome::PromptRequired,
        SteerOutcome::Failed => ExternalSteerOutcome::Failed,
    }
}

pub fn driver_error_from_acp(err: AcpError) -> ExternalDriverError {
    match err {
        AcpError::Closed => ExternalDriverError::Closed,
        AcpError::Transport(msg) => ExternalDriverError::Transport(msg),
        other => ExternalDriverError::Backend(other.to_string()),
    }
}

fn tool_kind_from_acp(kind: ToolKind) -> ExternalToolKind {
    match kind {
        ToolKind::Read => ExternalToolKind::Read,
        ToolKind::Edit => ExternalToolKind::Edit,
        ToolKind::Delete => ExternalToolKind::Delete,
        ToolKind::Move => ExternalToolKind::Move,
        ToolKind::Search => ExternalToolKind::Search,
        ToolKind::Execute => ExternalToolKind::Execute,
        ToolKind::Think => ExternalToolKind::Think,
        ToolKind::Fetch => ExternalToolKind::Fetch,
        ToolKind::SwitchMode => ExternalToolKind::SwitchMode,
        _ => ExternalToolKind::Other,
    }
}

fn tool_status_from_acp(status: ToolCallStatus) -> ExternalToolStatus {
    match status {
        ToolCallStatus::Pending => ExternalToolStatus::Pending,
        ToolCallStatus::InProgress => ExternalToolStatus::InProgress,
        ToolCallStatus::Completed => ExternalToolStatus::Completed,
        ToolCallStatus::Failed => ExternalToolStatus::Failed,
        _ => ExternalToolStatus::InProgress,
    }
}

fn tool_content_from_acp(items: Vec<ToolCallContent>) -> Vec<ExternalToolContent> {
    items
        .into_iter()
        .filter_map(|item| match item {
            ToolCallContent::Content(x) => {
                if let Some(text) = content_text(&x.content) {
                    Some(ExternalToolContent::Text(text))
                } else {
                    content_image(&x.content).map(|(mime_type, data_base64)| {
                        ExternalToolContent::Image {
                            mime_type,
                            data_base64,
                        }
                    })
                }
            }
            ToolCallContent::Diff(d) => Some(ExternalToolContent::Diff {
                path: d.path,
                old_text: d.old_text,
                new_text: d.new_text,
            }),
            ToolCallContent::Terminal(t) => Some(ExternalToolContent::Terminal {
                terminal_id: t.terminal_id.0.to_string(),
            }),
            _ => None,
        })
        .collect()
}

fn tool_locations_from_acp(locations: Vec<ToolCallLocation>) -> Vec<ExternalToolLocation> {
    locations
        .into_iter()
        .map(|l| ExternalToolLocation {
            path: l.path,
            line: l.line,
        })
        .collect()
}

fn tool_update_from_acp(u: ToolCallUpdate) -> ExternalToolCallUpdate {
    let f = u.fields;
    ExternalToolCallUpdate {
        id: u.tool_call_id.0.to_string(),
        title: f.title,
        name: None,
        kind: f.kind.map(tool_kind_from_acp),
        status: f.status.map(tool_status_from_acp),
        content: f.content.map(tool_content_from_acp),
        locations: f.locations.map(tool_locations_from_acp),
        raw_input: f.raw_input,
        raw_output: f.raw_output,
        meta: u.meta,
    }
}

fn tool_call_from_acp(c: ToolCall) -> ExternalToolCallUpdate {
    let name = c.name.clone();
    let mut u = tool_update_from_acp(ToolCallUpdate::from(c));
    u.name = name;
    u
}

fn permission_option_from_acp(o: &PermissionOption) -> Option<ExternalPermissionOption> {
    let kind = match o.kind {
        PermissionOptionKind::AllowOnce => ExternalPermissionKind::AllowOnce,
        PermissionOptionKind::AllowAlways => ExternalPermissionKind::AllowAlways,
        PermissionOptionKind::RejectOnce => ExternalPermissionKind::RejectOnce,
        PermissionOptionKind::RejectAlways => ExternalPermissionKind::RejectAlways,
        _ => return None,
    };
    Some(ExternalPermissionOption {
        option_id: o.option_id.0.to_string(),
        name: o.name.clone(),
        kind,
    })
}

fn permission_outcome_to_acp(outcome: ExternalPermissionOutcome) -> RequestPermissionOutcome {
    match outcome {
        ExternalPermissionOutcome::Selected(id) => {
            RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(id))
        }
        ExternalPermissionOutcome::Cancelled => RequestPermissionOutcome::Cancelled,
    }
}

fn elicitation_action_to_acp(action: ExternalElicitationAction) -> ElicitationAction {
    match action {
        ExternalElicitationAction::Accept { content } => {
            let map: Option<BTreeMap<String, ElicitationContentValue>> = content.and_then(|c| {
                let converted: BTreeMap<String, ElicitationContentValue> = c
                    .into_iter()
                    .filter_map(|(k, v)| {
                        serde_json::from_value::<ElicitationContentValue>(v)
                            .ok()
                            .map(|ev| (k, ev))
                    })
                    .collect();
                (!converted.is_empty()).then_some(converted)
            });
            ElicitationAction::Accept(ElicitationAcceptAction::new().content(map))
        }
        ExternalElicitationAction::Decline => ElicitationAction::Decline,
        ExternalElicitationAction::Cancel => ElicitationAction::Cancel,
    }
}

fn exit_status_to_acp(st: ExternalTerminalExitStatus) -> TerminalExitStatus {
    let mut out = TerminalExitStatus::new();
    if let Some(code) = st.exit_code {
        out = out.exit_code(code);
    }
    if let Some(sig) = st.signal {
        out = out.signal(sig);
    }
    out
}

/// Translates one ACP `SessionUpdate` into an [`ExternalUpdate`] if it maps to a runner concept.
pub fn translate_acp_update(update: SessionUpdate) -> Option<ExternalUpdate> {
    match update {
        SessionUpdate::AgentThoughtChunk(c) => {
            content_text(&c.content).map(ExternalUpdate::AgentThoughtDelta)
        }
        SessionUpdate::AgentMessageChunk(c) => {
            if let Some(t) = content_text(&c.content) {
                Some(ExternalUpdate::AgentTextDelta(t))
            } else {
                content_image(&c.content).map(|(mime_type, data_base64)| {
                    ExternalUpdate::AgentImage {
                        mime_type,
                        data_base64,
                    }
                })
            }
        }
        SessionUpdate::ToolCall(c) => Some(ExternalUpdate::ToolCall(tool_call_from_acp(c))),
        SessionUpdate::ToolCallUpdate(u) => {
            Some(ExternalUpdate::ToolCallUpdate(tool_update_from_acp(u)))
        }
        SessionUpdate::Plan(p) => {
            let entries = p
                .entries
                .into_iter()
                .map(|e| ExternalPlanEntry {
                    content: e.content,
                    status: match e.status {
                        PlanEntryStatus::Completed => ExternalPlanStatus::Completed,
                        PlanEntryStatus::InProgress => ExternalPlanStatus::InProgress,
                        _ => ExternalPlanStatus::Pending,
                    },
                })
                .collect();
            Some(ExternalUpdate::Plan(entries))
        }
        SessionUpdate::CurrentModeUpdate(m) => {
            Some(ExternalUpdate::CurrentMode(m.current_mode_id.0.to_string()))
        }
        SessionUpdate::AvailableCommandsUpdate(c) => {
            let commands = c
                .available_commands
                .into_iter()
                .filter_map(|cmd| serde_json::to_value(cmd).ok())
                .collect();
            Some(ExternalUpdate::AvailableCommands(commands))
        }
        SessionUpdate::ConfigOptionUpdate(u) => {
            let options = config_options_from_acp(config_view(&u.config_options));
            Some(ExternalUpdate::ConfigOptions(options))
        }
        SessionUpdate::UsageUpdate(u) => {
            let mut raw_json = serde_json::to_value(&u).unwrap_or_default();
            if let Some(o) = raw_json.as_object_mut() {
                o.remove("_meta");
            }
            let cost_usd = u.cost.as_ref().and_then(|c| {
                (c.currency.eq_ignore_ascii_case("USD") && c.amount.is_finite()).then_some(c.amount)
            });
            Some(ExternalUpdate::Usage(ExternalUsageUpdate {
                raw_json,
                cost_usd,
            }))
        }
        SessionUpdate::SessionInfoUpdate(i) => {
            let title = match i.title {
                MaybeUndefined::Value(t) => Some(t),
                _ => None,
            };
            let goal = GoalSnapshot::parse_meta_update(i.meta.as_ref());
            Some(ExternalUpdate::SessionInfo(ExternalSessionInfoUpdate {
                title,
                goal,
            }))
        }
        _ => None,
    }
}

/// Translates one [`AcpEvent`] for `acp_session_id` into an [`ExternalEvent`].
/// Updates belonging to other session ids or unmapped protocol notices return `None`.
pub fn translate_acp_event(event: AcpEvent, acp_session_id: &str) -> Option<ExternalEvent> {
    match event {
        AcpEvent::Update(n) => {
            if *n.session_id.0 != *acp_session_id {
                return None;
            }
            translate_acp_update(n.update).map(ExternalEvent::Update)
        }
        AcpEvent::Permission(p) => {
            let tool_call = tool_update_from_acp(p.request.tool_call.clone());
            let options = p
                .request
                .options
                .iter()
                .filter_map(permission_option_from_acp)
                .collect();
            Some(ExternalEvent::Permission(ExternalPermissionRequest::new(
                tool_call,
                options,
                move |outcome| p.respond(permission_outcome_to_acp(outcome)),
            )))
        }
        AcpEvent::Elicitation(e) => {
            let message = e.request.message.clone();
            let mode = match &e.request.mode {
                ElicitationMode::Form(f) => ExternalElicitationMode::Form {
                    requested_schema: serde_json::to_value(&f.requested_schema).unwrap_or_default(),
                },
                ElicitationMode::Url(u) => ExternalElicitationMode::Url { url: u.url.clone() },
                other => {
                    ExternalElicitationMode::Other(serde_json::to_value(other).unwrap_or_default())
                }
            };
            Some(ExternalEvent::Elicitation(ExternalElicitationRequest::new(
                message,
                mode,
                move |action| e.respond(elicitation_action_to_acp(action)),
            )))
        }
        AcpEvent::ElicitationComplete(_) => Some(ExternalEvent::ElicitationComplete),
        AcpEvent::FsRead(req) => {
            let path = req.request.path.clone();
            let line = req.request.line;
            let limit = req.request.limit;
            Some(ExternalEvent::FsRead(ExternalFsReadRequest::new(
                path,
                line,
                limit,
                move |res| match res {
                    Ok(content) => req.respond(ReadTextFileResponse::new(content)),
                    Err(err) => req.fail(err),
                },
            )))
        }
        AcpEvent::FsWrite(req) => {
            let path = req.request.path.clone();
            let content = req.request.content.clone();
            Some(ExternalEvent::FsWrite(ExternalFsWriteRequest::new(
                path,
                content,
                move |res| match res {
                    Ok(()) => req.respond(WriteTextFileResponse::new()),
                    Err(err) => req.fail(err),
                },
            )))
        }
        AcpEvent::TerminalCreate(req) => {
            let command = req.request.command.clone();
            let args = req.request.args.clone();
            let cwd = req.request.cwd.clone();
            let env = req
                .request
                .env
                .iter()
                .map(|e| (e.name.clone(), e.value.clone()))
                .collect();
            let output_byte_limit = req.request.output_byte_limit;
            Some(ExternalEvent::TerminalCreate(
                ExternalTerminalCreateRequest::new(
                    command,
                    args,
                    cwd,
                    env,
                    output_byte_limit,
                    move |res| match res {
                        Ok(term_id) => {
                            req.respond(CreateTerminalResponse::new(TerminalId::new(term_id)))
                        }
                        Err(err) => req.fail(err),
                    },
                ),
            ))
        }
        AcpEvent::TerminalOutput(req) => {
            let terminal_id = req.request.terminal_id.0.to_string();
            Some(ExternalEvent::TerminalOutput(
                ExternalTerminalOutputRequest::new(terminal_id, move |res| match res {
                    Ok(out) => {
                        let mut resp = TerminalOutputResponse::new(out.output, out.truncated);
                        if let Some(st) = out.exit_status {
                            resp = resp.exit_status(exit_status_to_acp(st));
                        }
                        req.respond(resp);
                    }
                    Err(err) => req.fail(err),
                }),
            ))
        }
        AcpEvent::TerminalWaitForExit(req) => {
            let terminal_id = req.request.terminal_id.0.to_string();
            Some(ExternalEvent::TerminalWaitForExit(
                ExternalTerminalWaitForExitRequest::new(terminal_id, move |res| match res {
                    Ok(st) => req.respond(WaitForTerminalExitResponse::new(exit_status_to_acp(st))),
                    Err(err) => req.fail(err),
                }),
            ))
        }
        AcpEvent::TerminalKill(req) => {
            let terminal_id = req.request.terminal_id.0.to_string();
            Some(ExternalEvent::TerminalKill(
                ExternalTerminalKillRequest::new(terminal_id, move |res| match res {
                    Ok(()) => req.respond(KillTerminalResponse::new()),
                    Err(err) => req.fail(err),
                }),
            ))
        }
        AcpEvent::TerminalRelease(req) => {
            let terminal_id = req.request.terminal_id.0.to_string();
            Some(ExternalEvent::TerminalRelease(
                ExternalTerminalReleaseRequest::new(terminal_id, move |res| match res {
                    Ok(()) => req.respond(ReleaseTerminalResponse::new()),
                    Err(err) => req.fail(err),
                }),
            ))
        }
    }
}

/// Spawns a lightweight forwarding task that translates an ACP event stream into an
/// [`ExternalEvent`] stream for `acp_session_id`.
pub fn bridge_acp_events(
    mut rx: mpsc::Receiver<AcpEvent>,
    acp_session_id: String,
) -> mpsc::Receiver<ExternalEvent> {
    let (tx, out_rx) = mpsc::channel(256);
    tokio::spawn(async move {
        while let Some(ev) = rx.recv().await {
            if let Some(ext) = translate_acp_event(ev, &acp_session_id)
                && tx.send(ext).await.is_err()
            {
                break;
            }
        }
    });
    out_rx
}

/// ACP implementation of [`ExternalSession`], wrapping [`oort_acp::AcpClient`].
pub struct AcpDriverSession {
    agent_id: String,
    agent_name: String,
    remote_session_id: String,
    client: AcpClient,
    capabilities: ExternalCapabilities,
    raw_capabilities: Value,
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
            capabilities: capabilities_from_acp_init(init),
            raw_capabilities: serde_json::to_value(&init.agent_capabilities).unwrap_or(Value::Null),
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

    fn raw_capabilities(&self) -> Value {
        self.raw_capabilities.clone()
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
        let acp_blocks = blocks.into_iter().map(input_block_to_acp).collect();
        let resp = self
            .client
            .prompt(&self.remote_session_id, acp_blocks)
            .await
            .map_err(driver_error_from_acp)?;
        Ok(ExternalTurnOutcome {
            stop_reason: stop_reason_from_acp(resp.stop_reason),
            usage: resp.usage.as_ref().map(turn_usage_from_acp),
        })
    }

    async fn steer(
        &self,
        blocks: Vec<ExternalInputBlock>,
    ) -> Result<ExternalSteerOutcome, ExternalDriverError> {
        let acp_blocks = blocks.into_iter().map(input_block_to_acp).collect();
        let outcome = self
            .client
            .steer(&self.remote_session_id, acp_blocks)
            .await
            .map_err(driver_error_from_acp)?;
        Ok(steer_outcome_from_acp(outcome))
    }

    async fn cancel(&self) -> Result<(), ExternalDriverError> {
        self.client
            .cancel(&self.remote_session_id)
            .await
            .map_err(driver_error_from_acp)?;
        Ok(())
    }

    async fn set_mode(&self, mode: &str) -> Result<(), ExternalDriverError> {
        self.client
            .set_mode(&self.remote_session_id, mode)
            .await
            .map_err(driver_error_from_acp)
    }

    async fn set_config_option(
        &self,
        config_id: &str,
        value: ExternalConfigValue,
    ) -> Result<Vec<ExternalConfigOption>, ExternalDriverError> {
        let updated = self
            .client
            .set_config_option(
                &self.remote_session_id,
                config_id,
                config_value_to_acp(&value),
            )
            .await
            .map_err(driver_error_from_acp)?;
        Ok(config_options_from_acp(updated))
    }

    async fn fork_session(&self, cwd: &str) -> Result<String, ExternalDriverError> {
        let forked = self
            .client
            .fork_session(&self.remote_session_id, cwd, vec![])
            .await
            .map_err(driver_error_from_acp)?;
        Ok(forked.session_id.0.to_string())
    }

    async fn close(&self, force: bool) {
        if !force
            && !self.client.is_closed()
            && self.capabilities.close_session
            && let Err(e) = self
                .client
                .close_session(&self.remote_session_id, Duration::from_secs(3))
                .await
        {
            tracing::debug!(error = %e, "session/close failed");
        }
        self.client.shutdown().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let acp: Vec<ContentBlock> = blocks.into_iter().map(input_block_to_acp).collect();
        assert_eq!(acp.len(), 5);
        assert!(matches!(acp[0], ContentBlock::Text(_)));
        assert!(matches!(acp[1], ContentBlock::Image(_)));
        assert!(matches!(acp[2], ContentBlock::Audio(_)));
        assert!(matches!(acp[3], ContentBlock::Resource(_)));
        assert!(matches!(acp[4], ContentBlock::Resource(_)));
    }
}
