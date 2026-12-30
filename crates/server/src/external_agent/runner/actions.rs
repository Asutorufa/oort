use std::sync::Arc;

use base64::Engine;
use oort_agent::{
    AgentEvent, AgentState, NoticeLevel, Phase, PlanStatus, PlanStep, SessionNotice, TitleSource,
    WaitingInfo, WaitingKind,
};
use oort_llm::{ContentPart, ImageSource, Message, Role};
use serde_json::{Value, json};

use super::*;
use crate::external_agent::events::{
    ExternalTerminalCreateRequest, ExternalTerminalExitStatus, ExternalTerminalKillRequest,
    ExternalTerminalOutput, ExternalTerminalOutputRequest, ExternalTerminalReleaseRequest,
    ExternalTerminalWaitForExitRequest,
};
use crate::external_agent::runtime::{self, LiveConn};

impl Runner {
    pub(super) fn resolve_terminal_cwd(
        &self,
        requested: Option<&std::path::Path>,
    ) -> Result<std::path::PathBuf, String> {
        let root = self
            .lineage
            .worktree
            .as_ref()
            .map(|w| std::path::PathBuf::from(&w.path))
            .or_else(|| {
                self.lineage
                    .workspace_root
                    .as_ref()
                    .map(std::path::PathBuf::from)
            });
        match (requested, root) {
            (Some(req_cwd), Some(ws)) => {
                let candidate = if req_cwd.is_absolute() {
                    req_cwd.to_path_buf()
                } else {
                    ws.join(req_cwd)
                };
                let canon_ws = ws.canonicalize().unwrap_or(ws);
                let canon_dir = candidate
                    .canonicalize()
                    .map_err(|e| format!("invalid cwd {}: {e}", candidate.display()))?;
                if !canon_dir.starts_with(&canon_ws) {
                    return Err(format!(
                        "cwd {} is outside workspace {}",
                        canon_dir.display(),
                        canon_ws.display()
                    ));
                }
                if !canon_dir.is_dir() {
                    return Err(format!("cwd {} is not a directory", canon_dir.display()));
                }
                Ok(canon_dir)
            }
            (None, Some(ws)) => {
                if !ws.is_dir() {
                    return Err(format!("workspace {} is not a directory", ws.display()));
                }
                Ok(ws)
            }
            (Some(req_cwd), None) => {
                if !req_cwd.is_dir() {
                    return Err(format!("cwd {} is not a directory", req_cwd.display()));
                }
                Ok(req_cwd.to_path_buf())
            }
            (None, None) => Ok(std::env::temp_dir()),
        }
    }

    pub(super) fn handle_terminal_create(&self, req: ExternalTerminalCreateRequest) {
        let cwd = match self.resolve_terminal_cwd(req.cwd.as_deref()) {
            Ok(d) => d,
            Err(e) => {
                req.fail(e);
                return;
            }
        };
        let command_display = if req.args.is_empty() {
            req.command.clone()
        } else {
            format!("{} {}", req.command, req.args.join(" "))
        };
        let base_spec = oort_tools::oort_sandbox::CommandSpec {
            program: req.command.clone(),
            args: req.args.clone(),
            cwd: cwd.clone(),
            env: req.env.iter().cloned().collect(),
        };
        let active_sb = self.registry.sandbox.current();
        let ws_set = self
            .lineage
            .worktree
            .as_ref()
            .map(|w| std::path::PathBuf::from(&w.path))
            .or_else(|| {
                self.lineage
                    .workspace_root
                    .as_ref()
                    .map(std::path::PathBuf::from)
            })
            .map(oort_tools::WorkspaceSet::single_local);
        let prepared = oort_tools::sandboxing::prepare(&active_sb, ws_set.as_ref(), false, false);
        let wrapped = match oort_tools::sandboxing::wrap_spec(base_spec, prepared.as_ref()) {
            Ok(w) => w,
            Err(e) => {
                req.fail(e.to_string());
                return;
            }
        };
        let wrapped_spec = wrapped.spec.clone();
        let spec = oort_tools::CommandPtySpec {
            session_id: self.session_id.clone(),
            root: String::new(),
            tool_call_id: None,
            command_display,
            program: wrapped_spec.program,
            args: wrapped_spec.args,
            cwd: wrapped_spec.cwd,
            env: wrapped_spec.env.into_iter().collect(),
            cols: 120,
            rows: 36,
            sandbox_driver: oort_tools::sandboxing::driver_name(prepared.as_ref()),
            output_byte_limit: req.output_byte_limit.map(|n| n as usize),
            origin: oort_tools::CommandOrigin::Acp,
            remote: None,
        };
        match self.terminals.spawn_command(spec) {
            Ok(term) => {
                let term_id = term.info().term_id;
                let mgr = Arc::clone(&self.terminals);
                let tid = term_id.clone();
                tokio::spawn(async move {
                    let _ = mgr.wait_for_exit(&tid).await;
                    drop(wrapped);
                });
                req.respond(term_id);
            }
            Err(e) => {
                drop(wrapped);
                req.fail(e.to_string());
            }
        }
    }

