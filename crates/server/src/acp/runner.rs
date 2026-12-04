//! `AcpSessionRunner`: drives one Oort session with an external ACP agent, speaking the same
//! `LoopInput` / `AgentEvent` contract as the native loop.
//!
//! ```text
//!  LoopInput::Steer ──► session/prompt ──► session/update ─┬─► AgentEvent (hub → SSE)
//!  LoopInput::Interrupt / stop ──► session/cancel          └─► SQLite messages (append-only)
//!  session/request_permission ◄──► LoopInput::Approval (approval card, needs_approval)
//! ```
//!
//! # Step segmentation
//! The history keeps the native shape, so transcripts render, page, search and export the same:
//! - a `tool_call` commits an assistant message (the thinking and text so far + the call) and
//!   the phase becomes `ToolsPending` (a stored session is never half-written);
//! - its terminal `tool_call_update` commits a `tool` message with the result;
//! - text that arrives after that starts a new assistant step (`<seq>:text` block ids);
//! - at the end of the turn, open calls get a synthetic "interrupted" result and the remaining
//!   text is committed.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine;
use oort_acp::protocol::{
    ContentBlock, EmbeddedResource, EmbeddedResourceResource, ImageContent, PermissionChoice,
    PermissionOption, PlanEntryStatus, PromptResponse, RequestPermissionOutcome, SessionUpdate,
    StopReason, TextResourceContents, ToolCall as AcpCall, ToolCallContent, ToolCallStatus,
    ToolCallUpdate, content_text, option_named, pick_option, text_block, wire_name,
};
use oort_acp::{AcpError, AcpEvent, PermissionRequest};
use oort_agent::{
    AgentEvent, AgentState, ApprovalDecision, ApprovalPolicyKind, InterruptPoint, Lineage,
    LoopInput, Phase, PhaseKind, PlanStatus, PlanStep, SessionJournal, SessionStore, TitleSource,
    ToolDecision,
};
use oort_llm::{ContentPart, DocumentSource, ImageSource, Message, Role, ToolCall, ToolResult};
use oort_storage::acp::PermissionPolicy;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::runtime::{AcpRuntime, LiveConn};
use crate::approval::ApprovalHandle;
use crate::hub::Hub;
use crate::registry::Registry;
use crate::session_tools::{RENDER_CANVAS, RENDER_WIDGET};

/// How long a cancelled turn may take to wind down before Oort stops waiting for it.
const CANCEL_GRACE: Duration = Duration::from_secs(15);
/// The runner exits after this long without input (the connection has its own TTL).
const RUNNER_IDLE: Duration = Duration::from_secs(15 * 60);
/// Largest tool result kept in the history.
const MAX_RESULT_CHARS: usize = 200_000;

pub struct Runner {
    pub session_id: String,
    pub store: Arc<dyn SessionStore>,
    pub registry: Arc<Registry>,
    pub runtime: Arc<AcpRuntime>,
    pub events: mpsc::Sender<AgentEvent>,
    pub cancel: CancellationToken,
    pub approval: Arc<ApprovalHandle>,
    pub hub: Arc<Hub>,
    pub lineage: Lineage,
    pub title_source: TitleSource,
}

/// Why [`Runner::run`] stopped with an error.
pub type RunError = String;

impl Runner {
    async fn emit(&self, event: AgentEvent) {
        let _ = self.events.send(event).await;
    }

    async fn commit(
        &self,
        journal: &mut SessionJournal,
        state: &AgentState,
    ) -> Result<(), RunError> {
        if let Some(delta) = journal.delta(state) {
            self.store
                .commit_step(&self.session_id, &delta)
                .await
                .map_err(|e| e.to_string())?;
            journal.mark_committed(state);
        }
        Ok(())
    }

    pub async fn run(
        self,
        mut state: AgentState,
        mut inbox: mpsc::Receiver<LoopInput>,
    ) -> Result<(), RunError> {
        let mut journal = SessionJournal::new(&state);
        self.recover(&mut state, &mut journal).await?;
        loop {
            if self.cancel.is_cancelled() {
                return Ok(());
            }
            if needs_turn(&state) {
                self.turn(&mut state, &mut journal, &mut inbox).await?;
                continue;
            }
            if let Some(m) = state.pending_steers.pop_front() {
                state.append_external(m);
                state.phase = Phase::Ready;
                self.commit(&mut journal, &state).await?;
                self.emit(AgentEvent::SteerApplied { count: 1 }).await;
                continue;
            }
            if state.phase != Phase::Idle {
                state.phase = Phase::Idle;
                self.commit(&mut journal, &state).await?;
            }
            tokio::select! {
                biased;
                _ = self.cancel.cancelled() => return Ok(()),
                input = inbox.recv() => match input {
                    None | Some(LoopInput::Shutdown) => return Ok(()),
                    Some(LoopInput::Steer(m) | LoopInput::Interrupt(m)) => {
                        state.append_external(m);
                        state.phase = Phase::Ready;
                        self.commit(&mut journal, &state).await?;
                    }
                    Some(LoopInput::Compact) => self.emit(AgentEvent::CompactionSkipped).await,
                    Some(LoopInput::Approval { .. }) => {}
                },
                _ = tokio::time::sleep(RUNNER_IDLE) => return Ok(()),
            }
        }
    }

