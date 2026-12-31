//! Per-session event hub: sequence numbers, a replay buffer for reconnecting clients and the
//! in-progress ("live") part of the current turn.
//!
//! Snapshots (`GET /sessions/:id`) only contain committed steps. Streaming text, thinking and
//! running tools exist only as events, so a client that connects mid-turn needs [`LiveTurn`]
//! to show them, and a client that reconnects needs the events it missed. Both are taken under
//! the same lock as the broadcast subscription, so nothing falls between them.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Mutex;
use std::time::Instant;

use oort_agent::{AgentEvent, CompactionDeltaKind, WaitingInfo};
use oort_llm::ToolCall;
use serde::Serialize;
use tokio::sync::broadcast;

use crate::api::Envelope;

/// Envelopes kept for `Last-Event-ID` replay.
pub const REPLAY_CAPACITY: usize = 2048;

/// Argument text kept per call still being written.
const MAX_LIVE_TOOL_ARGS: usize = 256 * 1024;

/// A tool call whose arguments the model is still writing.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ToolDraft {
    pub call_id: String,
    pub name: String,
    pub arguments: String,
}

/// A call of a plain tool the model is still writing (`AgentEvent::ToolCallDraft`): no
/// arguments, only what a late client needs to show the row.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DraftingCall {
    pub call_id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<(String, String)>,
    pub args_bytes: u64,
}

/// A question of a running tool that waits for the user.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LiveElicitation {
    pub call_id: String,
    pub request_id: String,
    pub request: oort_agent::ElicitationRequest,
}

/// Bytes kept of the reasoning, and of the text, of a summary being written.
const MAX_LIVE_COMPACTION: usize = 64 * 1024;

/// Live output of the compaction in progress (`AgentEvent::CompactionDelta`). In memory only.
/// Times are ages, so that the clocks of server and client need not agree.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LiveCompaction {
    #[serde(skip)]
    started_at: Instant,
    #[serde(skip)]
    last_delta_at: Option<Instant>,
    /// Time since the start, filled in when a client subscribes.
    pub elapsed_ms: u64,
    /// Time since the last output, filled in when a client subscribes; `None` before the first.
    pub last_delta_age_ms: Option<u64>,
    /// The end of the reasoning (at most [`MAX_LIVE_COMPACTION`] bytes).
    pub thinking: String,
    /// The end of the summary draft (at most [`MAX_LIVE_COMPACTION`] bytes).
    pub text: String,
    /// Characters received, reasoning included, also those no longer kept.
    pub total_chars: u64,
    /// The reasoning part of `total_chars`.
    pub thinking_chars: u64,
    /// The start of `thinking` or `text` was dropped.
    pub truncated: bool,
}

impl LiveCompaction {
    fn new() -> Self {
        Self {
            started_at: Instant::now(),
            last_delta_at: None,
            elapsed_ms: 0,
            last_delta_age_ms: None,
            thinking: String::new(),
            text: String::new(),
            total_chars: 0,
            thinking_chars: 0,
            truncated: false,
        }
    }

    fn push(&mut self, kind: CompactionDeltaKind, delta: &str) {
        self.last_delta_at = Some(Instant::now());
        let chars = delta.chars().count() as u64;
        self.total_chars += chars;
        let kept = match kind {
            CompactionDeltaKind::Thinking => {
                self.thinking_chars += chars;
                &mut self.thinking
            }
            CompactionDeltaKind::Text => &mut self.text,
        };
        kept.push_str(delta);
        if kept.len() > MAX_LIVE_COMPACTION {
            let mut cut = kept.len() - MAX_LIVE_COMPACTION;
            while !kept.is_char_boundary(cut) {
                cut += 1;
            }
            kept.drain(..cut);
            self.truncated = true;
        }
    }

    fn stamp(&mut self) {
        self.elapsed_ms = self.started_at.elapsed().as_millis() as u64;
        self.last_delta_age_ms = self.last_delta_at.map(|at| at.elapsed().as_millis() as u64);
    }
}

