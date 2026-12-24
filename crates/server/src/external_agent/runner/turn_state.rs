use std::collections::BTreeMap;
use std::path::Path;

use oort_agent::{AgentEvent, AgentState, Phase};
use oort_llm::{ContentPart, Message, Role, ToolCall, ToolResult};

use super::*;

pub(super) struct TurnState {
    pub(super) turn: u32,
    pub(super) thinking: String,
    pub(super) thinking_since: Option<Instant>,
    pub(super) thinking_block: Option<String>,
    pub(super) thinking_ended: bool,
    pub(super) text: String,
    /// Images the agent sent in its message (stored attachments), committed with the text.
    pub(super) images: Vec<ContentPart>,
    /// Whether paths in the agent's text are on this machine (a local, unsandboxed agent).
    pub(super) local_files: bool,
    /// Committed calls without a result.
    pub(super) open: Vec<ToolCall>,
    /// Active calls waiting for user approval or input (kept across tool calls and flushes).
    pub(super) awaiting: BTreeMap<String, (ToolCall, ToolDecision)>,
    /// External tool call id → (Oort call id, merged state, characters already streamed).
    pub(super) calls: BTreeMap<String, (String, ExternalToolCall, usize)>,
    /// External tool call id → agent-owned terminal output from `_meta` (#133).
    pub(super) terms: BTreeMap<String, AgentTerm>,
    pub(super) plan: Option<Vec<PlanStep>>,
    pub(super) committed_any: bool,
    /// Input the agent took mid-turn, recorded once no call is open.
    pub(super) steered: Vec<Message>,
    /// USD the agent's reported cost grew by during the turn, booked with the turn's tokens when
    /// it ends (#144).
    pub(super) cost: f64,
    /// A transient status (a retry, an MCP server starting) is shown until the agent goes on.
    pub(super) waiting: bool,
}

impl TurnState {
    pub(super) fn new(turn: u32) -> Self {
        Self {
            turn,
            thinking: String::new(),
            thinking_since: None,
            thinking_block: None,
            thinking_ended: false,
            text: String::new(),
            images: Vec::new(),
            local_files: false,
            open: Vec::new(),
            awaiting: BTreeMap::new(),
            calls: BTreeMap::new(),
            terms: BTreeMap::new(),
            plan: None,
            committed_any: false,
            steered: Vec::new(),
            cost: 0.0,
            waiting: false,
        }
    }

    pub(super) fn set_awaiting(&mut self, call: ToolCall, decision: ToolDecision) {
        self.awaiting.insert(call.id.clone(), (call, decision));
    }

    pub(super) fn clear_awaiting(&mut self, call_id: &str) {
        self.awaiting.remove(call_id);
    }

    pub(super) fn phase(&self) -> Phase {
        if !self.awaiting.is_empty() {
            let mut calls = self.open.clone();
            let mut decisions = BTreeMap::new();
            for c in &calls {
                let d = self
                    .awaiting
                    .get(&c.id)
                    .map(|(_, d)| d.clone())
                    .unwrap_or(ToolDecision::Approve);
                decisions.insert(c.id.clone(), d);
            }
            for (id, (call, d)) in &self.awaiting {
                if !decisions.contains_key(id) {
                    calls.push(call.clone());
                    decisions.insert(id.clone(), d.clone());
                }
            }
            Phase::AwaitingApproval { calls, decisions }
        } else if self.open.is_empty() {
            Phase::Ready
        } else {
            Phase::ToolsPending {
                calls: self.open.clone(),
            }
        }
    }