    /// A session stored mid-turn (the server stopped, the agent died): open calls are closed
    /// with an "interrupted" result. A pending permission request is gone with its connection.
    async fn recover(
        &self,
        state: &mut AgentState,
        journal: &mut SessionJournal,
    ) -> Result<(), RunError> {
        let calls = match &state.phase {
            Phase::ToolsPending { calls } | Phase::AwaitingApproval { calls, .. } => calls.clone(),
            _ => return Ok(()),
        };
        for c in &calls {
            state.append_external(Message::new(
                Role::Tool,
                vec![ContentPart::ToolResult(ToolResult::error(
                    &c.id,
                    Some(&c.name),
                    oort_agent::INTERRUPTED_TOOL_RESULT,
                ))],
            ));
        }
        state.phase = Phase::Idle;
        self.commit(journal, state).await
    }

    async fn turn(
        &self,
        state: &mut AgentState,
        journal: &mut SessionJournal,
        inbox: &mut mpsc::Receiver<LoopInput>,
    ) -> Result<(), RunError> {
        let messages = state.messages();
        let start = messages
            .iter()
            .rposition(|m| m.role != Role::User)
            .map_or(0, |i| i + 1);
        let earlier = messages[..start].to_vec();
        let prompt_msgs = messages[start..].to_vec();
        let binding = self
            .registry
            .acp_agents
            .acp_binding(&self.session_id)
            .await
            .map_err(|e| e.to_string())?;
        state.turn += 1;
        let turn = state.turn;
        self.emit(AgentEvent::TurnStarted { turn }).await;
        self.emit(AgentEvent::PhaseChanged {
            phase: PhaseKind::Ready,
        })
        .await;
        let cwd = crate::registry::effective_workspace_root(&self.lineage);
        let opened = match self
            .runtime
            .connect(
                &self.registry,
                &self.session_id,
                &binding,
                cwd,
                !earlier.is_empty(),
            )
            .await
        {
            Ok(o) => o,
            // Nothing was said yet: the phase stays `Ready`, so a retry sends the prompt again.
            Err(e) => return Err(e.to_string()),
        };
        let conn = opened.conn;
        self.publish_state(&conn).await;
        let agent = self
            .registry
            .acp_agents
            .get_acp_agent(&conn.agent_id)
            .await
            .map_err(|e| e.to_string())?;
        let mut blocks = Vec::new();
        if opened.needs_handoff {
            blocks.push(text_block(handoff(&earlier)));
        }
        let image_ok = conn.init.agent_capabilities.prompt_capabilities.image;
        for m in &prompt_msgs {
            blocks.extend(self.to_blocks(m, image_ok).await);
        }
        if blocks.is_empty() {
            blocks.push(text_block(""));
        }

        let mut tb = TurnState::new(turn);
        let client = conn.client.clone();
        let sid = conn.acp_session_id.clone();
        let prompt = client.prompt(&sid, blocks);
        tokio::pin!(prompt);
        let mut events = conn.events.lock().await;
        let mut pending: Option<(String, PermissionRequest)> = None;
        let mut cancel_at: Option<Instant> = None;
        let mut interrupted = false;
        let closed = client.closed();

        let result: Result<PromptResponse, AcpError> = loop {
            let deadline = cancel_at.map(|t| tokio::time::Instant::from_std(t + CANCEL_GRACE));
            tokio::select! {
                r = &mut prompt => break r,
                ev = events.recv() => match ev {
                    None => break Err(AcpError::Closed),
                    Some(AcpEvent::Update(n)) => {
                        if *n.session_id.0 == *sid {
                            self.apply(&conn, n.update, state, journal, &mut tb).await?;
                        }
                    }
                    Some(AcpEvent::Permission(p)) => {
                        if cancel_at.is_some() || pending.is_some() {
                            p.respond(RequestPermissionOutcome::Cancelled);
                            continue;
                        }
                        let kind = p.request.tool_call.fields.kind.as_ref().map(wire_name);
                        let display_only = is_display_only(&call_name(&tb.view(&p.request.tool_call)));
                        let choice = if display_only && self.approval.get() != ApprovalPolicyKind::AlwaysAsk {
                            // Oort's own widgets and canvases only draw in this chat.
                            Some(PermissionChoice::AllowOnce)
                        } else {
                            auto_choice(agent.options.permission_policy, self.approval.get(), kind.as_deref())
                        };
                        match choice {
                            Some(choice) => {
                                let outcome = pick_option(&p.request.options, choice);
                                p.respond(outcome);
                            }
                            None => {
                                let call = tb.ensure_call(self, &p.request.tool_call, state, journal).await?;
                                let shown = tb.view(&p.request.tool_call);
                                self.runtime.set_preview(&self.session_id, &call.id, preview(&shown, &p.request.options));
                                let calls = tb.open.clone();
                                let decisions = calls.iter().map(|c| {
                                    let d = if c.id == call.id {
                                        ToolDecision::NeedHumanApproval { reason: format!("{} asks for permission", conn.agent_name) }
                                    } else {
                                        ToolDecision::Approve
                                    };
                                    (c.id.clone(), d)
                                }).collect();
                                state.phase = Phase::AwaitingApproval { calls, decisions };
                                self.commit(journal, state).await?;
                                self.emit(AgentEvent::ApprovalRequired { calls: vec![call.clone()] }).await;
                                self.emit(AgentEvent::PhaseChanged { phase: PhaseKind::AwaitingApproval }).await;
                                pending = Some((call.id, p));
                            }
                        }
                    }
                },
                input = inbox.recv(), if cancel_at.is_none() => match input {
                    Some(LoopInput::Steer(m)) => {
                        state.pending_steers.push_back(m);
                        self.commit(journal, state).await?;
                    }
                    Some(LoopInput::Interrupt(m)) => {
                        state.pending_steers.push_front(m);
                        self.commit(journal, state).await?;
                        interrupted = true;
                        cancel_at = Some(Instant::now());
                        self.stop(&client, &sid, &mut pending, state, journal, &tb).await?;
                    }
                    Some(LoopInput::Approval { call_id, decision }) => {
                        if pending.as_ref().is_some_and(|(id, _)| *id == call_id) {
                            let (_, p) = pending.take().expect("checked");
                            let outcome = match &decision {
                                ApprovalDecision::Approve => pick_option(&p.request.options, PermissionChoice::AllowOnce),
                                ApprovalDecision::Deny { .. } => pick_option(&p.request.options, PermissionChoice::RejectOnce),
                                ApprovalDecision::Answer { content } => {
                                    match option_named(&p.request.options, content) {
                                        Some(o) => o,
                                        // Unknown answers fail closed: only an explicit allow allows.
                                        None if content.starts_with("allow") => pick_option(&p.request.options, PermissionChoice::AllowOnce),
                                        None => pick_option(&p.request.options, PermissionChoice::RejectOnce),
                                    }
                                }
                            };
                            p.respond(outcome);
                            self.runtime.clear_preview(&self.session_id);
                            state.phase = tb.phase();
                            self.commit(journal, state).await?;
                            self.emit(AgentEvent::PhaseChanged { phase: phase_kind(&state.phase) }).await;
                        }
                    }
                    Some(LoopInput::Compact) => self.emit(AgentEvent::CompactionSkipped).await,
                    Some(LoopInput::Shutdown) | None => {
                        cancel_at = Some(Instant::now());
                        self.stop(&client, &sid, &mut pending, state, journal, &tb).await?;
                    }
                },
                _ = self.cancel.cancelled(), if cancel_at.is_none() => {
                    cancel_at = Some(Instant::now());
                    self.stop(&client, &sid, &mut pending, state, journal, &tb).await?;
                }
                _ = closed.cancelled() => break Err(AcpError::Closed),
                _ = tokio::time::sleep_until(deadline.unwrap_or_else(tokio::time::Instant::now)), if deadline.is_some() => {
                    break Ok(PromptResponse::new(StopReason::Cancelled));
                }
            }
        };
        // Updates sent before the response may still be queued.
        while let Ok(ev) = events.try_recv() {
            match ev {
                AcpEvent::Update(n) if *n.session_id.0 == *sid => {
                    self.apply(&conn, n.update, state, journal, &mut tb).await?;
                }
                AcpEvent::Update(_) => {}
                AcpEvent::Permission(p) => p.respond(RequestPermissionOutcome::Cancelled),
            }
        }
        drop(events);
        if let Some((_, p)) = pending.take() {
            p.respond(RequestPermissionOutcome::Cancelled);
        }
        self.runtime.clear_preview(&self.session_id);
        conn.touch();
        if result.is_err() && client.is_closed() {
            // A dead agent is not reused; the next prompt starts it again.
            self.runtime.evict(&self.session_id).await;
        } else {
            self.runtime.schedule_eviction(self.session_id.clone());
        }
        let stopped = cancel_at.is_some()
            || matches!(&result, Ok(r) if r.stop_reason == StopReason::Cancelled);
        tb.finish(self, state, journal).await?;
        match result {
            Ok(resp) => {
                if let Some(note) = stop_note(&resp.stop_reason) {
                    self.emit(AgentEvent::TextDelta {
                        step_index: turn,
                        block_id: format!("{}:text", state.messages().len()),
                        delta: note.clone(),
                    })
                    .await;
                    tb.text.push_str(&note);
                    tb.flush(self, state, journal, vec![]).await?;
                }
                if stopped {
                    self.emit(AgentEvent::Interrupted {
                        during: InterruptPoint::LlmStream,
                    })
                    .await;
                }
            }
            Err(e) => {
                if tb.committed_any {
                    state.phase = Phase::Idle;
                }
                self.commit(journal, state).await?;
                return Err(format!("ACP agent `{}`: {e}", conn.agent_name));
            }
        }
        state.phase = Phase::Idle;
        self.commit(journal, state).await?;
        let _ = interrupted;
        if !stopped || state.pending_steers.is_empty() {
            self.emit(AgentEvent::PhaseChanged {
                phase: PhaseKind::Idle,
            })
            .await;
            self.emit(AgentEvent::Completed).await;
        }
        self.title(state).await;
        Ok(())
    }