    pub(super) fn external_exit_status(
        st: oort_tools::CommandExitStatus,
    ) -> ExternalTerminalExitStatus {
        ExternalTerminalExitStatus {
            exit_code: st.exit_code.filter(|&c| c >= 0).map(|c| c as u32),
            signal: st.signal,
        }
    }

    pub(super) fn handle_terminal_output(&self, req: ExternalTerminalOutputRequest) {
        let tid = req.terminal_id.clone();
        let Some(term) = self.terminals.get(&tid) else {
            req.fail(format!("unknown terminal `{tid}`"));
            return;
        };
        if term.info().session_id != self.session_id {
            req.fail(format!("terminal `{tid}` does not belong to this session"));
            return;
        }
        let (output, truncated, exit) = term.command_output(None);
        req.respond(ExternalTerminalOutput {
            output,
            truncated,
            exit_status: exit.map(Self::external_exit_status),
        });
    }

    pub(super) fn handle_terminal_wait_for_exit(&self, req: ExternalTerminalWaitForExitRequest) {
        let tid = req.terminal_id.clone();
        let Some(term) = self.terminals.get(&tid) else {
            req.fail(format!("unknown terminal `{tid}`"));
            return;
        };
        if term.info().session_id != self.session_id {
            req.fail(format!("terminal `{tid}` does not belong to this session"));
            return;
        }
        let terminals = Arc::clone(&self.terminals);
        tokio::spawn(async move {
            match terminals.wait_for_exit(&tid).await {
                Some(st) => req.respond(Self::external_exit_status(st)),
                None => req.fail(format!("terminal `{tid}` closed")),
            }
        });
    }

    pub(super) fn handle_terminal_kill(&self, req: ExternalTerminalKillRequest) {
        let tid = req.terminal_id.clone();
        let Some(term) = self.terminals.get(&tid) else {
            req.fail(format!("unknown terminal `{tid}`"));
            return;
        };
        if term.info().session_id != self.session_id {
            req.fail(format!("terminal `{tid}` does not belong to this session"));
            return;
        }
        let _ = self.terminals.kill_command(&tid, false);
        req.respond();
    }

    pub(super) fn handle_terminal_release(&self, req: ExternalTerminalReleaseRequest) {
        let tid = req.terminal_id.clone();
        let Some(term) = self.terminals.get(&tid) else {
            req.fail(format!("unknown terminal `{tid}`"));
            return;
        };
        if term.info().session_id != self.session_id {
            req.fail(format!("terminal `{tid}` does not belong to this session"));
            return;
        }
        let _ = self.terminals.release(&tid, true);
        req.respond();
    }

    pub(super) async fn emit(&self, event: AgentEvent) {
        let _ = self.events.send(event).await;
    }

