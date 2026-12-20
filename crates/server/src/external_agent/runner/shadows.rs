//! Shadow child sessions (#181): subagents an external agent spawned by itself (e.g. Codex's
//! multi-agent threads) are mirrored into read-only child sessions of the parent.
//!
//! ```text
//!  ExternalUpdate::Subagent ──► Shadow (one per subagent)
//!     Linked  ─► child session created once the parent's card (tool call) is known,
//!                linked to it like any subagent (`parent_tool_call_id`) → Inspector "Trace"
//!     Prompt  ─► user message in the child session
//!     Turn*   ─► child turns: text, thinking and tool calls stored like the agent's own
//!     events  ─► AgentEvent::Subagent on the parent's stream → the live SubagentCard
//! ```
//!
//! Events that arrive before the card is known are kept and replayed once it is.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex as StdMutex};

use oort_agent::{
    AgentEvent, AgentState, ApprovalPolicyKind, Lineage, NewSession, Phase, PhaseKind, PlanStatus,
    PlanStep, SessionJournal, TitleSource,
};
use oort_llm::Message;
use tokio::sync::{Mutex, mpsc};

use super::turn_state::TurnState;
use super::{RunError, Runner};
use crate::approval::ApprovalHandle;
use crate::config::SessionConfig;
use crate::external_agent::events::{
    ExternalPlanStatus, ExternalSubagentEvent, ExternalSubagentInfo, ExternalUpdate,
};
use crate::hub::Hub;
use crate::manager::ACP_PROVIDER;

/// Prefix of the `profile` of relayed events (`codex:/root/research`).
pub const PROFILE_PREFIX: &str = "codex:";
/// Most events kept for a subagent whose card is not known yet.
const EARLY_MAX: usize = 4096;
/// Key of the agent itself in [`ShadowMap::calls`].
const ROOT: &str = "";

/// The shadow children of one runner.
#[derive(Default)]
pub struct Shadows {
    inner: Mutex<ShadowMap>,
}

#[derive(Default)]
struct ShadowMap {
    children: BTreeMap<String, Shadow>,
    /// (owner, external tool call id) → Oort call id, for subagent cards. The owner is
    /// [`ROOT`] for the agent itself, or a subagent's id.
    calls: BTreeMap<(String, String), String>,
}

#[derive(Default)]
struct Shadow {
    info: ExternalSubagentInfo,
    live: Option<Live>,
    early: Vec<ExternalSubagentEvent>,
    /// The external card its events are relayed on now, and the Oort call id they carry (a
    /// later interaction gets a card of its own, in this turn or another).
    relayed: Option<String>,
    relay_call: Arc<StdMutex<String>>,
}

struct Live {
    runner: Runner,
    state: AgentState,
    journal: SessionJournal,
    tb: TurnState,
    in_turn: bool,
}

fn is_subagent_card(name: Option<&str>) -> bool {
    name.is_some_and(|n| n.starts_with("codex_subagent:"))
}

impl Shadows {
    /// Remembers the Oort id of the agent's subagent card `id` (just applied to `tb`).
    pub(super) async fn note_card(&self, id: &str, tb: &TurnState) {
        if let Some((oort, info, _)) = tb.calls.get(id)
            && is_subagent_card(info.name.as_deref())
        {
            self.inner
                .lock()
                .await
                .calls
                .insert((ROOT.to_string(), id.to_string()), oort.clone());
        }
    }

    /// Applies one subagent event.
    pub(super) async fn apply(
        &self,
        parent: &Runner,
        agent_name: &str,
        child_id: String,
        event: ExternalSubagentEvent,
    ) -> Result<(), RunError> {
        let mut map = self.inner.lock().await;
        let shadow = map.children.entry(child_id.clone()).or_default();
        if let ExternalSubagentEvent::Linked(info) = &event {
            merge(&mut shadow.info, info);
        }
        if shadow.live.is_none() {
            if !matches!(event, ExternalSubagentEvent::Linked(_)) && shadow.early.len() < EARLY_MAX
            {
                shadow.early.push(event);
            }
        } else {
            map.step(&child_id, event).await?;
        }
        // This event may have made a card known (its own, or a nested subagent's).
        map.start_ready(parent, agent_name).await
    }

