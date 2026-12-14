use std::collections::VecDeque;
use std::time::Instant;

use oort_agent::{
    AgentEvent, AgentState, ApprovalDecision, InterruptPoint, LoopInput, Phase, PhaseKind,
    WaitingInfo, WaitingKind,
};
use oort_llm::Role;
use tokio::sync::mpsc;

use super::*;
use crate::external_agent::driver::ExternalPromptCapabilities;
use crate::external_agent::usage;

/// Retry state for queued mid-turn steers that could not be injected immediately
/// (e.g. while `turn/start` has not yet reported an active turn id or during compaction).
#[derive(Default)]
struct SteerRetry {
    next_at: Option<tokio::time::Instant>,
    failures: u8,
    waits: u8,
    unsupported: bool,
}

impl SteerRetry {
    fn arm_soon(&mut self) {
        if self.unsupported {
            return;
        }
        self.failures = 0;
        self.waits = 0;
        self.next_at = Some(tokio::time::Instant::now() + STEER_RETRY_BASE);
    }

    fn clear(&mut self) {
        self.next_at = None;
        self.failures = 0;
        self.waits = 0;
    }

    fn record(&mut self, outcome: Result<ExternalSteerOutcome, &ExternalDriverError>) {
        match outcome {
            Ok(ExternalSteerOutcome::Unsupported) => {
                self.unsupported = true;
                self.clear();
            }
            Ok(ExternalSteerOutcome::PromptRequired) => {
                self.waits = self.waits.saturating_add(1);
                if self.waits <= STEER_MAX_WAITS {
                    self.next_at = Some(tokio::time::Instant::now() + STEER_RETRY_BASE);
                } else {
                    self.next_at = None;
                }
            }
            Ok(ExternalSteerOutcome::Failed) | Err(_) => {
                self.failures = self.failures.saturating_add(1);
                if self.failures <= STEER_MAX_FAILURES {
                    let shift = (self.failures - 1).min(3);
                    let delay = STEER_RETRY_BASE * (1u32 << shift);
                    self.next_at = Some(tokio::time::Instant::now() + delay);
                } else {
                    self.next_at = None;
                }
            }
            Ok(ExternalSteerOutcome::Injected | ExternalSteerOutcome::StartedNewTurn) => {
                self.clear();
            }
        }
    }
}

