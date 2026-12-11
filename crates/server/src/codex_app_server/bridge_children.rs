//! Subagent threads of a `codex app-server` thread (#181).
//!
//! Codex streams a spawned subagent's thread over the same connection as its parent's. Each
//! child thread is registered when it is first seen (`thread/started` naming a known parent,
//! a `subAgentActivity` item, or a `collabAgentToolCall`), its notifications become
//! [`ExternalUpdate::Subagent`] events, and repeated activity items for one child keep updating
//! one tool call (the first activity item's) instead of adding a card each.
//!
//! The task a subagent was given comes from, in order: the v1 `collabAgentToolCall.prompt`, a
//! `userMessage` item on its thread, or (v2, which sends neither) the deliveries in its rollout
//! file; when none is readable, a placeholder says so.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use oort_codex_app_server::protocol::{ThreadItem, ThreadObject};
use oort_codex_app_server::rollout::{DeliveryKind, RolloutTail};
use serde_json::{Value, json};

use super::bridge_items::translate_item;
use crate::external_agent::events::{
    ExternalSubagentEvent, ExternalSubagentInfo, ExternalToolCallUpdate, ExternalToolContent,
    ExternalToolKind, ExternalToolStatus, ExternalUpdate,
};

/// Wraps a subagent event for the runner.
pub(super) fn wrap(child_id: &str, event: ExternalSubagentEvent) -> ExternalUpdate {
    ExternalUpdate::Subagent {
        child_id: child_id.to_string(),
        event: Box::new(event),
    }
}

#[derive(Default)]
struct Child {
    /// The thread that spawned it (the agent's or another subagent's).
    owner: String,
    /// The owner's tool call (external id) that shows it: the latest interaction's.
    call_id: Option<String>,
    /// That card was completed (or failed): the next interaction gets a card of its own.
    card_done: bool,
    label: Option<String>,
    role: Option<String>,
    model: Option<String>,
    rollout: Option<RolloutTail>,
    /// A rollout path was asked for with `thread/read`.
    path_requested: bool,
    /// Inputs it was given (v2 `started` / `interacted`) whose text is still to be shown.
    awaiting_prompt: usize,
    /// Deliveries read from its rollout and not shown yet: each input takes one, in order (the
    /// file may already hold a follow-up when the first input is handled).
    queued: VecDeque<String>,
    last_prompt: Option<String>,
    /// Its latest complete answer, the parent card's result once it is done.
    last_message: Option<String>,
    /// Answers (item ids) whose text came as deltas.
    streamed: BTreeSet<String>,
}

impl Child {
    fn info(&self) -> ExternalSubagentInfo {
        ExternalSubagentInfo {
            tool_call_id: self.call_id.clone(),
            parent_child_id: None,
            label: self.label.clone(),
            role: self.role.clone(),
            model: self.model.clone(),
        }
    }
}

/// The subagent threads under one root thread.
pub(crate) struct Children {
    root: String,
    map: BTreeMap<String, Child>,
    /// Activity and collab items already acted on (`item/started` and `item/completed` repeat).
    handled: BTreeSet<String>,
    /// Approval cards shown in the parent for a subagent's items: (child thread, item id).
    approvals: BTreeSet<(String, String)>,
}

impl Children {
    pub(crate) fn new(root: impl Into<String>) -> Self {
        Self {
            root: root.into(),
            map: BTreeMap::new(),
            handled: BTreeSet::new(),
            approvals: BTreeSet::new(),
        }
    }

    pub(crate) fn contains(&self, thread_id: &str) -> bool {
        self.map.contains_key(thread_id)
    }

    fn known(&self, thread_id: &str) -> bool {
        thread_id == self.root || self.contains(thread_id)
    }

    pub(crate) fn label(&self, thread_id: &str) -> Option<String> {
        let c = self.map.get(thread_id)?;
        Some(c.label.clone().unwrap_or_else(|| thread_id.to_string()))
    }

    /// Children whose rollout path must be looked up with `thread/read`.
    pub(crate) fn take_path_requests(&mut self) -> Vec<String> {
        self.map
            .iter_mut()
            .filter(|(_, c)| c.awaiting_prompt > 0 && c.rollout.is_none() && !c.path_requested)
            .map(|(id, c)| {
                c.path_requested = true;
                id.clone()
            })
            .collect()
    }

    fn linked(&self, child_id: &str) -> ExternalUpdate {
        let c = &self.map[child_id];
        let mut info = c.info();
        if c.owner != self.root {
            info.parent_child_id = Some(c.owner.clone());
        }
        wrap(child_id, ExternalSubagentEvent::Linked(info))
    }