    pub(super) async fn commit(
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

    /// Resolves a session-level pending elicitation (answered, declined, or cancelled),
    /// committing its `ToolResult` and returning the session phase to `Idle`.
    pub(super) async fn resolve_pending_elicitation(
        &self,
        pending: PendingElicitation,
        action: ExternalElicitationAction,
        shown: String,
        declined: bool,
        state: &mut AgentState,
        journal: &mut SessionJournal,
    ) -> Result<(), RunError> {
        pending.request.respond(action);
        let result = ToolResult {
            images: Vec::new(),
            tool_call_id: pending.call.id.clone(),
            name: Some(pending.call.name.clone()),
            content: shown,
            is_error: declined,
            ui_call: None,
        };
        state.append_external(Message::new(
            Role::Tool,
            vec![ContentPart::ToolResult(result.clone())],
        ));
        state.phase = Phase::Idle;
        self.commit(journal, state).await?;
        self.emit(AgentEvent::ToolFinished { result }).await;
        self.emit(AgentEvent::PhaseChanged {
            phase: PhaseKind::Idle,
        })
        .await;
        Ok(())
    }

    /// Records input the agent took mid-turn (`steer`) as user messages right away so they appear
    /// in the chat immediately, even while an async elicitation or tool is open.
    pub(super) async fn land_steers(
        &self,
        tb: &mut TurnState,
        state: &mut AgentState,
        journal: &mut SessionJournal,
    ) -> Result<(), RunError> {
        if tb.steered.is_empty() {
            return Ok(());
        }
        tb.flush(self, state, journal, vec![]).await?;
        let steered = std::mem::take(&mut tb.steered);
        let texts: Vec<String> = steered.iter().map(Message::text).collect();
        for m in steered {
            state.append_external(m);
        }
        state.phase = tb.phase();
        self.commit(journal, state).await?;
        tb.committed_any = true;
        for text in texts {
            self.emit(AgentEvent::SteerInjected { text }).await;
        }
        Ok(())
    }

    /// Shows a request that needs the user as a card: a permission as an approval of its tool
    /// call, an elicitation as an `ask_user` call. The turn waits in `AwaitingApproval`.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn ask(
        &self,
        asked: Asked,
        agent_name: &str,
        tb: &mut TurnState,
        state: &mut AgentState,
        journal: &mut SessionJournal,
        pending: &mut Option<(String, ExternalPermissionRequest)>,
        eliciting: &mut Option<(ToolCall, ExternalElicitationRequest)>,
        writing: &mut Option<(ToolCall, ExternalFsWriteRequest)>,
    ) -> Result<(), RunError> {
        // The request moves through by value: a reference held across an await would need
        // `Sync`, which the responders are not.
        let (call, decision, asked) = match asked {
            Asked::Permission(p) => {
                let call = tb.ensure_call(self, &p.tool_call, state, journal).await?;
                let shown = tb.view(&p.tool_call);
                self.runtime
                    .set_preview(&self.session_id, &call.id, preview(&shown, &p.options));
                let reason = format!("{agent_name} asks for permission");
                (
                    call,
                    ToolDecision::NeedHumanApproval { reason },
                    Asked::Permission(p),
                )
            }
            Asked::Elicitation(e) => {
                let call = tb.elicitation_call(&e);
                tb.flush(self, state, journal, vec![call.clone()]).await?;
                self.emit(AgentEvent::ToolStarted { call: call.clone() })
                    .await;
                let reason = format!("{agent_name} asks for input");
                (
                    call,
                    ToolDecision::NeedUserInput { reason },
                    Asked::Elicitation(e),
                )
            }
            Asked::FsWrite(w) => {
                let call = tb.fs_write_call(&w.path, &w.content);
                tb.flush(self, state, journal, vec![call.clone()]).await?;
                self.emit(AgentEvent::ToolStarted { call: call.clone() })
                    .await;
                let preview = self.fs_write_preview(&w.path, &w.content).await;
                self.runtime
                    .set_preview(&self.session_id, &call.id, preview);
                let reason = format!("{agent_name} asks to write a file");
                (
                    call,
                    ToolDecision::NeedHumanApproval { reason },
                    Asked::FsWrite(w),
                )
            }
        };
        tb.set_awaiting(call.clone(), decision);
        state.phase = tb.phase();
        self.commit(journal, state).await?;
        self.emit(AgentEvent::ApprovalRequired {
            calls: vec![call.clone()],
        })
        .await;
        self.emit(AgentEvent::PhaseChanged {
            phase: PhaseKind::AwaitingApproval,
        })
        .await;
        match asked {
            Asked::Permission(p) => *pending = Some((call.id, *p)),
            Asked::Elicitation(e) => *eliciting = Some((call, e)),
            Asked::FsWrite(w) => *writing = Some((call, w)),
        }
        Ok(())
    }