impl Runner {
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn turn(
        &self,
        state: &mut AgentState,
        journal: &mut SessionJournal,
        inbox: &mut mpsc::Receiver<LoopInput>,
        backlog: &mut VecDeque<ExternalEvent>,
        pending_elicit: &mut Option<PendingElicitation>,
        start: Start,
    ) -> Result<(), RunError> {
        let (conn, blocks) = match start {
            Start::Prompt => {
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
                self.emit(AgentEvent::TurnStarted { turn: state.turn })
                    .await;
                self.emit(AgentEvent::PhaseChanged {
                    phase: PhaseKind::Ready,
                })
                .await;
                let cwd = crate::registry::effective_workspace_root(&self.lineage);
                let needs_connect = self.runtime.get(&self.session_id).await.is_none();
                if needs_connect {
                    let agent_name = match binding.acp_agent_id.as_deref() {
                        Some(aid) => self
                            .registry
                            .acp_agents
                            .get_acp_agent(aid)
                            .await
                            .map(|a| a.name)
                            .unwrap_or_else(|_| aid.to_string()),
                        None => String::new(),
                    };
                    self.emit(AgentEvent::Waiting {
                        info: Some(WaitingInfo {
                            kind: WaitingKind::ConnectingAcp,
                            target: (!agent_name.is_empty()).then_some(agent_name),
                        }),
                    })
                    .await;
                }
                let opened = self
                    .runtime
                    .connect(
                        &self.registry,
                        &self.session_id,
                        &binding,
                        cwd,
                        !earlier.is_empty(),
                    )
                    .await;
                if needs_connect {
                    self.emit(AgentEvent::Waiting { info: None }).await;
                }
                let opened = match opened {
                    Ok(o) => o,
                    // Nothing was said yet: the phase stays `Ready`, so a retry sends the prompt
                    // again.
                    Err(e) => return Err(e.to_string()),
                };
                let conn = opened.conn;
                self.publish_state(&conn).await;
                let mut blocks = Vec::new();
                if earlier.is_empty() || opened.needs_handoff {
                    let searchable = self
                        .registry
                        .acp_agents
                        .get_acp_agent(&conn.agent_id)
                        .await
                        .is_ok_and(|a| a.options.expose_oort_internal_mcp);
                    if let Some(section) = crate::stickers::sticker_prompt_for(
                        self.store.as_ref(),
                        &self.registry.stickers,
                        &self.session_id,
                        searchable,
                    )
                    .await
                    {
                        blocks.push(ExternalInputBlock::text(section));
                    }
                    // Multi-root Project instructions bridging (#207): external agents (ACP /
                    // Codex) natively read the primary root's AGENTS.md from cwd, so skip primary
                    // root files to avoid double-injection while still bridging Project overrides
                    // and secondary roots' instructions.
                    if let Ok(stored) = self.store.load_state(&self.session_id).await
                        && let Some(pid) = stored.meta.lineage.project_id.as_deref()
                        && let Ok(project) = self.registry.projects.get_project(pid).await
                    {
                        let override_text = project.instructions.clone();
                        let proj_clone = project.clone();
                        if let Ok(report) = tokio::task::spawn_blocking(move || {
                            crate::projects_api::discover_for_project(&proj_clone, true)
                        })
                        .await
                        {
                            let section = report.render_prompt_sections(override_text.as_deref());
                            if !section.is_empty() {
                                blocks.push(ExternalInputBlock::text(section));
                            }
                        }
                    }
                }
                if opened.needs_handoff {
                    blocks.push(ExternalInputBlock::text(handoff(&earlier)));
                }
                let prompt_caps = conn.capabilities().prompt;
                for m in &prompt_msgs {
                    blocks.extend(self.to_blocks(m, prompt_caps).await);
                }
                if blocks.is_empty() {
                    blocks.push(ExternalInputBlock::text(""));
                }
                (conn, Some(blocks))
            }
            Start::Unprompted(conn) => {
                state.turn += 1;
                state.phase = match pending_elicit.as_ref() {
                    Some(pe) => pe.phase(),
                    None => Phase::Ready,
                };
                self.commit(journal, state).await?;
                self.emit(AgentEvent::TurnStarted { turn: state.turn })
                    .await;
                self.emit(AgentEvent::PhaseChanged {
                    phase: phase_kind(&state.phase),
                })
                .await;
                (conn, None)
            }
        };
        // Keep idle eviction from closing the agent while this turn is running.
        let _busy = conn.acquire_busy();
        let turn = state.turn;
        let agent = self
            .registry
            .acp_agents
            .get_acp_agent(&conn.agent_id)
            .await
            .map_err(|e| e.to_string())?;
        let session = conn.driver_session();
        let caps = session.capabilities();
        let prompt_caps = caps.prompt;
        let steering = caps.steering;

        let mut tb = TurnState::new(turn);
        if let Some(pe) = pending_elicit.as_ref() {
            tb.set_awaiting(
                pe.call.clone(),
                ToolDecision::NeedUserInput {
                    reason: pe.reason.clone(),
                },
            );
        }
        // A local agent's Markdown may point at image files on this machine, which a browser
        // cannot open: they are copied into attachments when the text is committed.
        tb.local_files = matches!(
            agent.transport,
            oort_storage::acp::AcpTransport::Stdio { .. }
        ) && agent
            .options
            .sandbox_driver
            .as_deref()
            .is_none_or(|d| d == "bwrap");
        // An unprompted turn has no `prompt` future to wait for: it ends with the agent's own
        // `TurnEnded` when it sends turn boundaries (`bounded`), else once the agent has been
        // quiet for a while with nothing open.
        let mut unprompted = blocks.is_none();
        let mut bounded = false;
        // Set between two turns of an active goal: the agent goes on by itself, so the Oort turn
        // stays open until its next turn starts, at most until this deadline (#183).
        let mut goal_wait: Option<tokio::time::Instant> = None;
        let mut prompt: Option<PromptFuture> = blocks.map(|blocks| {
            let session = Arc::clone(&session);
            Box::pin(async move { session.prompt(blocks).await }) as PromptFuture
        });
        let mut events = conn.events.lock().await;
        let mut early = std::mem::take(backlog);
        let mut pending: Option<(String, ExternalPermissionRequest)> = None;
        let mut eliciting: Option<(ToolCall, ExternalElicitationRequest)> = None;
        let mut writing: Option<(ToolCall, ExternalFsWriteRequest)> = None;
        // Requests that need the user and arrived while another card was up, shown in order.
        let mut queued: VecDeque<Asked> = VecDeque::new();
        let mut cancel_at: Option<Instant> = None;
        let mut quiet_at = tokio::time::Instant::now() + AUTONOMOUS_QUIET;
        // The first event that came after the prompt's turn ended, read before the turn did.
        let mut held: Option<ExternalEvent> = None;
        let mut steer_retry = SteerRetry::default();
        let closed = session.closed_token();

        let result: Result<ExternalTurnOutcome, ExternalDriverError> = loop {
            self.land_steers(&mut tb, state, journal).await?;
            // Between goal turns nothing of the agent runs: a stop, a message that waits for its
            // own turn, or a goal that ended closes the Oort turn right away.
            if goal_wait.is_some() {
                if cancel_at.is_some() {
                    break Ok(ExternalTurnOutcome::new(ExternalStopReason::Cancelled));
                }
                if !state.pending_steers.is_empty() || !conn.goal_active() {
                    break Ok(ExternalTurnOutcome::new(ExternalStopReason::EndTurn));
                }
            }
            let deadline = cancel_at.map(|t| tokio::time::Instant::from_std(t + CANCEL_GRACE));
            // An unanswered elicitation can be handed off to `pending_elicit` once the agent goes
            // quiet, so an unprompted turn does not block queued user messages forever.
            let no_other_open = match &eliciting {
                Some((call, _)) => tb.open.iter().all(|c| c.id == call.id),
                None => tb.open.is_empty(),
            };
            // An agent that reports turn boundaries and is in a turn of its own (one started
            // before this Oort turn, say) ends it with `TurnEnded`: a pause while it thinks
            // does not end it (#185).
            let quiet = unprompted
                && !bounded
                && session.turn_active() != Some(true)
                && goal_wait.is_none()
                && pending.is_none()
                && writing.is_none()
                && queued.is_empty()
                && (no_other_open || cancel_at.is_some());
            let event = match early.pop_front() {
                Some(ev) => ev,
                None => tokio::select! {
                    r = async { prompt.as_mut().expect("checked").await }, if prompt.is_some() => {
                        prompt = None;
                        let outcome = match r {
                            Ok(o) => o,
                            Err(e) => break Err(e),
                        };
                        // What the agent sent before its turn ended may still be queued: it is
                        // taken first, so the goal's state is current when deciding below.
                        while let Ok(ev) = events.try_recv() {
                            match ev {
                                // A turn start and a resolved request are not mere updates: they
                                // are kept for the loop (or the drain) to handle.
                                ExternalEvent::Update(u)
                                    if !matches!(
                                        u,
                                        ExternalUpdate::TurnStarted
                                            | ExternalUpdate::RequestResolved(_)
                                    ) =>
                                {
                                    self.apply(&conn, u, state, journal, &mut tb).await?;
                                }
                                ev => {
                                    held = Some(ev);
                                    break;
                                }
                            }
                        }
                        let stopping = cancel_at.is_some() || self.cancel.is_cancelled();
                        // The agent's own turn already began (`/goal resume` answers at once and
                        // Codex starts the goal's turn right away, #185): the Oort turn stays in
                        // it until its `TurnEnded`, whatever the goal's state says yet.
                        let agent_turn = bounded
                            || matches!(held, Some(ExternalEvent::Update(ExternalUpdate::TurnStarted)));
                        if !stopping && agent_turn {
                            early.extend(held.take());
                            self.book_between_turns(&conn, outcome, &mut tb).await;
                            unprompted = true;
                            continue;
                        }
                        if goal_goes_on(&conn, &outcome, stopping, pending.is_some() || eliciting.is_some() || writing.is_some() || !queued.is_empty(), !state.pending_steers.is_empty()) {
                            early.extend(held.take());
                            self.book_between_turns(&conn, outcome, &mut tb).await;
                            goal_wait = Some(tokio::time::Instant::now() + GOAL_CONTINUE);
                            continue;
                        }
                        break Ok(outcome);
                    }
                    ev = events.recv() => match ev {
                        None => break Err(ExternalDriverError::Closed),
                        Some(ev) => ev,
                    },
                    input = inbox.recv(), if cancel_at.is_none() => {
                        match input {
                            Some(LoopInput::Steer(m)) => {
                                if steering && !steer_retry.unsupported && !state.pending_steers.is_empty() {
                                    self.try_drain_pending_steers(
                                        session.as_ref(),
                                        prompt_caps,
                                        state,
                                        journal,
                                        &mut tb,
                                        &mut steer_retry,
                                    )
                                    .await?;
                                }
                                let injected = steering
                                    && !steer_retry.unsupported
                                    && state.pending_steers.is_empty()
                                    && {
                                        if session.turn_active() == Some(false) {
                                            steer_retry.record(Ok(ExternalSteerOutcome::PromptRequired));
                                            false
                                        } else {
                                            let blocks = self.to_blocks(&m, prompt_caps).await;
                                            match session.steer(blocks).await {
                                                Ok(outcome @ (ExternalSteerOutcome::Injected | ExternalSteerOutcome::StartedNewTurn)) => {
                                                    steer_retry.record(Ok(outcome));
                                                    true
                                                }
                                                Ok(other) => {
                                                    steer_retry.record(Ok(other));
                                                    false
                                                }
                                                Err(e) => {
                                                    tracing::debug!(session = %self.session_id, error = %e, "steering failed; queued");
                                                    steer_retry.record(Err(&e));
                                                    false
                                                }
                                            }
                                        }
                                    };
                                if injected {
                                    tb.steered.push(m);
                                } else {
                                    let text = m.text();
                                    state.pending_steers.push_back(m);
                                    self.commit(journal, state).await?;
                                    self.emit(AgentEvent::SteerQueued { text }).await;
                                }
                            }
                            Some(LoopInput::Interrupt(m)) => {
                                state.pending_steers.push_front(m);
                                self.commit(journal, state).await?;
                                cancel_at = Some(Instant::now());
                                drop_cards(&mut tb, &mut eliciting, &mut writing);
                                cancel_all(&mut queued);
                                self.stop(session.as_ref(), &mut pending, state, journal, &mut tb).await?;
                            }
                            Some(LoopInput::Approval { call_id, decision }) => {
                                if eliciting.as_ref().is_some_and(|(c, _)| c.id == call_id) {
                                    let (call, e) = eliciting.take().expect("checked");
                                    let (action, shown, declined) = elicitation_answer(&decision, &call);
                                    e.respond(action);
                                    tb.clear_awaiting(&call.id);
                                    tb.answer_call(self, &call, shown, declined, state, journal).await?;
                                    self.emit(AgentEvent::PhaseChanged { phase: phase_kind(&state.phase) }).await;
                                } else if pending_elicit.as_ref().is_some_and(|p| p.call.id == call_id) {
                                    let pe = pending_elicit.take().expect("checked");
                                    let (action, shown, declined) = elicitation_answer(&decision, &pe.call);
                                    pe.request.respond(action);
                                    tb.clear_awaiting(&pe.call.id);
                                    tb.answer_call(self, &pe.call, shown, declined, state, journal).await?;
                                    self.emit(AgentEvent::PhaseChanged { phase: phase_kind(&state.phase) }).await;
                                } else if writing.as_ref().is_some_and(|(c, _)| c.id == call_id) {
                                    let (call, w) = writing.take().expect("checked");
                                    tb.clear_awaiting(&call.id);
                                    let allow = match &decision {
                                        ApprovalDecision::Approve => true,
                                        ApprovalDecision::Deny { .. } => false,
                                        ApprovalDecision::Answer { content } | ApprovalDecision::Dismiss { content } => content.starts_with("allow"),
                                    };
                                    self.runtime.clear_preview(&self.session_id);
                                    let path = w.path.display().to_string();
                                    let (shown, failed) = if allow {
                                        match self.fs_write(&w.path, &w.content).await {
                                            Ok(n) => {
                                                w.respond();
                                                (format!("Wrote {n} bytes to {path}"), false)
                                            }
                                            Err(e) => {
                                                w.fail(e.clone());
                                                (e, true)
                                            }
                                        }
                                    } else {
                                        w.fail("the user denied the write");
                                        (format!("Denied writing {path}"), true)
                                    };
                                    tb.answer_call(self, &call, shown, failed, state, journal).await?;
                                    self.emit(AgentEvent::PhaseChanged { phase: phase_kind(&state.phase) }).await;
                                } else if pending.as_ref().is_some_and(|(id, _)| *id == call_id) {
                                    let (_, p) = pending.take().expect("checked");
                                    let outcome = match &decision {
                                        ApprovalDecision::Approve => pick_permission_option(&p.options, ExternalPermissionChoice::AllowOnce),
                                        ApprovalDecision::Deny { .. } => pick_permission_option(&p.options, ExternalPermissionChoice::RejectOnce),
                                        ApprovalDecision::Answer { content } | ApprovalDecision::Dismiss { content } => {
                                            match permission_option_named(&p.options, content) {
                                                Some(o) => o,
                                                // Unknown answers fail closed: only an explicit allow allows.
                                                None if content.starts_with("allow") => pick_permission_option(&p.options, ExternalPermissionChoice::AllowOnce),
                                                None => pick_permission_option(&p.options, ExternalPermissionChoice::RejectOnce),
                                            }
                                        }
                                    };
                                    p.respond(outcome);
                                    self.runtime.clear_preview(&self.session_id);
                                    tb.clear_awaiting(&call_id);
                                    state.phase = tb.phase();
                                    self.commit(journal, state).await?;
                                    self.emit(AgentEvent::PhaseChanged { phase: phase_kind(&state.phase) }).await;
                                }
                                if pending.is_none() && eliciting.is_none() && writing.is_none()
                                    && let Some(next) = queued.pop_front()
                                {
                                    self.ask(next, &conn.agent_name, &mut tb, state, journal, &mut pending, &mut eliciting, &mut writing).await?;
                                }
                                // The agent goes on once answered: the quiet period starts over.
                                quiet_at = tokio::time::Instant::now() + AUTONOMOUS_QUIET;
                            }
                            Some(LoopInput::Compact | LoopInput::Reset { .. }) => self.emit(AgentEvent::CompactionSkipped).await,
                            Some(LoopInput::Shutdown) | None => {
                                cancel_at = Some(Instant::now());
                                drop_cards(&mut tb, &mut eliciting, &mut writing);
                                cancel_all(&mut queued);
                                self.stop(session.as_ref(), &mut pending, state, journal, &mut tb).await?;
                            }
                        }
                        continue;
                    }
                    _ = self.cancel.cancelled(), if cancel_at.is_none() => {
                        cancel_at = Some(Instant::now());
                        drop_cards(&mut tb, &mut eliciting, &mut writing);
                        cancel_all(&mut queued);
                        self.stop(session.as_ref(), &mut pending, state, journal, &mut tb).await?;
                        continue;
                    }
                    _ = closed.cancelled() => break Err(ExternalDriverError::Closed),
                    _ = tokio::time::sleep_until(deadline.unwrap_or_else(tokio::time::Instant::now)), if deadline.is_some() => {
                        break Ok(ExternalTurnOutcome::new(ExternalStopReason::Cancelled));
                    }
                    // Retry queued mid-turn steers once the active turn is ready or after backoff.
                    _ = tokio::time::sleep_until(steer_retry.next_at.unwrap_or_else(tokio::time::Instant::now)), if steering && cancel_at.is_none() && goal_wait.is_none() && !state.pending_steers.is_empty() && steer_retry.next_at.is_some() => {
                        self.try_drain_pending_steers(
                            session.as_ref(),
                            prompt_caps,
                            state,
                            journal,
                            &mut tb,
                            &mut steer_retry,
                        )
                        .await?;
                        continue;
                    }
                    // The goal's next turn did not come: the agent stopped by itself.
                    _ = tokio::time::sleep_until(goal_wait.unwrap_or_else(tokio::time::Instant::now)), if goal_wait.is_some() => {
                        break Ok(ExternalTurnOutcome::new(ExternalStopReason::EndTurn));
                    }
                    _ = tokio::time::sleep_until(quiet_at), if quiet => {
                        let outcome = ExternalTurnOutcome::new(if cancel_at.is_some() { ExternalStopReason::Cancelled } else { ExternalStopReason::EndTurn });
                        // An agent without turn boundaries that went quiet while its goal is
                        // still active goes on by itself: wait for it like between goal turns.
                        if goal_goes_on(&conn, &outcome, cancel_at.is_some() || self.cancel.is_cancelled(), pending.is_some() || eliciting.is_some() || writing.is_some() || !queued.is_empty(), !state.pending_steers.is_empty()) {
                            goal_wait = Some(tokio::time::Instant::now() + GOAL_CONTINUE);
                            continue;
                        }
                        break Ok(outcome);
                    }
                },
            };
            conn.touch();
            quiet_at = tokio::time::Instant::now() + AUTONOMOUS_QUIET;
            match event {
                ExternalEvent::Update(ExternalUpdate::TurnStarted) => {
                    // The agent's own turn (a goal's next one): it ends with its `TurnEnded`.
                    // What the previous one said stays a message of its own.
                    tb.flush(self, state, journal, vec![]).await?;
                    unprompted = true;
                    bounded = true;
                    goal_wait = None;
                    if steering && cancel_at.is_none() && !state.pending_steers.is_empty() {
                        steer_retry.arm_soon();
                    }
                }
                ExternalEvent::Update(ExternalUpdate::TurnEnded(outcome)) => {
                    // A prompted turn ends with its `prompt`.
                    if prompt.is_some() {
                        continue;
                    }
                    if goal_goes_on(
                        &conn,
                        &outcome,
                        cancel_at.is_some() || self.cancel.is_cancelled(),
                        pending.is_some()
                            || eliciting.is_some()
                            || writing.is_some()
                            || !queued.is_empty(),
                        !state.pending_steers.is_empty(),
                    ) {
                        bounded = false;
                        self.book_between_turns(&conn, outcome, &mut tb).await;
                        goal_wait = Some(tokio::time::Instant::now() + GOAL_CONTINUE);
                        continue;
                    }
                    break Ok(outcome);
                }
                ExternalEvent::Update(ExternalUpdate::RequestResolved(key)) => {
                    // The agent stopped waiting (answered elsewhere, timed out, cancelled): its
                    // card goes away. A dropped request answers nothing it still waits for.
                    let key = Some(key.as_str());
                    queued.retain(|a| a.key() != key);
                    if pending
                        .as_ref()
                        .is_some_and(|(_, p)| p.key.as_deref() == key)
                    {
                        let (call_id, _) = pending.take().expect("checked");
                        self.runtime.clear_preview(&self.session_id);
                        tb.clear_awaiting(&call_id);
                        state.phase = tb.phase();
                        self.commit(journal, state).await?;
                    } else if eliciting
                        .as_ref()
                        .is_some_and(|(_, e)| e.key.as_deref() == key)
                    {
                        let (call, _) = eliciting.take().expect("checked");
                        tb.clear_awaiting(&call.id);
                        tb.answer_call(self, &call, RESOLVED_BY_AGENT.into(), true, state, journal)
                            .await?;
                    } else if pending_elicit
                        .as_ref()
                        .is_some_and(|p| p.request.key.as_deref() == key)
                    {
                        let pe = pending_elicit.take().expect("checked");
                        tb.clear_awaiting(&pe.call.id);
                        tb.answer_call(
                            self,
                            &pe.call,
                            RESOLVED_BY_AGENT.into(),
                            true,
                            state,
                            journal,
                        )
                        .await?;
                    } else {
                        continue;
                    }
                    self.emit(AgentEvent::PhaseChanged {
                        phase: phase_kind(&state.phase),
                    })
                    .await;
                    if pending.is_none()
                        && eliciting.is_none()
                        && writing.is_none()
                        && let Some(next) = queued.pop_front()
                    {
                        self.ask(
                            next,
                            &conn.agent_name,
                            &mut tb,
                            state,
                            journal,
                            &mut pending,
                            &mut eliciting,
                            &mut writing,
                        )
                        .await?;
                    }
                }
                ExternalEvent::Update(u) => {
                    let compacted = matches!(u, ExternalUpdate::Compacted);
                    if goal_wait.is_some() && starts_turn(&u) {
                        // An agent without turn boundaries went on with its goal: it ends once
                        // quiet, like any unprompted turn.
                        tb.flush(self, state, journal, vec![]).await?;
                        goal_wait = None;
                        unprompted = true;
                    }
                    self.apply(&conn, u, state, journal, &mut tb).await?;
                    if compacted
                        && steering
                        && cancel_at.is_none()
                        && !state.pending_steers.is_empty()
                    {
                        self.try_drain_pending_steers(
                            session.as_ref(),
                            prompt_caps,
                            state,
                            journal,
                            &mut tb,
                            &mut steer_retry,
                        )
                        .await?;
                    }
                }
                ExternalEvent::Elicitation(e) => {
                    if cancel_at.is_some() {
                        e.respond(ExternalElicitationAction::Cancel);
                    } else if pending.is_some() || eliciting.is_some() || writing.is_some() {
                        queued.push_back(Asked::Elicitation(e));
                    } else {
                        self.ask(
                            Asked::Elicitation(e),
                            &conn.agent_name,
                            &mut tb,
                            state,
                            journal,
                            &mut pending,
                            &mut eliciting,
                            &mut writing,
                        )
                        .await?;
                    }
                }
                // A URL elicitation finished in the browser; the agent goes on by itself.
                ExternalEvent::ElicitationComplete => {}
                ExternalEvent::Permission(p) => {
                    if cancel_at.is_some() {
                        p.respond(ExternalPermissionOutcome::Cancelled);
                        continue;
                    }
                    let kind = p.tool_call.kind.map(ExternalToolKind::wire_name);
                    let display_only = is_display_only(&call_name(&tb.view(&p.tool_call)));
                    let choice =
                        if display_only && self.approval.get() != ApprovalPolicyKind::AlwaysAsk {
                            // Oort's own widgets and canvases only draw in this chat.
                            Some(ExternalPermissionChoice::AllowOnce)
                        } else {
                            auto_choice(agent.options.permission_policy, self.approval.get(), kind)
                        };
                    match choice {
                        Some(choice) => {
                            let outcome = pick_permission_option(&p.options, choice);
                            p.respond(outcome);
                        }
                        None if pending.is_some() || eliciting.is_some() || writing.is_some() => {
                            queued.push_back(Asked::Permission(Box::new(p)))
                        }
                        None => {
                            self.ask(
                                Asked::Permission(Box::new(p)),
                                &conn.agent_name,
                                &mut tb,
                                state,
                                journal,
                                &mut pending,
                                &mut eliciting,
                                &mut writing,
                            )
                            .await?;
                        }
                    }
                }
                ExternalEvent::FsRead(req) => self.handle_fs_read(req),
                ExternalEvent::FsWrite(w) => {
                    if cancel_at.is_some() {
                        w.fail("the turn was stopped");
                        continue;
                    }
                    let choice = auto_choice(
                        agent.options.permission_policy,
                        self.approval.get(),
                        Some("edit"),
                    );
                    match choice {
                        Some(_) => self.fs_write_now(w).await,
                        None if pending.is_some() || eliciting.is_some() || writing.is_some() => {
                            queued.push_back(Asked::FsWrite(w))
                        }
                        None => {
                            self.ask(
                                Asked::FsWrite(w),
                                &conn.agent_name,
                                &mut tb,
                                state,
                                journal,
                                &mut pending,
                                &mut eliciting,
                                &mut writing,
                            )
                            .await?;
                        }
                    }
                }
                ExternalEvent::TerminalCreate(req) => {
                    self.handle_terminal_create(req);
                }
                ExternalEvent::TerminalOutput(req) => {
                    self.handle_terminal_output(req);
                }
                ExternalEvent::TerminalWaitForExit(req) => {
                    self.handle_terminal_wait_for_exit(req);
                }
                ExternalEvent::TerminalKill(req) => {
                    self.handle_terminal_kill(req);
                }
                ExternalEvent::TerminalRelease(req) => {
                    self.handle_terminal_release(req);
                }
            }
        };
        let stopped = cancel_at.is_some()
            || self.cancel.is_cancelled()
            || matches!(&result, Ok(r) if r.stop_reason == ExternalStopReason::Cancelled);
        let result = if stopped
            && result
                .as_ref()
                .is_err_and(ExternalDriverError::is_connection_drop)
        {
            Ok(ExternalTurnOutcome::new(ExternalStopReason::Cancelled))
        } else {
            result
        };
        // Updates sent before the response may still be on their way: they are taken until the
        // agent is quiet (for a short while at most), so none starts an unprompted turn. A
        // request the agent sent after it (work of its own) is kept for that turn.
        let drain_until = tokio::time::Instant::now() + DRAIN_MAX;
        // Requests the agent stopped waiting for as its turn ended.
        let mut late_resolved: Vec<String> = Vec::new();
        loop {
            let ev = match held.take() {
                Some(ev) => ev,
                None => match tokio::time::timeout_at(
                    (tokio::time::Instant::now() + DRAIN_QUIET).min(drain_until),
                    events.recv(),
                )
                .await
                {
                    Ok(Some(ev)) => ev,
                    _ => break,
                },
            };
            match ev {
                // The agent's next turn of its own: it and what follows wait for it, in order.
                ExternalEvent::Update(ExternalUpdate::TurnStarted)
                    if result.is_ok() && !stopped =>
                {
                    backlog.push_back(ev);
                    break;
                }
                // Resolved once what is still open is settled below.
                ExternalEvent::Update(ExternalUpdate::RequestResolved(key)) => {
                    late_resolved.push(key);
                }
                ExternalEvent::Update(u) => {
                    self.apply(&conn, u, state, journal, &mut tb).await?;
                }
                ExternalEvent::ElicitationComplete => {}
                asked @ (ExternalEvent::Permission(_) | ExternalEvent::Elicitation(_))
                    if result.is_ok() && !stopped =>
                {
                    backlog.push_back(asked);
                }
                ExternalEvent::Permission(p) => p.respond(ExternalPermissionOutcome::Cancelled),
                ExternalEvent::Elicitation(e) => e.respond(ExternalElicitationAction::Cancel),
                ExternalEvent::TerminalCreate(req) => self.handle_terminal_create(req),
                ExternalEvent::TerminalOutput(req) => self.handle_terminal_output(req),
                ExternalEvent::TerminalWaitForExit(req) => self.handle_terminal_wait_for_exit(req),
                ExternalEvent::TerminalKill(req) => self.handle_terminal_kill(req),
                ExternalEvent::TerminalRelease(req) => self.handle_terminal_release(req),
                ExternalEvent::FsRead(req) => self.handle_fs_read(req),
                ExternalEvent::FsWrite(w) if result.is_ok() && !stopped => {
                    backlog.push_back(ExternalEvent::FsWrite(w));
                }
                ExternalEvent::FsWrite(w) => w.fail("the turn ended"),
            }
        }
        drop(events);
        // The turn's tokens and the cost it reported along the way are one ledger row (#144).
        let usage = result.as_ref().ok().and_then(|r| r.usage.as_ref());
        usage::book_turn(
            &self.registry,
            &self.session_id,
            Some(&conn.agent_id),
            usage,
            std::mem::take(&mut tb.cost),
        )
        .await;
        let keep_elicit = result.is_ok() && !stopped && !session.is_closed();
        if keep_elicit {
            for asked in queued.drain(..) {
                match asked {
                    Asked::Elicitation(e) => backlog.push_back(ExternalEvent::Elicitation(e)),
                    Asked::Permission(p) => p.respond(ExternalPermissionOutcome::Cancelled),
                    Asked::FsWrite(w) => w.fail("the turn ended"),
                }
            }
        } else {
            cancel_all(&mut queued);
        }
        if let Some((call_id, p)) = pending.take() {
            tb.clear_awaiting(&call_id);
            p.respond(ExternalPermissionOutcome::Cancelled);
        }
        if let Some((call, e)) = eliciting.take() {
            if keep_elicit {
                // Keep an unanswered elicitation alive across turns (e.g. `codex-acp`'s
                // `request_user_input_async`, which ends `prompt` without waiting for the user's
                // answer). Remove it from `tb.open` so `tb.finish` does not mark it interrupted.
                tb.open.retain(|c| c.id != call.id);
                if let Some(prev) = pending_elicit.replace(PendingElicitation {
                    call,
                    request: e,
                    reason: format!("{} asks for input", conn.agent_name),
                }) {
                    tb.clear_awaiting(&prev.call.id);
                    self.resolve_pending_elicitation(
                        prev,
                        ExternalElicitationAction::Cancel,
                        "cancelled".into(),
                        true,
                        state,
                        journal,
                    )
                    .await?;
                }
            } else {
                tb.clear_awaiting(&call.id);
                e.respond(ExternalElicitationAction::Cancel);
            }
        } else if !keep_elicit && let Some(prev) = pending_elicit.take() {
            tb.clear_awaiting(&prev.call.id);
            self.resolve_pending_elicitation(
                prev,
                ExternalElicitationAction::Cancel,
                oort_agent::INTERRUPTED_TOOL_RESULT.into(),
                true,
                state,
                journal,
            )
            .await?;
        }
        if let Some((call, w)) = writing.take() {
            tb.clear_awaiting(&call.id);
            w.fail("the turn ended");
        }
        // A request kept for later (a queued one, an elicitation outliving the turn) that the
        // agent no longer waits for is not asked.
        for key in late_resolved {
            backlog.retain(|ev| event_key(ev) != Some(key.as_str()));
            if pending_elicit
                .as_ref()
                .is_some_and(|p| p.request.key.as_deref() == Some(key.as_str()))
            {
                let pe = pending_elicit.take().expect("checked");
                tb.clear_awaiting(&pe.call.id);
                self.resolve_pending_elicitation(
                    pe,
                    ExternalElicitationAction::Cancel,
                    RESOLVED_BY_AGENT.into(),
                    true,
                    state,
                    journal,
                )
                .await?;
            }
        }
        self.runtime.clear_preview(&self.session_id);
        conn.touch();
        if session.is_closed() {
            // A dead agent is not reused; only mark it as unexpectedly exited if it was not
            // already evicted by an explicit disconnect.
            if self.runtime.holds(&self.session_id, &conn).await {
                if !stopped {
                    self.runtime.mark_exited(&self.session_id);
                }
                self.runtime.evict(&self.session_id).await;
            }
            backlog.clear();
        } else {
            self.runtime.schedule_eviction(self.session_id.clone());
        }
        tb.finish(self, state, journal).await?;
        self.land_steers(&mut tb, state, journal).await?;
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
        if let Some(pe) = pending_elicit.as_ref() {
            state.phase = pe.phase();
            self.commit(journal, state).await?;
            self.emit(AgentEvent::PhaseChanged {
                phase: PhaseKind::AwaitingApproval,
            })
            .await;
            self.emit(AgentEvent::Completed).await;
        } else {
            state.phase = Phase::Idle;
            self.commit(journal, state).await?;
            if !stopped || state.pending_steers.is_empty() {
                self.emit(AgentEvent::PhaseChanged {
                    phase: PhaseKind::Idle,
                })
                .await;
                self.emit(AgentEvent::Completed).await;
            }
        }
        self.title(state, &session).await;
        Ok(())
    }