    /// The child session of the subagent on thread `child_id`, once there is one.
    pub(super) async fn session_of(&self, child_id: &str) -> Option<String> {
        let map = self.inner.lock().await;
        let live = map.children.get(child_id)?.live.as_ref()?;
        Some(live.runner.session_id.clone())
    }

    /// Ends the subagents' open turns (the parent is going away).
    pub(super) async fn close(&self) {
        let mut map = self.inner.lock().await;
        let ids: Vec<String> = map.children.keys().cloned().collect();
        for id in ids {
            let ended = ExternalSubagentEvent::TurnEnded {
                interrupted: true,
                error: None,
            };
            if let Err(e) = map.step(&id, ended).await {
                tracing::warn!(child = %id, error = %e, "closing a subagent session failed");
            }
        }
        map.children.clear();
    }
}

fn merge(into: &mut ExternalSubagentInfo, from: &ExternalSubagentInfo) {
    if from.tool_call_id.is_some() {
        into.tool_call_id = from.tool_call_id.clone();
    }
    if from.parent_child_id.is_some() {
        into.parent_child_id = from.parent_child_id.clone();
    }
    for (a, b) in [
        (&mut into.label, &from.label),
        (&mut into.role, &from.role),
        (&mut into.model, &from.model),
    ] {
        if b.is_some() {
            a.clone_from(b);
        }
    }
}

impl ShadowMap {
    /// The Oort id of the card `info` names, once it is known.
    fn card_of(&self, info: &ExternalSubagentInfo) -> Option<String> {
        let owner = info.parent_child_id.clone().unwrap_or_default();
        self.calls
            .get(&(owner, info.tool_call_id.clone()?))
            .cloned()
    }

    /// Moves started subagents' live events onto their latest card.
    fn relink(&mut self) {
        let moved: Vec<(String, String, String)> = self
            .children
            .iter()
            .filter(|(_, s)| s.live.is_some() && s.info.tool_call_id != s.relayed)
            .filter_map(|(id, s)| {
                let ext = s.info.tool_call_id.clone()?;
                Some((id.clone(), ext, self.card_of(&s.info)?))
            })
            .collect();
        for (id, ext, oort) in moved {
            let s = self.children.get_mut(&id).expect("present");
            s.relayed = Some(ext);
            *s.relay_call.lock().unwrap_or_else(|e| e.into_inner()) = oort;
        }
    }

    /// Starts every subagent whose card is known by now and replays what it sent so far.
    async fn start_ready(&mut self, parent: &Runner, agent_name: &str) -> Result<(), RunError> {
        self.relink();
        loop {
            let waiting: Vec<String> = self
                .children
                .iter()
                .filter(|(_, s)| s.live.is_none() && s.info.tool_call_id.is_some())
                .map(|(id, _)| id.clone())
                .collect();
            let mut started = false;
            for id in waiting {
                let Some(live) = self.start(parent, agent_name, &id).await? else {
                    continue;
                };
                started = true;
                let shadow = self.children.get_mut(&id).expect("present");
                shadow.live = Some(live);
                let early = std::mem::take(&mut shadow.early);
                for ev in early {
                    self.step(&id, ev).await?;
                }
            }
            // A nested subagent may wait for the one just started.
            if !started {
                return Ok(());
            }
        }
    }