    /// Cancels the active turn on the external session; a pending permission is answered
    /// `cancelled`.
    pub(super) async fn stop(
        &self,
        session: &dyn ExternalSession,
        pending: &mut Option<(String, ExternalPermissionRequest)>,
        state: &mut AgentState,
        journal: &mut SessionJournal,
        tb: &mut TurnState,
    ) -> Result<(), RunError> {
        let _ = session.cancel().await;
        if let Some((call_id, p)) = pending.take() {
            p.respond(ExternalPermissionOutcome::Cancelled);
            self.runtime.clear_preview(&self.session_id);
            tb.clear_awaiting(&call_id);
            state.phase = tb.phase();
            self.commit(journal, state).await?;
        }
        Ok(())
    }

    pub(super) async fn publish_state(&self, conn: &LiveConn) {
        let s = conn.snapshot();
        let available = s.modes.iter().flat_map(|m| &m.available_modes);
        // The same shape as these fields have in the session's snapshot.
        let payload = json!({
            "agent_id": conn.agent_id,
            "agent_name": conn.agent_name,
            "acp_session_id": conn.acp_session_id,
            "mode": s.modes.as_ref().map(|m| &m.current_mode_id),
            "modes": available
                .map(|m| json!({ "id": m.id, "name": m.name, "description": m.description }))
                .collect::<Vec<_>>(),
            "commands": s.commands,
            "goal": s.goal,
            "goal_capability": s.goal_capability,
            "rate_limits": s.rate_limits,
        });
        self.emit(AgentEvent::AcpStateUpdated { state: payload })
            .await;
    }

    pub(super) async fn apply(
        &self,
        conn: &LiveConn,
        update: ExternalUpdate,
        state: &mut AgentState,
        journal: &mut SessionJournal,
        tb: &mut TurnState,
    ) -> Result<(), RunError> {
        // The agent goes on: a retry or startup it reported is over.
        if tb.waiting && starts_turn(&update) {
            tb.waiting = false;
            self.emit(AgentEvent::Waiting { info: None }).await;
        }
        match update {
            ExternalUpdate::AgentThoughtDelta(t) => {
                // Thinking after text starts a new answer (e.g. a steer or a retried stream cut
                // the last one off): keep the earlier text a message of its own, so it is neither
                // glued onto the next answer nor shown after this thought.
                if !tb.text.is_empty() {
                    tb.flush(self, state, journal, vec![]).await?;
                }
                tb.thought(self, state, &t).await;
            }
            ExternalUpdate::AgentTextDelta(t) => {
                tb.say(self, state, &t).await;
            }
            ExternalUpdate::AgentImage {
                mime_type,
                data_base64,
            } => {
                if let Some(part) = self.store_image(&mime_type, &data_base64).await {
                    tb.end_thinking(self).await;
                    tb.images.push(part);
                }
            }
            ExternalUpdate::ToolCall(mut u) => {
                let id = u.id.clone();
                // A later card of a subagent whose session exists already says which it is
                // (the session's lineage names only its first card).
                if u.name
                    .as_deref()
                    .is_some_and(|n| n.starts_with("codex_subagent:"))
                    && let Some(Value::Object(args)) = u.raw_input.as_mut()
                    && let Some(child) = args.get("agentThreadId").and_then(Value::as_str)
                    && let Some(sid) = self.shadows.session_of(child).await
                {
                    args.insert("subSessionId".into(), Value::String(sid));
                }
                tb.tool_call(self, u, state, journal).await?;
                self.shadows.note_card(&id, tb).await;
            }
            ExternalUpdate::ToolCallUpdate(u) => {
                let id = u.id.clone();
                tb.tool_update(self, u, state, journal).await?;
                self.shadows.note_card(&id, tb).await;
            }
            ExternalUpdate::Subagent { child_id, event } => {
                self.shadows
                    .apply(self, &conn.agent_name, child_id, *event)
                    .await?;
            }
            ExternalUpdate::Plan(entries) => {
                let steps: Vec<PlanStep> = entries
                    .iter()
                    .enumerate()
                    .map(|(i, e)| PlanStep {
                        id: format!("{}", i + 1),
                        title: e.content.clone(),
                        status: match e.status {
                            ExternalPlanStatus::Completed => PlanStatus::Done,
                            ExternalPlanStatus::InProgress => PlanStatus::InProgress,
                            ExternalPlanStatus::Pending => PlanStatus::Pending,
                        },
                    })
                    .collect();
                tb.plan = Some(steps.clone());
                self.emit(AgentEvent::PlanUpdated { steps }).await;
            }
            u @ (ExternalUpdate::CurrentMode(_)
            | ExternalUpdate::AvailableCommands(_)
            | ExternalUpdate::ConfigOptions(_)
            | ExternalUpdate::RateLimits(_))
                if conn.apply_update(&u) =>
            {
                if let ExternalUpdate::AvailableCommands(commands) = &u {
                    runtime::remember_commands(&self.registry, &conn.agent_id, commands).await;
                }
                if let ExternalUpdate::ConfigOptions(_) = &u {
                    runtime::remember_config(
                        &self.registry,
                        &conn.agent_id,
                        &conn.snapshot().config,
                    )
                    .await;
                }
                if let ExternalUpdate::CurrentMode(mode) = &u {
                    let _ = self
                        .registry
                        .acp_agents
                        .set_acp_mode(&self.session_id, Some(mode))
                        .await;
                }
                self.publish_state(conn).await;
            }
            u @ (ExternalUpdate::Usage(_) | ExternalUpdate::SessionInfo(_)) => {
                let goal_changed = conn.apply_update(&u);
                let change =
                    runtime::record_info(&self.registry, &self.session_id, &u, Some(&mut tb.cost))
                        .await;
                if let Some(title) = change.title {
                    crate::title::publish(&self.hub, &self.session_id, &title);
                }
                if change.usage || goal_changed {
                    self.publish_state(conn).await;
                }
            }
            // The agent's own context compaction shows like Oort's (#183); Oort's history is
            // not summarized, so the event points at its end.
            ExternalUpdate::CompactionStarted => self.emit(AgentEvent::CompactionStarted).await,
            ExternalUpdate::Notice(n) => self.notice(n, state, tb).await,
            ExternalUpdate::Compacted => {
                tb.flush(self, state, journal, Vec::new()).await?;
                self.emit(AgentEvent::Compacted {
                    up_to_index: state.messages().len(),
                    epoch: 0,
                })
                .await;
            }
            _ => {}
        }
        Ok(())
    }