    /// Attempts to inject queued `pending_steers` into the active turn in FIFO order.
    #[allow(clippy::too_many_arguments)]
    async fn try_drain_pending_steers(
        &self,
        session: &dyn ExternalSession,
        prompt_caps: ExternalPromptCapabilities,
        state: &mut AgentState,
        journal: &mut SessionJournal,
        tb: &mut TurnState,
        retry: &mut SteerRetry,
    ) -> Result<(), RunError> {
        let mut applied = 0usize;
        while !state.pending_steers.is_empty() {
            if session.turn_active() == Some(false) {
                retry.record(Ok(ExternalSteerOutcome::PromptRequired));
                break;
            }
            let blocks = {
                let front = state.pending_steers.front().expect("checked");
                self.to_blocks(front, prompt_caps).await
            };
            match session.steer(blocks).await {
                Ok(ExternalSteerOutcome::Injected | ExternalSteerOutcome::StartedNewTurn) => {
                    let m = state.pending_steers.pop_front().expect("checked");
                    tb.steered.push(m);
                    applied += 1;
                    retry.clear();
                }
                Ok(other) => {
                    retry.record(Ok(other));
                    break;
                }
                Err(e) => {
                    tracing::debug!(
                        session = %self.session_id,
                        error = %e,
                        "retrying queued steer failed; keeping queued"
                    );
                    retry.record(Err(&e));
                    break;
                }
            }
        }
        if applied > 0 {
            self.land_steers(tb, state, journal).await?;
            self.emit(AgentEvent::SteerApplied { count: applied }).await;
        }
        if state.pending_steers.is_empty() {
            retry.clear();
        }
        Ok(())
    }