    /// `session/cancel`; a pending permission is answered `cancelled`.
    async fn stop(
        &self,
        client: &oort_acp::AcpClient,
        sid: &str,
        pending: &mut Option<(String, PermissionRequest)>,
        state: &mut AgentState,
        journal: &mut SessionJournal,
        tb: &TurnState,
    ) -> Result<(), RunError> {
        let _ = client.cancel(sid).await;
        if let Some((_, p)) = pending.take() {
            p.respond(RequestPermissionOutcome::Cancelled);
            self.runtime.clear_preview(&self.session_id);
            state.phase = tb.phase();
            self.commit(journal, state).await?;
        }
        Ok(())
    }

    async fn publish_state(&self, conn: &LiveConn) {
        let s = conn.snapshot();
        self.emit(AgentEvent::AcpStateUpdated {
            state: json!({
                "agent_id": conn.agent_id,
                "agent_name": conn.agent_name,
                "acp_session_id": conn.acp_session_id,
                "modes": s.modes,
                "commands": s.commands,
            }),
        })
        .await;
    }

    async fn apply(
        &self,
        conn: &LiveConn,
        update: SessionUpdate,
        state: &mut AgentState,
        journal: &mut SessionJournal,
        tb: &mut TurnState,
    ) -> Result<(), RunError> {
        match update {
            SessionUpdate::AgentThoughtChunk(c) => {
                if let Some(t) = content_text(&c.content) {
                    tb.thought(self, state, &t).await;
                }
            }
            SessionUpdate::AgentMessageChunk(c) => {
                if let Some(t) = content_text(&c.content) {
                    tb.say(self, state, &t).await;
                }
            }
            SessionUpdate::ToolCall(c) => {
                tb.tool_call(self, ToolCallUpdate::from(c), state, journal)
                    .await?
            }
            SessionUpdate::ToolCallUpdate(u) => tb.tool_update(self, u, state, journal).await?,
            SessionUpdate::Plan(p) => {
                let steps: Vec<PlanStep> = p
                    .entries
                    .iter()
                    .enumerate()
                    .map(|(i, e)| PlanStep {
                        id: format!("{}", i + 1),
                        title: e.content.clone(),
                        status: match e.status {
                            PlanEntryStatus::Completed => PlanStatus::Done,
                            PlanEntryStatus::InProgress => PlanStatus::InProgress,
                            _ => PlanStatus::Pending,
                        },
                    })
                    .collect();
                tb.plan = Some(steps.clone());
                self.emit(AgentEvent::PlanUpdated { steps }).await;
            }
            u @ (SessionUpdate::CurrentModeUpdate(_)
            | SessionUpdate::AvailableCommandsUpdate(_)
            | SessionUpdate::ConfigOptionUpdate(_))
                if conn.apply(&u) =>
            {
                if let SessionUpdate::CurrentModeUpdate(m) = &u {
                    let _ = self
                        .registry
                        .acp_agents
                        .set_acp_mode(&self.session_id, Some(&m.current_mode_id.0))
                        .await;
                }
                self.publish_state(conn).await;
            }
            // User echoes, session info, usage, notices, …
            _ => {}
        }
        Ok(())
    }