    pub(super) async fn thought(&mut self, r: &Runner, state: &AgentState, delta: &str) {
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

    pub(super) async fn end_thinking(&mut self, r: &Runner) {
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

    pub(super) async fn say(&mut self, r: &Runner, state: &AgentState, delta: &str) {
        self.end_thinking(r).await;
        self.text.push_str(delta);
        r.emit(AgentEvent::TextDelta {
            step_index: self.turn,
            block_id: format!("{}:text", state.messages().len()),
            delta: delta.to_string(),
        })
        .await;
    }

    /// Whether part of the next assistant message is here and not stored yet.
    pub(super) fn is_writing(&self) -> bool {
        !(self.thinking.is_empty() && self.text.is_empty() && self.images.is_empty())
    }

    /// Commits the buffered thinking and text, with `calls`, as one assistant message.
    pub(super) async fn flush(
        &mut self,
        r: &Runner,
        state: &mut AgentState,
        journal: &mut SessionJournal,
        calls: Vec<ToolCall>,
    ) -> Result<(), RunError> {
        if !self.is_writing() && calls.is_empty() {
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
            let mut text = std::mem::take(&mut self.text);
            if self.local_files {
                text = r.localize_files(&text).await;
            }
            parts.push(ContentPart::text(text));
        }
        parts.append(&mut self.images);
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

    pub(super) fn oort_id(&self, external_id: &str) -> String {
        let clean: String = external_id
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

    /// The Oort call for an external tool call, committing it first if the agent had not announced
    /// it.
    pub(super) async fn ensure_call(
        &mut self,
        r: &Runner,
        u: &ExternalToolCallUpdate,
        state: &mut AgentState,
        journal: &mut SessionJournal,
    ) -> Result<ToolCall, RunError> {
        let key = u.id.clone();
        if !self.calls.contains_key(&key) {
            let mut start = u.clone();
            start.status = Some(ExternalToolStatus::Pending);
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
    pub(super) fn view(&self, u: &ExternalToolCallUpdate) -> ExternalToolCall {
        match self.calls.get(&u.id) {
            Some((_, known, _)) => {
                let mut c = known.clone();
                c.apply_update(u.clone());
                c
            }
            None => ExternalToolCall::from_update(u),
        }
    }

    pub(super) async fn tool_call(
        &mut self,
        r: &Runner,
        u: ExternalToolCallUpdate,
        state: &mut AgentState,
        journal: &mut SessionJournal,
    ) -> Result<(), RunError> {
        if self.calls.contains_key(&u.id) {
            self.update_known(r, u, state, journal).await
        } else {
            self.start_call(r, u, state, journal).await
        }
    }

    pub(super) async fn tool_update(
        &mut self,
        r: &Runner,
        u: ExternalToolCallUpdate,
        state: &mut AgentState,
        journal: &mut SessionJournal,
    ) -> Result<(), RunError> {
        // An update for a call that was never announced starts it.
        self.tool_call(r, u, state, journal).await
    }

    pub(super) async fn start_call(
        &mut self,
        r: &Runner,
        u: ExternalToolCallUpdate,
        state: &mut AgentState,
        journal: &mut SessionJournal,
    ) -> Result<(), RunError> {
        let key = u.id.clone();
        let meta = u.meta.clone();
        let info = ExternalToolCall::from_update(&u);
        let id = self.oort_id(&key);
        let call = ToolCall::new(&id, call_name(&info), call_args(&info));
        let terminal = is_terminal(&info);
        let chunk = self
            .terms
            .entry(key.clone())
            .or_default()
            .absorb(meta.as_ref());
        agent_term::bind_managed(&r.terminals, &r.session_id, &info, &id);
        self.calls.insert(key.clone(), (id.clone(), info, 0));
        self.flush(r, state, journal, vec![call.clone()]).await?;
        r.emit(AgentEvent::ToolStarted { call }).await;
        stream_chunk(r, &id, chunk).await;
        if terminal {
            self.finish_call(r, &key, state, journal).await?;
        }
        Ok(())
    }

    pub(super) async fn update_known(
        &mut self,
        r: &Runner,
        u: ExternalToolCallUpdate,
        state: &mut AgentState,
        journal: &mut SessionJournal,
    ) -> Result<(), RunError> {
        let key = u.id.clone();
        let Some(entry) = self.calls.get_mut(&key) else {
            return Ok(());
        };
        let chunk = self
            .terms
            .entry(key.clone())
            .or_default()
            .absorb(u.meta.as_ref());
        entry.1.apply_update(u);
        agent_term::bind_managed(&r.terminals, &r.session_id, &entry.1, &entry.0);
        stream_chunk(r, &entry.0, chunk).await;
        if is_terminal(&entry.1) {
            return self.finish_call(r, &key, state, journal).await;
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

    pub(super) async fn finish_call(
        &mut self,
        r: &Runner,
        external_id: &str,
        state: &mut AgentState,
        journal: &mut SessionJournal,
    ) -> Result<(), RunError> {
        let Some((id, info, _)) = self.calls.get(external_id).cloned() else {
            return Ok(());
        };
        let Some(call) = self.open.iter().find(|c| c.id == id).cloned() else {
            return Ok(());
        };
        // Text said while the call ran belongs before its result (its block id says so).
        self.flush(r, state, journal, vec![]).await?;
        let failed = info.status == ExternalToolStatus::Failed;
        let mut content = clip(agent_term::result_text(
            render_blocks(&info),
            self.terms.get(external_id),
            &r.terminals,
            &r.session_id,
            &info,
        ));
        // Images in the result are kept as files and referenced, like MCP tool results.
        for line in r.tool_images(&info, self.local_files, &content).await {
            if !content.is_empty() {
                content.push('\n');
            }
            content.push_str(&line);
        }
        if content.is_empty() {
            content = if failed {
                "failed".into()
            } else {
                "completed".into()
            };
        }
        // A display call made through the internal MCP bridge: its result names the bridge's
        // call id, under which the bridge kept the canonical arguments the chat renders.
        let ui_call = if failed {
            None
        } else {
            bridge_call_id(&content).and_then(|c| r.runtime.take_ui_call(&r.session_id, c))
        };
        let result = ToolResult {
            images: Vec::new(),
            tool_call_id: id.clone(),
            name: Some(call.name.clone()),
            content,
            is_error: failed,
            ui_call,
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

    /// The call that shows an `fs/write_text_file` waiting for approval.
    pub(super) fn fs_write_call(&mut self, path: &Path, content: &str) -> ToolCall {
        let n = self.calls.len() + self.open.len();
        let id = format!("acp{}_fswrite_{n}", self.turn);
        let path_str = path.display().to_string();
        let preview: String = content.chars().take(4000).collect();
        ToolCall::new(
            &id,
            "fs/write_text_file",
            json!({
                "path": path_str,
                "content": preview,
                "bytes": content.len(),
                "acp_locations": [{ "path": path_str }],
            }),
        )
    }

    /// The `ask_user` call that shows an elicitation request. Its arguments carry the request
    /// (`elicitation`), which the card renders as a form or a link.
    pub(super) fn elicitation_call(&mut self, e: &ExternalElicitationRequest) -> ToolCall {
        let n = self.calls.len() + self.open.len();
        let id = format!("acp{}_elicit_{n}", self.turn);
        let elicitation = match &e.mode {
            ExternalElicitationMode::Form { requested_schema } => json!({
                "mode": "form",
                "schema": requested_schema,
            }),
            ExternalElicitationMode::Url { url } => json!({ "mode": "url", "url": url }),
            ExternalElicitationMode::Other(other) => {
                json!({ "mode": other.get("mode").cloned() })
            }
        };
        ToolCall::new(
            &id,
            "ask_user",
            json!({ "question": e.message, "kind": "text", "elicitation": elicitation }),
        )
    }

    /// Commits the user's answer to an elicitation as the `ask_user` call's result.
    pub(super) async fn answer_call(
        &mut self,
        r: &Runner,
        call: &ToolCall,
        shown: String,
        declined: bool,
        state: &mut AgentState,
        journal: &mut SessionJournal,
    ) -> Result<(), RunError> {
        let result = ToolResult {
            images: Vec::new(),
            tool_call_id: call.id.clone(),
            name: Some(call.name.clone()),
            content: shown,
            is_error: declined,
            ui_call: None,
        };
        state.append_external(Message::new(
            Role::Tool,
            vec![ContentPart::ToolResult(result.clone())],
        ));
        self.open.retain(|c| c.id != call.id);
        state.phase = self.phase();
        r.commit(journal, state).await?;
        self.committed_any = true;
        r.emit(AgentEvent::ToolFinished { result }).await;
        Ok(())
    }

    /// Ends the turn: open calls are interrupted, the plan and the remaining text committed.
    pub(super) async fn finish(
        &mut self,
        r: &Runner,
        state: &mut AgentState,
        journal: &mut SessionJournal,
    ) -> Result<(), RunError> {
        // Bridge calls whose result never came back are not rendered after the turn.
        r.runtime.clear_ui_calls(&r.session_id);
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
            state.phase = self.phase();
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
            state.phase = self.phase();
            r.commit(journal, state).await?;
            r.emit(AgentEvent::ToolFinished { result }).await;
        }
        self.flush(r, state, journal, vec![]).await
    }
}