    /// Shows a notice: a retry or a starting MCP server as the thread's waiting status, anything
    /// else as a record between the messages.
    async fn notice(&self, notice: ExternalNotice, state: &AgentState, tb: &mut TurnState) {
        let (kind, target) = match notice {
            ExternalNotice::Retrying(why) => (WaitingKind::Retrying, why),
            ExternalNotice::McpStartup { name, done: false } => (WaitingKind::StartingMcp, name),
            ExternalNotice::McpStartup { done: true, .. } => {
                // Also when it started between turns, with another `TurnState`.
                tb.waiting = false;
                return self.emit(AgentEvent::Waiting { info: None }).await;
            }
            ExternalNotice::Info(message) => {
                return self.record(NoticeLevel::Info, message, state, tb).await;
            }
            ExternalNotice::Warning(message) => {
                return self.record(NoticeLevel::Warning, message, state, tb).await;
            }
        };
        tb.waiting = true;
        let info = WaitingInfo {
            kind,
            target: (!target.is_empty()).then_some(target),
        };
        self.emit(AgentEvent::Waiting { info: Some(info) }).await;
    }

    /// Stores a notice for the chat to show where it came up, then sends it to whoever watches.
    async fn record(
        &self,
        level: NoticeLevel,
        message: String,
        state: &AgentState,
        tb: &TurnState,
    ) {
        if message.trim().is_empty() {
            return;
        }
        // While the agent is writing, its message is the next one to be stored.
        let next = state.messages().len() as i64;
        let notice = SessionNotice {
            id: crate::new_id(),
            after_seq: if tb.is_writing() { next } else { next - 1 },
            kind: SessionNotice::NOTICE.into(),
            level,
            message: clip(message),
            meta: None,
            created_at: crate::now_ms(),
        };
        let event = crate::notices::record(&*self.store, &self.session_id, notice).await;
        self.emit(event).await;
    }