    /// Oort's user message as ACP prompt content.
    async fn to_blocks(&self, m: &Message, image_ok: bool) -> Vec<ContentBlock> {
        let mut out = Vec::new();
        for part in &m.content {
            match part {
                ContentPart::Text { text, .. } => out.push(text_block(text.clone())),
                ContentPart::Image { source } => {
                    let loaded = match source {
                        ImageSource::Base64 { media_type, data } => {
                            Some((media_type.clone(), data.clone()))
                        }
                        ImageSource::Attachment {
                            attachment_id,
                            media_type,
                            ..
                        } => self.attachment(attachment_id).await.map(|b| {
                            (
                                media_type.clone(),
                                base64::engine::general_purpose::STANDARD.encode(b),
                            )
                        }),
                        ImageSource::Url { url } => {
                            out.push(text_block(format!("[image: {url}]")));
                            None
                        }
                    };
                    match loaded {
                        Some((mime_type, data)) if image_ok => {
                            out.push(ContentBlock::Image(ImageContent::new(data, mime_type)))
                        }
                        Some(_) => out.push(text_block(
                            "[an image was attached, but this agent does not accept images]",
                        )),
                        None => {}
                    }
                }
                ContentPart::Document { source, filename } => {
                    let name = filename.clone().unwrap_or_else(|| "attachment".into());
                    let bytes = match source {
                        DocumentSource::FileId { file_id, .. } => {
                            match file_id.strip_prefix("oort-attachment:") {
                                Some(id) => self.attachment(id).await,
                                None => None,
                            }
                        }
                        DocumentSource::Base64 { data, .. } => {
                            base64::engine::general_purpose::STANDARD.decode(data).ok()
                        }
                        DocumentSource::Url { .. } => None,
                    };
                    match bytes.and_then(|b| String::from_utf8(b).ok()) {
                        Some(text) => out.push(ContentBlock::Resource(EmbeddedResource::new(
                            EmbeddedResourceResource::TextResourceContents(
                                TextResourceContents::new(text, format!("file:///{name}")),
                            ),
                        ))),
                        None => out.push(text_block(format!(
                            "[attachment `{name}` is not text and was not sent]"
                        ))),
                    }
                }
                _ => {}
            }
        }
        out
    }