/// Uncommitted output of the turn in progress.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct LiveTurn {
    pub turn: Option<u32>,
    pub text: String,
    pub thinking: String,
    pub text_block: Option<String>,
    pub thinking_block: Option<String>,
    /// Set once reasoning has ended.
    pub thinking_ms: Option<u64>,
    /// Time spent reasoning so far, filled in when a client subscribes mid-thought.
    pub thinking_elapsed_ms: Option<u64>,
    #[serde(skip)]
    thinking_since: Option<Instant>,
    pub running_tools: Vec<ToolCall>,
    /// Calls being streamed (see `AgentEvent::ToolArgsDelta`), until the message is committed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_drafts: Vec<ToolDraft>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft_block: Option<String>,
    /// Plain calls being written, until the message is committed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub drafting: Vec<DraftingCall>,
    /// A compaction summary is being written.
    pub compacting: bool,
    /// What the summary being written looks like so far (set while `compacting`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compaction: Option<LiveCompaction>,
    /// Transient startup, connection, or review step currently in progress.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting: Option<WaitingInfo>,
    /// Live stdout/stderr output accumulated for currently running tools (keyed by call_id).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tool_outputs: BTreeMap<String, String>,
    /// Open questions of running tools (MCP elicitation).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub elicitations: Vec<LiveElicitation>,
}

impl LiveTurn {
    fn clear_step(&mut self) {
        *self = Self {
            turn: self.turn,
            running_tools: std::mem::take(&mut self.running_tools),
            tool_outputs: std::mem::take(&mut self.tool_outputs),
            elicitations: std::mem::take(&mut self.elicitations),
            ..Self::default()
        };
    }

    fn snapshot(&self) -> Self {
        let mut live = self.clone();
        live.thinking_elapsed_ms = live
            .thinking_since
            .map(|since| since.elapsed().as_millis() as u64);
        if let Some(c) = &mut live.compaction {
            c.stamp();
        }
        live
    }