    /// Creates the child session once the card it belongs to is known.
    async fn start(
        &mut self,
        parent: &Runner,
        agent_name: &str,
        child_id: &str,
    ) -> Result<Option<Live>, RunError> {
        let info = self.children[child_id].info.clone();
        let Some(ext_call) = info.tool_call_id.clone() else {
            return Ok(None);
        };
        let owner = info.parent_child_id.clone().unwrap_or_default();
        let Some(call_id) = self.card_of(&info) else {
            return Ok(None);
        };
        // A nested subagent hangs under its parent subagent's session.
        let (parent_sid, parent_lineage) = if owner.is_empty() {
            (parent.session_id.clone(), parent.lineage.clone())
        } else {
            match self.children.get(&owner).and_then(|s| s.live.as_ref()) {
                Some(l) => (l.runner.session_id.clone(), l.runner.lineage.clone()),
                None => return Ok(None),
            }
        };
        let label = info.label.clone().unwrap_or_else(|| child_id.to_string());
        let lineage = Lineage {
            parent_session_id: Some(parent_sid),
            parent_tool_call_id: Some(call_id.clone()),
            depth: parent_lineage.depth + 1,
            forked_from: None,
            branch_root_id: None,
            fork_point_seq: None,
            ..parent_lineage
        };
        let cfg = SessionConfig {
            provider: ACP_PROVIDER.into(),
            provider_id: None,
            model: agent_name.to_string(),
            max_context_tokens: 200_000,
            max_tokens: None,
            builtin_tools: false,
            mcp_servers: vec![],
            widgets: false,
            skills: vec![],
            approval: None,
            sticker_packs: vec![],
            sticker_choice: None,
            spawn_depth: parent_lineage.depth + 1,
            memory: None,
            prefix_source: None,
        };
        let state = AgentState::without_tools(String::new(), vec![]);
        let meta = NewSession {
            id: None,
            title: format!("{agent_name} · {}", short_label(&label)),
            title_source: TitleSource::Manual,
            provider: ACP_PROVIDER.into(),
            model: info.model.clone().unwrap_or_else(|| agent_name.to_string()),
            config: serde_json::to_value(&cfg).map_err(|e| e.to_string())?,
            approval_policy: ApprovalPolicyKind::AutoAll,
            lineage: lineage.clone(),
            reasoning_effort: Default::default(),
            enabled_server_tools: None,
            session_mode: Default::default(),
        };
        let sub_id = parent
            .store
            .create_session(meta, &state)
            .await
            .map_err(|e| e.to_string())?;

        // Child events → the parent's stream, as `Subagent` events (on the card's call).
        let (ev_tx, mut ev_rx) = mpsc::channel::<AgentEvent>(512);
        let events = parent.events.clone();
        let profile = format!("{PROFILE_PREFIX}{label}");
        let relay_sub = sub_id.clone();
        let shadow = self.children.get_mut(child_id).expect("present");
        shadow.relayed = Some(ext_call);
        *shadow.relay_call.lock().unwrap_or_else(|e| e.into_inner()) = call_id.clone();
        let relay_call = Arc::clone(&shadow.relay_call);
        tokio::spawn(async move {
            while let Some(ev) = ev_rx.recv().await {
                let call = relay_call.lock().unwrap_or_else(|e| e.into_inner()).clone();
                let _ = events
                    .send(AgentEvent::Subagent {
                        tool_call_id: call,
                        sub_session_id: relay_sub.clone(),
                        profile: profile.clone(),
                        inner: Box::new(ev),
                    })
                    .await;
            }
        });
        let runner = Runner {
            session_id: sub_id,
            store: Arc::clone(&parent.store),
            registry: Arc::clone(&parent.registry),
            runtime: Arc::clone(&parent.runtime),
            terminals: Arc::clone(&parent.terminals),
            events: ev_tx,
            cancel: parent.cancel.child_token(),
            approval: ApprovalHandle::new(ApprovalPolicyKind::AutoAll),
            hub: Arc::new(Hub::new()),
            lineage,
            title_source: TitleSource::Manual,
            shadows: Arc::default(),
        };
        let journal = SessionJournal::new(&state);
        Ok(Some(Live {
            runner,
            state,
            journal,
            tb: TurnState::new(0),
            in_turn: false,
        }))
    }