    async fn attachment(&self, id: &str) -> Option<Vec<u8>> {
        let a = self.registry.attachments.get_attachment(id).await.ok()??;
        self.registry.attachments.read_attachment(&a).await.ok()
    }

    /// A readable title from the first message (no LLM call: the agent is not ours to use).
    async fn title(&self, state: &AgentState) {
        if self.title_source != TitleSource::Default {
            return;
        }
        let Some((user, _)) = crate::title::opening(state) else {
            return;
        };
        if let Some(t) = crate::title::fallback(&user)
            && matches!(
                self.store.set_provisional_title(&self.session_id, &t).await,
                Ok(true)
            )
        {
            crate::title::publish(&self.hub, &self.session_id, &t);
        }
    }
}

fn needs_turn(state: &AgentState) -> bool {
    state.phase == Phase::Ready
        && state
            .messages()
            .last()
            .is_some_and(|m| m.role == Role::User)
}

fn phase_kind(p: &Phase) -> PhaseKind {
    match p {
        Phase::Ready => PhaseKind::Ready,
        Phase::ToolsPending { .. } => PhaseKind::ToolsPending,
        Phase::AwaitingApproval { .. } => PhaseKind::AwaitingApproval,
        Phase::Idle => PhaseKind::Idle,
        Phase::Halted { .. } => PhaseKind::Halted,
    }
}

/// Oort's own display tools (through the internal MCP bridge): they draw in the chat and touch
/// nothing else, so the agent's permission requests for them are allowed without a card unless
/// the session asks for every call.
fn is_display_only(name: &str) -> bool {
    name == RENDER_WIDGET || name == RENDER_CANVAS
}

/// A permission answered without asking, by the agent's policy and the session's.
pub fn auto_choice(
    agent: PermissionPolicy,
    session: ApprovalPolicyKind,
    kind: Option<&str>,
) -> Option<PermissionChoice> {
    if session == ApprovalPolicyKind::AlwaysAsk {
        return None;
    }
    if session == ApprovalPolicyKind::AutoAll || agent == PermissionPolicy::Delegate {
        return Some(PermissionChoice::AllowOnce);
    }
    let read_only = matches!(kind, Some("read" | "search" | "think" | "fetch"));
    read_only.then_some(PermissionChoice::AllowOnce)
}

fn stop_note(stop: &StopReason) -> Option<String> {
    match stop {
        StopReason::MaxTokens => {
            Some("\n\n_(The agent stopped: output token limit reached.)_".into())
        }
        StopReason::MaxTurnRequests => {
            Some("\n\n_(The agent stopped: turn request limit reached.)_".into())
        }
        StopReason::Refusal => Some("\n\n_(The agent refused to continue.)_".into()),
        _ => None,
    }
}

/// The earlier conversation, for an agent that starts without it.
fn handoff(earlier: &[Message]) -> String {
    const MAX: usize = 12_000;
    let mut lines = Vec::new();
    for m in earlier {
        let who = match m.role {
            Role::User => "User",
            Role::Assistant => "Assistant",
            _ => continue,
        };
        let mut text = m.text();
        for p in &m.content {
            if let ContentPart::ToolCall(c) = p {
                text.push_str(&format!("\n[tool: {}]", c.name));
            }
        }
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        let short: String = text.chars().take(2000).collect();
        lines.push(format!("{who}: {short}"));
    }
    let mut body = lines.join("\n\n");
    if body.len() > MAX {
        let cut = body.len() - MAX;
        let cut = (cut..body.len())
            .find(|i| body.is_char_boundary(*i))
            .unwrap_or(0);
        body = format!("…{}", &body[cut..]);
    }
    format!(
        "<conversation_history>\nThis conversation continues from an earlier session that could \
         not be restored. The transcript so far:\n\n{body}\n</conversation_history>\n"
    )
}

/// A call known only from an update (fields it does not set keep their defaults).
fn call_from_update(u: &ToolCallUpdate) -> AcpCall {
    let mut c = AcpCall::new(u.tool_call_id.clone(), "");
    c.update(u.fields.clone());
    c
}

fn is_terminal(c: &AcpCall) -> bool {
    matches!(c.status, ToolCallStatus::Completed | ToolCallStatus::Failed)
}