    fn apply(&mut self, env: &Envelope) {
        match env {
            Envelope::Agent { event, .. } => match event {
                AgentEvent::TurnStarted { turn } => {
                    *self = Self {
                        turn: Some(*turn),
                        ..Self::default()
                    }
                }
                AgentEvent::TextDelta {
                    block_id, delta, ..
                } => {
                    self.waiting = None;
                    self.text_block = Some(block_id.clone());
                    self.text.push_str(delta);
                }
                AgentEvent::ThinkingDelta {
                    block_id, delta, ..
                } => {
                    self.waiting = None;
                    self.thinking_block = Some(block_id.clone());
                    self.thinking_ms = None;
                    self.thinking_since.get_or_insert_with(Instant::now);
                    self.thinking.push_str(delta);
                }
                AgentEvent::ThinkingEnd { duration_ms, .. } => {
                    self.thinking_ms = Some(*duration_ms);
                    self.thinking_since = None;
                }
                AgentEvent::ToolArgsDelta {
                    block_id,
                    call_id,
                    name,
                    delta,
                } => {
                    self.draft_block = Some(block_id.clone());
                    let i = match self.tool_drafts.iter().position(|d| d.call_id == *call_id) {
                        Some(i) => i,
                        None => {
                            self.tool_drafts.push(ToolDraft {
                                call_id: call_id.clone(),
                                name: name.clone(),
                                arguments: String::new(),
                            });
                            self.tool_drafts.len() - 1
                        }
                    };
                    let args = &mut self.tool_drafts[i].arguments;
                    if args.len() + delta.len() <= MAX_LIVE_TOOL_ARGS {
                        args.push_str(delta);
                    }
                }
                AgentEvent::ToolCallDraft {
                    block_id,
                    call_id,
                    name,
                    target,
                    args_bytes,
                } => {
                    self.waiting = None;
                    self.draft_block = Some(block_id.clone());
                    let call = DraftingCall {
                        call_id: call_id.clone(),
                        name: name.clone(),
                        target: target.clone(),
                        args_bytes: *args_bytes,
                    };
                    match self.drafting.iter_mut().find(|d| d.call_id == *call_id) {
                        Some(d) => *d = call,
                        None => self.drafting.push(call),
                    }
                }
                // Committed: the snapshot has it now.
                AgentEvent::AssistantMessage { .. } | AgentEvent::Interrupted { .. } => {
                    self.clear_step();
                }
                AgentEvent::Waiting { info } => self.waiting = info.clone(),
                AgentEvent::ApprovalRequired { .. } => self.waiting = None,
                AgentEvent::CompactionStarted => {
                    self.compacting = true;
                    self.compaction = Some(LiveCompaction::new());
                }
                // A batch flushed after an interrupt finds no compaction and is dropped.
                AgentEvent::CompactionDelta { kind, delta } => {
                    if let Some(c) = &mut self.compaction {
                        c.push(*kind, delta);
                    }
                }
                AgentEvent::Compacted { .. } => {
                    self.compacting = false;
                    self.compaction = None;
                }
                AgentEvent::ToolStarted { call } => {
                    self.waiting = None;
                    self.running_tools.push(call.clone());
                }
                AgentEvent::ToolOutputDelta { call_id, delta, .. } => {
                    const MAX_LIVE_TOOL_OUTPUT: usize = 64 * 1024;
                    let entry = self.tool_outputs.entry(call_id.clone()).or_default();
                    if entry.len() < MAX_LIVE_TOOL_OUTPUT {
                        let rem = MAX_LIVE_TOOL_OUTPUT - entry.len();
                        if delta.len() <= rem {
                            entry.push_str(delta);
                        } else {
                            let mut end = rem;
                            while end > 0 && !delta.is_char_boundary(end) {
                                end -= 1;
                            }
                            entry.push_str(&delta[..end]);
                        }
                    }
                }
                AgentEvent::ToolFinished { result } => {
                    self.running_tools.retain(|c| c.id != result.tool_call_id);
                    self.tool_outputs.remove(&result.tool_call_id);
                    self.elicitations
                        .retain(|e| e.call_id != result.tool_call_id);
                }
                AgentEvent::ElicitationRequested {
                    call_id,
                    request_id,
                    request,
                } => {
                    self.waiting = None;
                    self.elicitations.push(LiveElicitation {
                        call_id: call_id.clone(),
                        request_id: request_id.clone(),
                        request: request.clone(),
                    });
                }
                AgentEvent::ElicitationResolved { request_id } => {
                    self.elicitations.retain(|e| e.request_id != *request_id);
                }
                AgentEvent::Completed | AgentEvent::Halted { .. } => *self = Self::default(),
                _ => {}
            },
            Envelope::LoopExited { .. } | Envelope::Deleted { .. } => *self = Self::default(),
            _ => {}
        }
    }
}

struct State {
    seq: u64,
    buffer: VecDeque<Envelope>,
    live: LiveTurn,
}

pub struct Hub {
    tx: broadcast::Sender<Envelope>,
    state: Mutex<State>,
    /// Mission Control (#199) observer: told about every envelope of this session.
    tap: Option<(String, std::sync::Arc<crate::mission_control::MissionTap>)>,
}

/// What a new subscriber gets.
pub struct Subscription {
    /// Last sequence number published so far.
    pub seq: u64,
    /// Missed envelopes (`after` was in the buffer), or `None` when the client must resync.
    pub replay: Option<Vec<Envelope>>,
    pub live: LiveTurn,
    pub rx: broadcast::Receiver<Envelope>,
}

impl Default for Hub {
    fn default() -> Self {
        Self::new()
    }
}

impl Hub {
    pub fn new() -> Self {
        Self {
            tx: broadcast::channel(1024).0,
            state: Mutex::new(State {
                seq: 0,
                buffer: VecDeque::new(),
                live: LiveTurn::default(),
            }),
            tap: None,
        }
    }

    /// A hub whose envelopes Mission Control also sees (coarse lifecycle changes only).
    pub fn tapped(
        session_id: &str,
        tap: std::sync::Arc<crate::mission_control::MissionTap>,
    ) -> Self {
        Self {
            tap: Some((session_id.to_string(), tap)),
            ..Self::new()
        }
    }