    /// Applies one event to a started subagent.
    async fn step(&mut self, child_id: &str, event: ExternalSubagentEvent) -> Result<(), RunError> {
        let Some(live) = self
            .children
            .get_mut(child_id)
            .and_then(|s| s.live.as_mut())
        else {
            return Ok(());
        };
        match event {
            ExternalSubagentEvent::Linked(_) => {}
            ExternalSubagentEvent::Prompt(text) => {
                let Live {
                    runner,
                    state,
                    journal,
                    tb,
                    ..
                } = live;
                tb.flush(runner, state, journal, vec![]).await?;
                state.append_external(Message::user(text));
                runner.commit(journal, state).await?;
            }
            ExternalSubagentEvent::TurnStarted => {
                live.end_turn(None).await?;
                live.begin_turn().await?;
            }
            ExternalSubagentEvent::TurnEnded { error, .. } => live.end_turn(error).await?,
            ExternalSubagentEvent::Update(u) => {
                if !live.in_turn {
                    live.begin_turn().await?;
                }
                let u = *u;
                let card = live.update(u.clone()).await?;
                if card {
                    let Live { tb, .. } = live;
                    if let ExternalUpdate::ToolCall(c) | ExternalUpdate::ToolCallUpdate(c) = &u
                        && let Some((oort, _, _)) = tb.calls.get(&c.id)
                    {
                        let key = (child_id.to_string(), c.id.clone());
                        let oort = oort.clone();
                        self.calls.insert(key, oort);
                    }
                }
            }
        }
        Ok(())
    }
}

impl Live {
    async fn begin_turn(&mut self) -> Result<(), RunError> {
        self.state.turn += 1;
        self.tb = TurnState::new(self.state.turn);
        self.in_turn = true;
        self.state.phase = Phase::Ready;
        self.runner.commit(&mut self.journal, &self.state).await?;
        self.runner
            .emit(AgentEvent::TurnStarted {
                turn: self.state.turn,
            })
            .await;
        self.runner
            .emit(AgentEvent::PhaseChanged {
                phase: PhaseKind::Ready,
            })
            .await;
        Ok(())
    }

    async fn end_turn(&mut self, error: Option<String>) -> Result<(), RunError> {
        if !self.in_turn {
            return Ok(());
        }
        self.in_turn = false;
        let Self {
            runner,
            state,
            journal,
            tb,
            ..
        } = self;
        tb.finish(runner, state, journal).await?;
        if let Some(e) = error {
            tb.text.push_str(&format!("[subagent failed: {e}]"));
            tb.flush(runner, state, journal, vec![]).await?;
        }
        state.phase = Phase::Idle;
        runner.commit(journal, state).await?;
        runner
            .emit(AgentEvent::PhaseChanged {
                phase: PhaseKind::Idle,
            })
            .await;
        runner.emit(AgentEvent::Completed).await;
        Ok(())
    }

    /// Applies the subagent's own output; `true` when it was a subagent card of its own.
    async fn update(&mut self, u: ExternalUpdate) -> Result<bool, RunError> {
        let Self {
            runner,
            state,
            journal,
            tb,
            ..
        } = self;
        match u {
            ExternalUpdate::AgentThoughtDelta(t) => {
                if !tb.text.is_empty() {
                    tb.flush(runner, state, journal, vec![]).await?;
                }
                tb.thought(runner, state, &t).await;
            }
            ExternalUpdate::AgentTextDelta(t) => tb.say(runner, state, &t).await,
            ExternalUpdate::AgentImage {
                mime_type,
                data_base64,
            } => {
                if let Some(part) = runner.store_image(&mime_type, &data_base64).await {
                    tb.end_thinking(runner).await;
                    tb.images.push(part);
                }
            }
            ExternalUpdate::ToolCall(c) | ExternalUpdate::ToolCallUpdate(c) => {
                let id = c.id.clone();
                tb.tool_call(runner, c, state, journal).await?;
                return Ok(tb
                    .calls
                    .get(&id)
                    .is_some_and(|(_, info, _)| is_subagent_card(info.name.as_deref())));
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
                runner.emit(AgentEvent::PlanUpdated { steps }).await;
            }
            // Mode, usage and session info belong to the agent, not to its subagents.
            _ => {}
        }
        Ok(false)
    }
}

/// `/root/license_update_research` → `license_update_research`.
fn short_label(label: &str) -> &str {
    label
        .strip_prefix("/root/")
        .filter(|s| !s.is_empty())
        .unwrap_or(label)
}