/// The text of a tool call's content: text blocks, diffs, terminals; else its raw output.
fn render(c: &AcpCall) -> String {
    let mut out = String::new();
    for item in &c.content {
        let piece = match item {
            ToolCallContent::Content(x) => content_text(&x.content),
            ToolCallContent::Diff(d) => Some(oort_tools::builtin::workspace::unified_diff(
                &d.path.display().to_string(),
                d.old_text.as_deref().unwrap_or(""),
                &d.new_text,
            )),
            ToolCallContent::Terminal(t) => Some(format!("[terminal {}]", t.terminal_id.0)),
            _ => None,
        };
        if let Some(p) = piece {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&p);
        }
    }
    if out.is_empty()
        && let Some(raw) = &c.raw_output
    {
        out = match raw {
            Value::String(s) => s.clone(),
            other => serde_json::to_string_pretty(other).unwrap_or_default(),
        };
    }
    if out.chars().count() > MAX_RESULT_CHARS {
        out = out.chars().take(MAX_RESULT_CHARS).collect::<String>() + "\n…(truncated)";
    }
    out
}

/// What the approval card shows for a permission request.
fn preview(c: &AcpCall, options: &[PermissionOption]) -> Value {
    let diff = c.content.iter().find_map(|x| match x {
        ToolCallContent::Diff(d) => Some(d),
        _ => None,
    });
    let mut v = match diff {
        Some(d) => {
            let path = d.path.display().to_string();
            json!({
                "kind": "diff",
                "path": path,
                "created": d.old_text.is_none(),
                "diff": oort_tools::builtin::workspace::unified_diff(
                    &path,
                    d.old_text.as_deref().unwrap_or(""),
                    &d.new_text,
                ),
            })
        }
        None => {
            let command =
                c.raw_input
                    .as_ref()
                    .and_then(|r| r.get("command"))
                    .map(|cmd| match cmd {
                        Value::String(s) => s.clone(),
                        Value::Array(a) => a
                            .iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(" "),
                        other => other.to_string(),
                    });
            match command {
                Some(command) => json!({ "kind": "command", "command": command }),
                None => json!({ "kind": "acp" }),
            }
        }
    };
    v["title"] = json!((!c.title.is_empty()).then_some(&c.title));
    v["acp_kind"] = json!(wire_name(&c.kind));
    v["acp_options"] = json!(options);
    v
}

/// Names a tool call. Oort's own widgets (through the internal MCP bridge) keep Oort's names
/// so that the chat renders them.
fn call_name(c: &AcpCall) -> String {
    let title = c.title.clone();
    let base = title
        .rsplit(['_', '.', '/', ':'])
        .next()
        .unwrap_or_default();
    for (suffix, name) in [
        ("render_widget", RENDER_WIDGET),
        ("render_canvas", RENDER_CANVAS),
    ] {
        let full = title.trim();
        if (full.ends_with(suffix) || base == suffix)
            && c.raw_input.as_ref().is_some_and(Value::is_object)
            && (full.contains("oort") || full == suffix)
        {
            return name.to_string();
        }
    }
    let label = if title.trim().is_empty() {
        c.name.clone().unwrap_or_else(|| wire_name(&c.kind))
    } else {
        title.trim().to_string()
    };
    label.chars().take(120).collect()
}

fn call_args(c: &AcpCall) -> Value {
    match &c.raw_input {
        Some(v @ Value::Object(_)) => v.clone(),
        Some(Value::Null) | None => json!({}),
        Some(other) => json!({ "input": other }),
    }
}

/// The turn in progress: buffered text, open calls, what each call has shown so far.
struct TurnState {
    turn: u32,
    thinking: String,
    thinking_since: Option<Instant>,
    thinking_block: Option<String>,
    thinking_ended: bool,
    text: String,
    /// Committed calls without a result.
    open: Vec<ToolCall>,
    /// ACP tool call id → (Oort call id, merged state, characters already streamed).
    calls: BTreeMap<String, (String, AcpCall, usize)>,
    plan: Option<Vec<PlanStep>>,
    committed_any: bool,
}

impl TurnState {
    fn new(turn: u32) -> Self {
        Self {
            turn,
            thinking: String::new(),
            thinking_since: None,
            thinking_block: None,
            thinking_ended: false,
            text: String::new(),
            open: Vec::new(),
            calls: BTreeMap::new(),
            plan: None,
            committed_any: false,
        }
    }

    fn phase(&self) -> Phase {
        if self.open.is_empty() {
            Phase::Ready
        } else {
            Phase::ToolsPending {
                calls: self.open.clone(),
            }
        }
    }

    async fn thought(&mut self, r: &Runner, state: &AgentState, delta: &str) {
        let block = format!("{}:thinking", state.messages().len());
        if self.thinking_block.as_deref() != Some(block.as_str()) {
            self.thinking_block = Some(block.clone());
            self.thinking_since = Some(Instant::now());
            self.thinking_ended = false;
        }
        self.thinking.push_str(delta);
        r.emit(AgentEvent::ThinkingDelta {
            step_index: self.turn,
            block_id: block,
            delta: delta.to_string(),
        })
        .await;
    }

    async fn end_thinking(&mut self, r: &Runner) {
        if self.thinking.is_empty() || self.thinking_ended {
            return;
        }
        self.thinking_ended = true;
        if let Some(block) = &self.thinking_block {
            r.emit(AgentEvent::ThinkingEnd {
                block_id: block.clone(),
                duration_ms: self
                    .thinking_since
                    .map_or(0, |t| t.elapsed().as_millis() as u64),
            })
            .await;
        }
    }