    /// Keeps an image the agent sent in the attachment store (history holds references only).
    pub(super) async fn store_image(&self, mime: &str, data: &str) -> Option<ContentPart> {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data.trim())
            .ok()?;
        let ext = match mime {
            "image/jpeg" | "image/jpg" => "jpg",
            "image/webp" => "webp",
            "image/gif" => "gif",
            _ => "png",
        };
        let saved = self
            .registry
            .attachments
            .save_deliverable(oort_storage::attachments::NewDeliverable {
                session_id: self.session_id.clone(),
                bytes,
                filename: format!("agent-image.{ext}"),
                source_path: None,
            })
            .await;
        match saved {
            Ok(a) if a.mime_type.starts_with("image/") => Some(ContentPart::Image {
                source: ImageSource::Attachment {
                    attachment_id: a.id,
                    media_type: a.mime_type,
                    filename: a.filename,
                    width: a.width,
                    height: a.height,
                },
            }),
            Ok(_) => None,
            Err(e) => {
                tracing::warn!(session = %self.session_id, error = %e, "agent image not stored");
                None
            }
        }
    }

    /// Rewrites Markdown links and images that point at local files (`/abs/x.png`,
    /// `file:///abs/x.png`, `/outside/main.go`) to attachments holding a read-only copy.
    ///
    /// Images are always localized so the browser can render them. Non-image text/source links
    /// inside the session's workspace are kept as paths so the Workspace Workbench can open them
    /// live; out-of-workspace text/source files are snapshotted as attachments so clicking them
    /// opens an in-app code preview instead of a dead URL.
    pub(super) async fn localize_files(&self, text: &str) -> String {
        let targets = local_file_targets(text);
        if targets.is_empty() {
            return text.to_string();
        }
        let ws_root = self
            .lineage
            .worktree
            .as_ref()
            .map(|w| w.path.as_str())
            .or(self.lineage.workspace_root.as_deref());
        let ws_canon = match ws_root {
            Some(r) => tokio::fs::canonicalize(r)
                .await
                .ok()
                .or_else(|| Some(std::path::PathBuf::from(r))),
            None => None,
        };
        let mut out = String::with_capacity(text.len());
        let mut at = 0;
        let mut stored: BTreeMap<(bool, String), Option<String>> = BTreeMap::new();
        for target in targets {
            let key = (target.is_image, target.path.clone());
            if !stored.contains_key(&key) {
                let id = if target.is_image {
                    self.store_local_image(&target.path).await
                } else if Self::is_inside_workspace(&target.path, ws_canon.as_deref()).await {
                    None
                } else {
                    self.store_local_text_file(&target.path).await
                };
                stored.insert(key.clone(), id);
            }
            if let Some(Some(id)) = stored.get(&key) {
                out.push_str(&text[at..target.range.start]);
                if let Some(line) = target.line
                    && !target.is_image
                {
                    out.push_str(&format!("/api/attachments/{id}?inline=1#L{line}"));
                } else {
                    out.push_str(&format!("/api/attachments/{id}?inline=1"));
                }
                at = target.range.end;
            }
        }
        out.push_str(&text[at..]);
        out
    }

    async fn is_inside_workspace(path: &str, ws_canon: Option<&std::path::Path>) -> bool {
        let Some(root) = ws_canon else {
            return false;
        };
        let candidate = tokio::fs::canonicalize(path)
            .await
            .unwrap_or_else(|_| std::path::PathBuf::from(path));
        candidate.starts_with(root)
    }

    pub(super) async fn store_local_text_file(&self, path: &str) -> Option<String> {
        const MAX: u64 = 2 * 1024 * 1024;
        let meta = tokio::fs::metadata(path).await.ok()?;
        if !meta.is_file() || meta.len() == 0 || meta.len() > MAX {
            return None;
        }
        let bytes = tokio::fs::read(path).await.ok()?;
        if bytes.contains(&0) || std::str::from_utf8(&bytes).is_err() {
            return None;
        }
        let filename = std::path::Path::new(path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file.txt".into());
        match self
            .registry
            .attachments
            .save_deliverable(oort_storage::attachments::NewDeliverable {
                session_id: self.session_id.clone(),
                bytes,
                filename,
                source_path: Some(path.to_string()),
            })
            .await
        {
            Ok(a) => Some(a.id),
            Err(e) => {
                tracing::warn!(session = %self.session_id, error = %e, "local agent file not stored");
                None
            }
        }
    }

    pub(super) async fn store_local_image(&self, path: &str) -> Option<String> {
        const MAX: u64 = 20 * 1024 * 1024;
        let meta = tokio::fs::metadata(path).await.ok()?;
        if !meta.is_file() || meta.len() > MAX {
            return None;
        }
        let bytes = tokio::fs::read(path).await.ok()?;
        let filename = std::path::Path::new(path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "agent-image".into());
        match self
            .registry
            .attachments
            .save_deliverable(oort_storage::attachments::NewDeliverable {
                session_id: self.session_id.clone(),
                bytes,
                filename,
                source_path: Some(path.to_string()),
            })
            .await
        {
            Ok(a) if a.mime_type.starts_with("image/") => Some(a.id),
            Ok(_) => None,
            Err(e) => {
                tracing::warn!(session = %self.session_id, error = %e, "local agent image not stored");
                None
            }
        }
    }

    /// Stores the images of a finished tool call (inline base64 blocks and, for local stdio
    /// agents, local image paths in `locations` or output) and returns their attachment references.
    pub(super) async fn tool_images(
        &self,
        c: &ExternalToolCall,
        local_files: bool,
        rendered: &str,
    ) -> Vec<String> {
        let mut refs = Vec::new();
        for item in &c.content {
            let ExternalToolContent::Image {
                mime_type,
                data_base64,
            } = item
            else {
                continue;
            };
            let Some(ContentPart::Image {
                source: ImageSource::Attachment { attachment_id, .. },
            }) = self.store_image(mime_type, data_base64).await
            else {
                continue;
            };
            if let Some(line) = self.attachment_reference(&attachment_id).await {
                refs.push(line);
            }
        }
        if local_files {
            for path in tool_local_image_paths(c, rendered) {
                let Some(attachment_id) = self.store_local_image(&path).await else {
                    continue;
                };
                if let Some(line) = self.attachment_reference(&attachment_id).await {
                    refs.push(line);
                }
            }
        }
        refs
    }

    async fn attachment_reference(&self, attachment_id: &str) -> Option<String> {
        let a = self
            .registry
            .attachments
            .get_attachment(attachment_id)
            .await
            .ok()??;
        let json = serde_json::to_string(&crate::deliverables::Delivered::from(a)).ok()?;
        Some(format!(
            "{}{json}{}",
            crate::deliverables::REFERENCE_OPEN,
            crate::deliverables::REFERENCE_CLOSE
        ))
    }

    /// An attachment's bytes and MIME type.
    pub(in crate::external_agent) async fn attachment(
        &self,
        id: &str,
    ) -> Option<(Vec<u8>, String)> {
        let a = self.registry.attachments.get_attachment(id).await.ok()??;
        let bytes = self.registry.attachments.read_attachment(&a).await.ok()?;
        Some((bytes, a.mime_type))
    }

    /// A readable title from the first message (no LLM call: the agent is not ours to use),
    /// then, in the background, the agent's own title when its backend makes one (#181).
    pub(super) async fn title(&self, state: &AgentState, session: &Arc<dyn ExternalSession>) {
        if self.title_source != TitleSource::Default {
            return;
        }
        let Some((user, _)) = crate::title::opening(state) else {
            return;
        };
        let user = self.registry.stickers.title_user(user).await;
        if let Some(t) = crate::title::fallback(&user)
            && matches!(
                self.store.set_provisional_title(&self.session_id, &t).await,
                Ok(true)
            )
        {
            crate::title::publish(&self.hub, &self.session_id, &t);
        }
        let session = Arc::clone(session);
        let registry = Arc::clone(&self.registry);
        let hub = Arc::clone(&self.hub);
        let id = self.session_id.clone();
        tokio::spawn(async move {
            let title = match session.generate_title(&user).await {
                Ok(Some(t)) => t,
                Ok(None) => return,
                Err(e) => {
                    tracing::debug!(session = %id, error = %e, "agent title not generated");
                    return;
                }
            };
            // Not over a title the user chose meanwhile (the store checks `title_source`).
            if matches!(
                registry.acp_agents.set_agent_title(&id, &title).await,
                Ok(true)
            ) {
                crate::title::publish(&hub, &id, &title);
                if let Err(e) = session.set_title(&title).await {
                    tracing::debug!(session = %id, error = %e, "agent thread not renamed");
                }
            }
        });
    }
}