    /// The in-progress part of the current turn.
    /// How many clients receive events now.
    pub fn subscribers(&self) -> usize {
        self.tx.receiver_count()
    }

    pub fn live(&self) -> LiveTurn {
        self.lock().live.snapshot()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Assigns the next sequence number, records and broadcasts the envelope.
    pub fn publish(&self, make: impl FnOnce(u64) -> Envelope) {
        let mut st = self.lock();
        st.seq += 1;
        let env = make(st.seq);
        st.live.apply(&env);
        if st.buffer.len() == REPLAY_CAPACITY {
            st.buffer.pop_front();
        }
        st.buffer.push_back(env.clone());
        if let Some((id, tap)) = &self.tap {
            tap.observe(id, &env);
        }
        // Sent under the lock so subscribers see the same order as the buffer.
        let _ = self.tx.send(env);
    }

    /// Subscribes, replaying what came after `after` when it is still buffered.
    pub fn subscribe(&self, after: Option<u64>) -> Subscription {
        let st = self.lock();
        let rx = self.tx.subscribe();
        let replay = after.and_then(|after| {
            if after > st.seq {
                return None; // from another hub generation
            }
            let oldest = st
                .buffer
                .front()
                .and_then(Envelope::seq)
                .unwrap_or(st.seq + 1);
            if after + 1 < oldest {
                return None; // fell out of the buffer
            }
            Some(
                st.buffer
                    .iter()
                    .filter(|e| e.seq().is_some_and(|s| s > after))
                    .cloned()
                    .collect(),
            )
        });
        Subscription {
            seq: st.seq,
            replay,
            live: st.live.snapshot(),
            rx,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn delta(text: &str) -> impl FnOnce(u64) -> Envelope + '_ {
        move |seq| Envelope::Agent {
            seq,
            event: AgentEvent::TextDelta {
                step_index: 1,
                block_id: "1:text".into(),
                delta: text.into(),
            },
        }
    }

    #[test]
    fn live_turn_and_replay() {
        let hub = Hub::new();
        hub.publish(|seq| Envelope::Agent {
            seq,
            event: AgentEvent::TurnStarted { turn: 1 },
        });
        hub.publish(delta("Hel"));
        hub.publish(delta("lo"));

        let fresh = hub.subscribe(None);
        assert_eq!(fresh.seq, 3);
        assert!(fresh.replay.is_none());
        assert_eq!(fresh.live.text, "Hello");
        assert_eq!(fresh.live.turn, Some(1));

        let resumed = hub.subscribe(Some(1));
        let seqs: Vec<u64> = resumed
            .replay
            .unwrap()
            .iter()
            .filter_map(Envelope::seq)
            .collect();
        assert_eq!(seqs, [2, 3]);
        assert_eq!(hub.subscribe(Some(3)).replay.unwrap().len(), 0);
        // A sequence number from before a restart cannot be replayed.
        assert!(hub.subscribe(Some(99)).replay.is_none());
    }

    #[test]
    fn live_thinking_is_visible_to_a_late_subscriber() {
        let hub = Hub::new();
        let agent = |event| move |seq| Envelope::Agent { seq, event };
        hub.publish(agent(AgentEvent::ThinkingDelta {
            step_index: 2,
            block_id: "3:thinking".into(),
            delta: "hmm".into(),
        }));
        let live = hub.subscribe(None).live;
        assert_eq!(live.thinking_block.as_deref(), Some("3:thinking"));
        assert!(live.thinking_elapsed_ms.is_some());
        assert_eq!(live.thinking_ms, None);

        hub.publish(agent(AgentEvent::ThinkingEnd {
            block_id: "3:thinking".into(),
            duration_ms: 40,
        }));
        let live = hub.subscribe(None).live;
        assert_eq!(live.thinking_ms, Some(40));
        assert_eq!(live.thinking_elapsed_ms, None);
    }

    #[test]
    fn drafting_calls_are_kept_light_until_committed() {
        let hub = Hub::new();
        let agent = |event| move |seq| Envelope::Agent { seq, event };
        let draft = |target: Option<&str>, args_bytes| AgentEvent::ToolCallDraft {
            block_id: "2:tool".into(),
            call_id: "c1".into(),
            name: "write_file".into(),
            target: target.map(|t| ("path".to_string(), t.to_string())),
            args_bytes,
        };
        hub.publish(agent(draft(None, 0)));
        hub.publish(agent(draft(Some("a.rs"), 4096)));
        let live = hub.subscribe(None).live;
        assert_eq!(
            live.drafting,
            [DraftingCall {
                call_id: "c1".into(),
                name: "write_file".into(),
                target: Some(("path".into(), "a.rs".into())),
                args_bytes: 4096,
            }]
        );
        assert!(live.tool_drafts.is_empty());
        hub.publish(agent(AgentEvent::AssistantMessage {
            message: oort_llm::Message::assistant("done"),
        }));
        assert!(hub.subscribe(None).live.drafting.is_empty());
    }

    #[test]
    fn replay_gap_forces_resync() {
        let hub = Hub::new();
        for _ in 0..REPLAY_CAPACITY + 5 {
            hub.publish(delta("x"));
        }
        assert!(hub.subscribe(Some(1)).replay.is_none());
        let ok = hub.subscribe(Some(10)).replay.unwrap();
        assert_eq!(ok.len(), REPLAY_CAPACITY + 5 - 10);
    }

    #[test]
    fn live_tool_output_accumulates_and_clears_on_finish() {
        let hub = Hub::new();
        let agent = |event| move |seq| Envelope::Agent { seq, event };
        hub.publish(agent(AgentEvent::ToolStarted {
            call: ToolCall {
                id: "c1".into(),
                name: "run_command".into(),
                arguments: serde_json::json!({"command": "echo hi"}),
                signature: None,
            },
        }));
        hub.publish(agent(AgentEvent::ToolOutputDelta {
            call_id: "c1".into(),
            stream: "stdout".into(),
            delta: "hello ".into(),
        }));
        hub.publish(agent(AgentEvent::ToolOutputDelta {
            call_id: "c1".into(),
            stream: "stdout".into(),
            delta: "world\n".into(),
        }));
        let live = hub.subscribe(None).live;
        assert_eq!(
            live.tool_outputs.get("c1").map(String::as_str),
            Some("hello world\n")
        );

        hub.publish(agent(AgentEvent::ToolFinished {
            result: oort_llm::ToolResult {
                images: Vec::new(),
                tool_call_id: "c1".into(),
                name: Some("run_command".into()),
                content: "ok".into(),
                is_error: false,
                ui_call: None,
            },
        }));
        let live = hub.subscribe(None).live;
        assert!(live.tool_outputs.is_empty());
    }

    #[test]
    fn compaction_output_is_live_and_bounded() {
        let hub = Hub::new();
        let agent = |event| move |seq| Envelope::Agent { seq, event };
        let delta = |kind, delta: &str| AgentEvent::CompactionDelta {
            kind,
            delta: delta.into(),
        };
        use CompactionDeltaKind::{Text, Thinking};

        hub.publish(agent(AgentEvent::CompactionStarted));
        let c = hub.subscribe(None).live.compaction.unwrap();
        assert_eq!((c.total_chars, c.last_delta_age_ms), (0, None));

        hub.publish(agent(delta(Thinking, "hmm")));
        hub.publish(agent(delta(Text, "要約")));
        let live = hub.subscribe(None).live;
        assert!(live.compacting);
        // Never part of the answer being written.
        assert_eq!((live.text.as_str(), live.thinking.as_str()), ("", ""));
        let c = live.compaction.unwrap();
        assert_eq!((c.thinking.as_str(), c.text.as_str()), ("hmm", "要約"));
        assert_eq!((c.total_chars, c.thinking_chars), (5, 3));
        assert!(!c.truncated);
        assert!(c.last_delta_age_ms.is_some());

        // A runaway stream keeps only its end, cut between characters.
        hub.publish(agent(delta(Text, &"あ".repeat(MAX_LIVE_COMPACTION))));
        hub.publish(agent(delta(Text, "end")));
        let c = hub.subscribe(None).live.compaction.unwrap();
        assert!(c.truncated && c.text.len() <= MAX_LIVE_COMPACTION);
        assert!(c.text.starts_with('あ') && c.text.ends_with("あend"));
        assert_eq!(c.total_chars, 5 + MAX_LIVE_COMPACTION as u64 + 3);
        assert_eq!(c.thinking, "hmm");

        hub.publish(agent(AgentEvent::Interrupted {
            during: oort_agent::InterruptPoint::Compaction,
        }));
        hub.publish(agent(delta(Text, "late")));
        let live = hub.subscribe(None).live;
        assert!(!live.compacting && live.compaction.is_none());

        hub.publish(agent(AgentEvent::CompactionStarted));
        hub.publish(agent(AgentEvent::Compacted {
            up_to_index: 1,
            epoch: 1,
        }));
        assert!(hub.subscribe(None).live.compaction.is_none());
    }

    #[test]
    fn open_questions_of_running_tools_are_live_until_resolved() {
        let hub = Hub::new();
        let agent = |event| move |seq| Envelope::Agent { seq, event };
        let ask = |id: &str| AgentEvent::ElicitationRequested {
            call_id: "c1".into(),
            request_id: id.into(),
            request: oort_agent::ElicitationRequest {
                source: "srv".into(),
                message: "Name?".into(),
                kind: oort_agent::ElicitationKind::Form {
                    schema: serde_json::json!({ "type": "object" }),
                },
            },
        };
        hub.publish(agent(ask("q1")));
        hub.publish(agent(ask("q2")));
        // A committed message keeps them (the tool still runs).
        hub.publish(agent(AgentEvent::Interrupted {
            during: oort_agent::InterruptPoint::LlmStream,
        }));
        assert_eq!(hub.subscribe(None).live.elicitations.len(), 2);
        hub.publish(agent(AgentEvent::ElicitationResolved {
            request_id: "q1".into(),
        }));
        let live = hub.subscribe(None).live;
        assert_eq!(live.elicitations.len(), 1);
        assert_eq!(live.elicitations[0].request_id, "q2");
        // The call ending withdraws the rest.
        hub.publish(agent(AgentEvent::ToolFinished {
            result: oort_llm::ToolResult::error("c1", Some("x"), "done"),
        }));
        assert!(hub.subscribe(None).live.elicitations.is_empty());
    }

    #[test]
    fn waiting_state_tracks_and_clears_on_progress() {
        let hub = Hub::new();
        let info = oort_agent::WaitingInfo {
            kind: oort_agent::WaitingKind::ConnectingAcp,
            target: Some("codex-acp".into()),
        };
        hub.publish(|seq| Envelope::Agent {
            seq,
            event: AgentEvent::Waiting {
                info: Some(info.clone()),
            },
        });
        assert_eq!(hub.subscribe(None).live.waiting, Some(info.clone()));

        hub.publish(|seq| Envelope::Agent {
            seq,
            event: AgentEvent::TextDelta {
                step_index: 1,
                block_id: "1:text".into(),
                delta: "hi".into(),
            },
        });
        assert_eq!(hub.subscribe(None).live.waiting, None);

        hub.publish(|seq| Envelope::Agent {
            seq,
            event: AgentEvent::Waiting {
                info: Some(oort_agent::WaitingInfo {
                    kind: oort_agent::WaitingKind::ReviewingApproval,
                    target: Some("run_command".into()),
                }),
            },
        });
        assert_eq!(
            hub.subscribe(None).live.waiting,
            Some(oort_agent::WaitingInfo {
                kind: oort_agent::WaitingKind::ReviewingApproval,
                target: Some("run_command".into()),
            })
        );

        hub.publish(|seq| Envelope::Agent {
            seq,
            event: AgentEvent::Waiting { info: None },
        });
        assert_eq!(hub.subscribe(None).live.waiting, None);
    }
}