    async fn say(&mut self, r: &Runner, state: &AgentState, delta: &str) {
        self.end_thinking(r).await;
        self.text.push_str(delta);
        r.emit(AgentEvent::TextDelta {
            step_index: self.turn,
            block_id: format!("{}:text", state.messages().len()),
            delta: delta.to_string(),
        })
        .await;
    }

    /// Commits the buffered thinking and text, with `calls`, as one assistant message.
    async fn flush(
        &mut self,
        r: &Runner,
        state: &mut AgentState,
        journal: &mut SessionJournal,
        calls: Vec<ToolCall>,
    ) -> Result<(), RunError> {
        if self.thinking.is_empty() && self.text.is_empty() && calls.is_empty() {
            return Ok(());
        }
        self.end_thinking(r).await;
        let mut parts = Vec::new();
        if !self.thinking.is_empty() {
            parts.push(ContentPart::Thinking {
                thinking: std::mem::take(&mut self.thinking),
                signature: None,
            });
        }
        if !self.text.is_empty() {
            parts.push(ContentPart::text(std::mem::take(&mut self.text)));
        }
        parts.extend(calls.iter().cloned().map(ContentPart::ToolCall));
        let message = Message::assistant_parts(parts);
        state.append_external(message.clone());
        self.open.extend(calls);
        state.phase = self.phase();
        r.commit(journal, state).await?;
        self.thinking_block = None;
        self.committed_any = true;
        r.emit(AgentEvent::AssistantMessage { message }).await;
        Ok(())
    }

    fn oort_id(&self, acp_id: &str) -> String {
        let clean: String = acp_id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .take(80)
            .collect();
        format!("acp{}_{clean}", self.turn)
    }

    /// The Oort call for an ACP call, committing it first if the agent had not announced it.
    async fn ensure_call(
        &mut self,
        r: &Runner,
        u: &ToolCallUpdate,
        state: &mut AgentState,
        journal: &mut SessionJournal,
    ) -> Result<ToolCall, RunError> {
        let key = u.tool_call_id.0.to_string();
        if !self.calls.contains_key(&key) {
            let mut start = u.clone();
            start.fields.status = Some(ToolCallStatus::Pending);
            self.tool_call(r, start, state, journal).await?;
        }
        let (id, info, _) = &self.calls[&key];
        Ok(self
            .open
            .iter()
            .find(|c| c.id == *id)
            .cloned()
            .unwrap_or_else(|| ToolCall::new(id, call_name(info), call_args(info))))
    }

    /// The call as it would look with `u` applied (for the approval card).
    fn view(&self, u: &ToolCallUpdate) -> AcpCall {
        match self.calls.get(&*u.tool_call_id.0) {
            Some((_, known, _)) => {
                let mut c = known.clone();
                c.update(u.fields.clone());
                c
            }
            None => call_from_update(u),
        }
    }

    async fn tool_call(
        &mut self,
        r: &Runner,
        u: ToolCallUpdate,
        state: &mut AgentState,
        journal: &mut SessionJournal,
    ) -> Result<(), RunError> {
        if self.calls.contains_key(&*u.tool_call_id.0) {
            self.update_known(r, u, state, journal).await
        } else {
            self.start_call(r, u, state, journal).await
        }
    }

    async fn tool_update(
        &mut self,
        r: &Runner,
        u: ToolCallUpdate,
        state: &mut AgentState,
        journal: &mut SessionJournal,
    ) -> Result<(), RunError> {
        // An update for a call that was never announced starts it.
        self.tool_call(r, u, state, journal).await
    }

    async fn start_call(
        &mut self,
        r: &Runner,
        u: ToolCallUpdate,
        state: &mut AgentState,
        journal: &mut SessionJournal,
    ) -> Result<(), RunError> {
        let key = u.tool_call_id.0.to_string();
        let info = call_from_update(&u);
        let id = self.oort_id(&key);
        let call = ToolCall::new(&id, call_name(&info), call_args(&info));
        let terminal = is_terminal(&info);
        self.calls.insert(key.clone(), (id, info, 0));
        self.flush(r, state, journal, vec![call.clone()]).await?;
        r.emit(AgentEvent::ToolStarted { call }).await;
        if terminal {
            self.finish_call(r, &key, state, journal).await?;
        }
        Ok(())
    }

    async fn update_known(
        &mut self,
        r: &Runner,
        u: ToolCallUpdate,
        state: &mut AgentState,
        journal: &mut SessionJournal,
    ) -> Result<(), RunError> {
        let acp_id = u.tool_call_id.0.to_string();
        let Some(entry) = self.calls.get_mut(&acp_id) else {
            return Ok(());
        };
        entry.1.update(u.fields);
        if is_terminal(&entry.1) {
            return self.finish_call(r, &acp_id, state, journal).await;
        }
        let shown = render(&entry.1);
        let delta = if shown.len() >= entry.2 && shown.is_char_boundary(entry.2) {
            shown[entry.2..].to_string()
        } else {
            format!("\n{shown}")
        };
        entry.2 = shown.len();
        if !delta.is_empty() {
            r.emit(AgentEvent::ToolOutputDelta {
                call_id: entry.0.clone(),
                stream: "stdout".into(),
                delta,
            })
            .await;
        }
        Ok(())
    }