    fn child(&mut self, id: &str, owner: &str) -> &mut Child {
        self.map.entry(id.to_string()).or_insert_with(|| Child {
            owner: owner.to_string(),
            ..Child::default()
        })
    }

    /// `thread/started` for a thread spawned by a known one.
    pub(crate) fn on_thread_started(&mut self, t: &ThreadObject) -> Vec<ExternalUpdate> {
        let parent = t.spawn_parent_id().map(str::to_string);
        if !self.contains(&t.id) && !parent.as_deref().is_some_and(|p| self.known(p)) {
            return Vec::new();
        }
        let owner = parent.unwrap_or_else(|| self.root.clone());
        let c = self.child(&t.id, &owner);
        if let Some(p) = t.path.as_deref().filter(|p| !p.is_empty())
            && c.rollout.is_none()
        {
            c.rollout = Some(RolloutTail::new(p));
        }
        if c.label.is_none() {
            c.label = t
                .agent_path()
                .map(str::to_string)
                .or_else(|| t.name.clone());
        }
        if c.role.is_none() {
            c.role = t.agent_role.clone();
        }
        vec![self.linked(&t.id)]
    }

    /// The rollout path `thread/read` found for `child_id` (or `None` when there is none).
    pub(crate) fn on_path(&mut self, child_id: &str, path: Option<String>) -> Vec<ExternalUpdate> {
        let Some(c) = self.map.get_mut(child_id) else {
            return Vec::new();
        };
        match path.filter(|p| !p.is_empty()) {
            Some(p) => {
                if c.rollout.is_none() {
                    c.rollout = Some(RolloutTail::new(p));
                }
                self.prompts(child_id, false)
            }
            // Nothing to wait for.
            None => self.prompts(child_id, true),
        }
    }

    /// Input found for a child that is waiting for it. With `settle` (nothing more will come), a
    /// child whose input cannot be read gets a placeholder instead.
    fn prompts(&mut self, child_id: &str, settle: bool) -> Vec<ExternalUpdate> {
        let Some(c) = self.map.get_mut(child_id) else {
            return Vec::new();
        };
        if c.awaiting_prompt == 0 {
            return Vec::new();
        }
        if let Some(tail) = c.rollout.as_mut() {
            match tail.read_new() {
                Ok(found) => {
                    for d in found {
                        if d.kind == DeliveryKind::FinalAnswer
                            || (d.author.is_some() && d.author == c.label)
                        {
                            continue;
                        }
                        c.queued.push_back(d.text.unwrap_or_else(|| {
                            format!(
                                "Delegated task to {} (content encrypted by Codex)",
                                c.label.as_deref().unwrap_or("subagent")
                            )
                        }));
                    }
                }
                Err(e) => {
                    tracing::debug!(path = %tail.path().display(), error = %e, "codex rollout not readable");
                }
            }
        }
        let mut texts = Vec::new();
        while c.awaiting_prompt > 0
            && let Some(t) = c.queued.pop_front()
        {
            c.awaiting_prompt -= 1;
            texts.push(t);
        }
        if settle {
            for _ in 0..std::mem::take(&mut c.awaiting_prompt) {
                texts.push(format!(
                    "Delegated task to {} (content unavailable)",
                    c.label.as_deref().unwrap_or("subagent")
                ));
            }
        }
        texts
            .into_iter()
            .filter_map(|t| self.prompt(child_id, t))
            .collect()
    }

    /// A prompt event, unless it repeats the child's last one.
    fn prompt(&mut self, child_id: &str, text: String) -> Option<ExternalUpdate> {
        let c = self.map.get_mut(child_id)?;
        if text.trim().is_empty() || c.last_prompt.as_deref() == Some(text.as_str()) {
            return None;
        }
        c.last_prompt = Some(text.clone());
        Some(wrap(child_id, ExternalSubagentEvent::Prompt(text)))
    }