    /// One turn of the agent ended and the Oort turn goes on with its next (a goal's): the ended
    /// turn's usage is booked now.
    async fn book_between_turns(
        &self,
        conn: &LiveConn,
        outcome: ExternalTurnOutcome,
        tb: &mut TurnState,
    ) {
        usage::book_turn(
            &self.registry,
            &self.session_id,
            Some(&conn.agent_id),
            outcome.usage.as_ref(),
            std::mem::take(&mut tb.cost),
        )
        .await;
    }
}

/// Whether the Oort turn stays open after the agent's turn ended with `outcome`: its goal is
/// still active, so it goes on by itself (#183). Not when the turn is being stopped, a card is
/// still up or a message waits for a turn of its own.
fn goal_goes_on(
    conn: &LiveConn,
    outcome: &ExternalTurnOutcome,
    stopping: bool,
    asking: bool,
    steers: bool,
) -> bool {
    outcome.stop_reason == ExternalStopReason::EndTurn
        && !stopping
        && !asking
        && !steers
        && conn.goal_active()
}

/// Cancels the elicitation and file write a stopped turn still shows as cards.
fn drop_cards(
    tb: &mut TurnState,
    eliciting: &mut Option<(ToolCall, ExternalElicitationRequest)>,
    writing: &mut Option<(ToolCall, ExternalFsWriteRequest)>,
) {
    if let Some((c, e)) = eliciting.take() {
        tb.clear_awaiting(&c.id);
        e.respond(ExternalElicitationAction::Cancel);
    }
    if let Some((c, w)) = writing.take() {
        tb.clear_awaiting(&c.id);
        w.fail("the turn was stopped");
    }
}