    async fn finish_call(
        &mut self,
        r: &Runner,
        acp_id: &str,
        state: &mut AgentState,
        journal: &mut SessionJournal,
    ) -> Result<(), RunError> {
        let Some((id, info, _)) = self.calls.get(acp_id).cloned() else {
            return Ok(());
        };
        let Some(call) = self.open.iter().find(|c| c.id == id).cloned() else {
            return Ok(());
        };
        // Text said while the call ran belongs before its result (its block id says so).
        self.flush(r, state, journal, vec![]).await?;
        let failed = info.status == ToolCallStatus::Failed;
        let mut content = render(&info);
        if content.is_empty() {
            content = if failed {
                "failed".into()
            } else {
                "completed".into()
            };
        }
        let result = ToolResult {
            tool_call_id: id.clone(),
            name: Some(call.name.clone()),
            content,
            is_error: failed,
        };
        state.append_external(Message::new(
            Role::Tool,
            vec![ContentPart::ToolResult(result.clone())],
        ));
        self.open.retain(|c| c.id != id);
        state.phase = self.phase();
        r.commit(journal, state).await?;
        self.committed_any = true;
        r.emit(AgentEvent::ToolFinished { result }).await;
        Ok(())
    }

    /// Ends the turn: open calls are interrupted, the plan and the remaining text committed.
    async fn finish(
        &mut self,
        r: &Runner,
        state: &mut AgentState,
        journal: &mut SessionJournal,
    ) -> Result<(), RunError> {
        if !self.open.is_empty() {
            self.flush(r, state, journal, vec![]).await?;
            for call in std::mem::take(&mut self.open) {
                let result = ToolResult::error(
                    &call.id,
                    Some(&call.name),
                    oort_agent::INTERRUPTED_TOOL_RESULT,
                );
                state.append_external(Message::new(
                    Role::Tool,
                    vec![ContentPart::ToolResult(result.clone())],
                ));
                r.emit(AgentEvent::ToolFinished { result }).await;
            }
            state.phase = Phase::Ready;
            r.commit(journal, state).await?;
        }
        // The plan is kept as an `update_plan` call, where the plan tracker finds it.
        if let Some(steps) = self.plan.take() {
            let id = format!("acp{}_plan", self.turn);
            let call = ToolCall::new(&id, "update_plan", json!({ "steps": steps }));
            self.flush(r, state, journal, vec![call.clone()]).await?;
            let result = ToolResult::ok(&id, Some("update_plan"), "Plan updated.");
            state.append_external(Message::new(
                Role::Tool,
                vec![ContentPart::ToolResult(result.clone())],
            ));
            self.open.retain(|c| c.id != id);
            state.phase = Phase::Ready;
            r.commit(journal, state).await?;
            r.emit(AgentEvent::ToolFinished { result }).await;
        }
        self.flush(r, state, journal, vec![]).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_choices_follow_both_policies() {
        use ApprovalPolicyKind::*;
        use PermissionPolicy::*;
        assert_eq!(auto_choice(Ask, AlwaysAsk, Some("read")), None);
        assert_eq!(auto_choice(Delegate, AlwaysAsk, Some("execute")), None);
        assert_eq!(
            auto_choice(Delegate, AutoReadonly, Some("execute")),
            Some(PermissionChoice::AllowOnce)
        );
        assert_eq!(
            auto_choice(Ask, AutoReadonly, Some("read")),
            Some(PermissionChoice::AllowOnce)
        );
        assert_eq!(auto_choice(Ask, AutoReadonly, Some("edit")), None);
        assert_eq!(
            auto_choice(Ask, AutoAll, Some("delete")),
            Some(PermissionChoice::AllowOnce)
        );
    }

    #[test]
    fn oort_display_tools_need_no_permission() {
        let named = |title: &str| {
            call_name(&AcpCall::new("1", title).raw_input(json!({"widget_type": "markdown"})))
        };
        assert!(is_display_only(&named("Run mcp_oort_render_widget")));
        assert!(is_display_only(&named("mcp__oort__render_canvas")));
        assert!(!is_display_only(&named("mcp__oort__memory_save")));
        assert!(!is_display_only(&named("mcp__other__render_widget")));
    }

    #[test]
    fn widget_calls_keep_oort_names() {
        let c =
            AcpCall::new("1", "mcp__oort__render_widget").raw_input(json!({"type": "markdown"}));
        assert_eq!(call_name(&c), RENDER_WIDGET);
        assert_eq!(
            call_name(&AcpCall::new("1", "Run cargo test")),
            "Run cargo test"
        );
    }

    #[test]
    fn renders_text_and_diffs() {
        let content: Vec<ToolCallContent> = serde_json::from_value(json!([
            {"type": "content", "content": {"type": "text", "text": "ok"}},
            {"type": "diff", "path": "a.rs", "oldText": "a\n", "newText": "b\n"}
        ]))
        .unwrap();
        let r = render(&AcpCall::new("1", "edit").content(content));
        assert!(r.starts_with("ok\n"));
        assert!(r.contains("-a") && r.contains("+b"), "{r}");
    }
}