    /// A subagent item on `owner`'s thread: the card update (in `owner`'s frame) followed by the
    /// child's own events. `None` when `item` is not about subagents.
    pub(crate) fn on_item(
        &mut self,
        owner: &str,
        item: &ThreadItem,
        completed: bool,
    ) -> Option<Vec<ExternalUpdate>> {
        match item {
            ThreadItem::SubAgentActivity {
                id,
                agent_path,
                agent_thread_id,
                kind,
                model,
                ..
            } if !agent_thread_id.is_empty() => Some(self.activity(
                owner,
                id,
                agent_path,
                agent_thread_id,
                kind,
                model,
                completed,
            )),
            ThreadItem::CollabToolCall {
                id,
                tool,
                receiver_thread_id,
                receiver_thread_ids,
                new_thread_id,
                prompt,
                model,
                ..
            } => {
                let mut receivers: Vec<&String> = receiver_thread_ids.iter().collect();
                receivers.extend(receiver_thread_id.iter());
                receivers.extend(new_thread_id.iter());
                receivers.sort();
                receivers.dedup();
                let mut out: Vec<ExternalUpdate> = translate_item(item.clone(), completed)
                    .into_iter()
                    .collect();
                let spawn = matches!(tool.as_str(), "spawn_agent" | "spawnAgent");
                let first = self.handled.insert(id.clone());
                for r in receivers {
                    let c = self.child(r, owner);
                    if spawn && c.call_id.is_none() {
                        c.call_id = Some(id.clone());
                    }
                    if c.model.is_none() {
                        c.model = model.clone();
                    }
                    out.push(self.linked(r));
                    if first && let Some(p) = prompt.as_ref() {
                        out.extend(self.prompt(r, p.clone()));
                    }
                }
                Some(out)
            }
            _ => None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn activity(
        &mut self,
        owner: &str,
        item_id: &str,
        agent_path: &str,
        child_id: &str,
        kind: &str,
        model: &Option<String>,
        completed: bool,
    ) -> Vec<ExternalUpdate> {
        let first = self.handled.insert(item_id.to_string());
        let c = self.child(child_id, owner);
        // Each interaction (`started` / `interacted` … `completed`) is one card: one already
        // finished keeps its result, and a later one, even in another turn, starts a new card.
        if first && c.card_done && kind != "completed" && kind != "interrupted" {
            c.call_id = None;
            c.card_done = false;
        }
        let call_id = c.call_id.get_or_insert_with(|| item_id.to_string()).clone();
        if !agent_path.is_empty() {
            c.label = Some(agent_path.to_string());
        }
        if model.is_some() {
            c.model = model.clone();
        }
        let status = match kind {
            "completed" => ExternalToolStatus::Completed,
            "interrupted" => ExternalToolStatus::Failed,
            _ => ExternalToolStatus::InProgress,
        };
        let content = match status {
            ExternalToolStatus::Completed => c
                .last_message
                .clone()
                .or_else(|| Some(format!("{kind}: {agent_path}"))),
            ExternalToolStatus::Failed => Some(format!("{kind}: {agent_path}")),
            _ => None,
        };
        if first && matches!(kind, "started" | "interacted") {
            c.awaiting_prompt += 1;
        }
        if completed && status != ExternalToolStatus::InProgress {
            c.card_done = true;
        }
        let label = c.label.clone().unwrap_or_else(|| child_id.to_string());
        let card = ExternalToolCallUpdate {
            id: call_id,
            title: Some(format!("Subagent: {label}")),
            name: Some("codex_subagent:activity".into()),
            kind: Some(ExternalToolKind::Other),
            status: Some(status),
            content: content.map(|t| vec![ExternalToolContent::Text(t)]),
            locations: None,
            raw_input: Some(json!({
                "tool": "agent",
                "agent": label,
                "model": c.model,
                "agentThreadId": child_id,
            })),
            raw_output: None,
            meta: None,
        };
        let mut out = vec![if completed {
            ExternalUpdate::ToolCallUpdate(card)
        } else {
            ExternalUpdate::ToolCall(card)
        }];
        out.push(self.linked(child_id));
        out.extend(self.prompts(child_id, false));
        out
    }

    /// A notification on a child's thread, as the child's events (already wrapped).
    pub(crate) fn on_child_item(
        &mut self,
        child_id: &str,
        item: ThreadItem,
        completed: bool,
    ) -> Vec<ExternalUpdate> {
        // A grandchild: its card goes to this child, its events stay top level.
        if let Some(updates) = self.on_item(child_id, &item, completed) {
            return updates
                .into_iter()
                .map(|u| match u {
                    u @ ExternalUpdate::Subagent { .. } => u,
                    u => wrap(child_id, ExternalSubagentEvent::Update(Box::new(u))),
                })
                .collect();
        }
        // Input not found yet may have been written by now.
        let mut out = self.prompts(child_id, false);
        // An approval card shown in the parent for this item is closed with it.
        if completed
            && let Some(id) = item_id(&item)
            && self
                .approvals
                .remove(&(child_id.to_string(), id.to_string()))
        {
            out.push(close_approval(child_id, id, ExternalToolStatus::Completed));
        }
        match item {
            ThreadItem::UserMessage { content, .. } => {
                if !completed {
                    let text = user_text(&content);
                    // The thread said what it was given: that input needs no rollout entry.
                    if let Some(c) = self.map.get_mut(child_id)
                        && c.awaiting_prompt > 0
                    {
                        c.awaiting_prompt -= 1;
                        c.queued.pop_front();
                    }
                    out.extend(self.prompt(child_id, text));
                }
            }
            ThreadItem::AgentMessage { id, text, .. } => {
                if completed
                    && !text.trim().is_empty()
                    && let Some(c) = self.map.get_mut(child_id)
                {
                    // Sent whole, without deltas: its text is shown now.
                    if !c.streamed.remove(&id) {
                        out.push(wrap(
                            child_id,
                            ExternalSubagentEvent::Update(Box::new(
                                ExternalUpdate::AgentTextDelta(text.clone()),
                            )),
                        ));
                    }
                    c.last_message = Some(text);
                }
            }
            item => {
                if let Some(u) = translate_item(item, completed) {
                    out.push(wrap(child_id, ExternalSubagentEvent::Update(Box::new(u))));
                }
            }
        }
        out
    }

    pub(crate) fn on_child_turn_started(&mut self, child_id: &str) -> Vec<ExternalUpdate> {
        let mut out = vec![wrap(child_id, ExternalSubagentEvent::TurnStarted)];
        out.extend(self.prompts(child_id, false));
        out
    }

    pub(crate) fn on_child_turn_completed(
        &mut self,
        child_id: &str,
        status: &str,
        error: Option<String>,
    ) -> Vec<ExternalUpdate> {
        // Input still unknown: say so before the turn closes.
        let mut out = self.prompts(child_id, true);
        // Approval cards whose item never completed (declined, interrupted) close with the turn.
        let stale: Vec<(String, String)> = self
            .approvals
            .iter()
            .filter(|(c, _)| c == child_id)
            .cloned()
            .collect();
        for key in stale {
            self.approvals.remove(&key);
            out.push(close_approval(child_id, &key.1, ExternalToolStatus::Failed));
        }
        out.push(wrap(
            child_id,
            ExternalSubagentEvent::TurnEnded {
                interrupted: status == "interrupted",
                error: (status == "failed").then(|| error.unwrap_or_else(|| "turn failed".into())),
            },
        ));
        out
    }

    /// Text of answer `item_id` came as a delta (its completed item repeats it).
    pub(crate) fn note_streamed(&mut self, child_id: &str, item_id: &str) {
        if let Some(c) = self.map.get_mut(child_id) {
            c.streamed.insert(item_id.to_string());
        }
    }

    /// An approval request from a child: the id and title its card gets in the parent.
    pub(crate) fn approval_for(
        &mut self,
        thread_id: Option<&str>,
        item_id: &str,
        title: String,
    ) -> (String, String) {
        match thread_id.filter(|t| self.contains(t)) {
            Some(t) => {
                let label = self.label(t).unwrap_or_default();
                self.approvals.insert((t.to_string(), item_id.to_string()));
                (approval_call_id(t, item_id), format!("[{label}] {title}"))
            }
            None => (item_id.to_string(), title),
        }
    }
}

/// The id a subagent's approval card has in the parent (kept apart from the parent's own items
/// and from other subagents' items with the same id).
fn approval_call_id(child_id: &str, item_id: &str) -> String {
    format!("subagent_{child_id}_{item_id}")
}

fn close_approval(child_id: &str, item_id: &str, status: ExternalToolStatus) -> ExternalUpdate {
    ExternalUpdate::ToolCallUpdate(ExternalToolCallUpdate {
        id: approval_call_id(child_id, item_id),
        status: Some(status),
        ..Default::default()
    })
}

fn item_id(item: &ThreadItem) -> Option<&str> {
    let id = match item {
        ThreadItem::CommandExecution { id, .. }
        | ThreadItem::FileChange { id, .. }
        | ThreadItem::McpToolCall { id, .. }
        | ThreadItem::DynamicToolCall { id, .. }
        | ThreadItem::Sleep { id, .. } => id,
        _ => return None,
    };
    Some(id.as_str())
}

/// The text of a `userMessage` item's content blocks.
fn user_text(content: &[Value]) -> String {
    content
        .iter()
        .filter_map(|b| b.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("\n")
}
