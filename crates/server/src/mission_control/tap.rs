//! What Mission Control learns from the session hubs: which sessions changed (coarse lifecycle
//! events only, never token deltas), the approval reviewer's verdicts, and cached diff stats.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use oort_agent::AgentEvent;
use serde::Serialize;
use tokio::sync::broadcast;

use crate::api::Envelope;

/// Verdicts remembered at most (oldest go first).
const MAX_VERDICTS: usize = 4096;

/// How long a working session's diff stat is reused before `git` runs again.
pub const DIFF_TTL: Duration = Duration::from_secs(20);
/// The same for sessions at rest: nothing writes to their worktree except a tool (which drops
/// the cached stat, see [`MissionTap::observe`]) or a merge (which calls `forget_diff`).
pub const IDLE_DIFF_TTL: Duration = Duration::from_secs(10 * 60);

/// What the approval pipeline decided about one call before asking the human.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ReviewerVerdict {
    /// `allow`, `deny` or `ask`.
    pub decision: String,
    /// `reviewer`, `reviewer_cache`, `rule`, `guard`, `remote`, `sandbox`, …
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub latency_ms: u64,
    /// Deny probability, when the reviewer reported one (`local onnx …, deny=0.012`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub p_deny: Option<f64>,
}

/// Lines added and removed in a session's worktree against its base commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct DiffSummary {
    pub files: usize,
    pub additions: usize,
    pub deletions: usize,
}

/// What the notification center (#98) hears about a session.
#[derive(Debug, Clone, PartialEq)]
pub enum TapNotice {
    /// A turn began: its first model call (#219: replies to bound chats start streaming).
    TurnStarted,
    /// A turn finished (`error`: it halted or the loop failed). `started_ms`: when it began.
    TurnEnded {
        error: Option<String>,
        started_ms: Option<i64>,
    },
    ApprovalRequired {
        calls: Vec<oort_llm::ToolCall>,
    },
    /// A call ran or was refused: any approval it waited for is settled.
    CallSettled {
        call_id: String,
    },
    /// A running tool asks the user something (#282).
    QuestionAsked {
        request_id: String,
        request: oort_agent::ElicitationRequest,
    },
    /// Answered, withdrawn or timed out.
    QuestionSettled {
        request_id: String,
    },
}

pub struct MissionTap {
    dirty: broadcast::Sender<String>,
    notices: broadcast::Sender<(String, TapNotice)>,
    /// Turns that ended: the session, and the error if it failed.
    ended: broadcast::Sender<(String, Option<String>)>,
    verdicts: Mutex<BTreeMap<(String, String), (u64, ReviewerVerdict)>>,
    verdict_seq: Mutex<u64>,
    diffs: Mutex<BTreeMap<String, (Instant, Option<DiffSummary>)>>,
    /// When each session's current turn started (Unix ms).
    turns: Mutex<BTreeMap<String, i64>>,
}

impl Default for MissionTap {
    fn default() -> Self {
        Self {
            dirty: broadcast::channel(1024).0,
            notices: broadcast::channel(1024).0,
            ended: broadcast::channel(1024).0,
            verdicts: Mutex::default(),
            verdict_seq: Mutex::new(0),
            diffs: Mutex::default(),
            turns: Mutex::default(),
        }
    }
}

/// Events that change what a card shows. Streaming text, reasoning and tool output do not.
fn is_coarse(env: &Envelope) -> bool {
    match env {
        Envelope::Agent { event, .. } => !matches!(
            event,
            AgentEvent::TextDelta { .. }
                | AgentEvent::ThinkingDelta { .. }
                | AgentEvent::ThinkingEnd { .. }
                | AgentEvent::ToolArgsDelta { .. }
                | AgentEvent::ToolCallDraft { .. }
                | AgentEvent::ToolOutputDelta { .. }
                | AgentEvent::CompactionDelta { .. }
        ),
        Envelope::Widget { .. } | Envelope::TerminalUpdated { .. } | Envelope::Lagged { .. } => {
            false
        }
        Envelope::Hello { .. }
        | Envelope::LoopExited { .. }
        | Envelope::SessionUpdated { .. }
        | Envelope::SessionModeChanged { .. }
        | Envelope::Deleted { .. } => true,
    }
}

/// `deny=0.012` or `P(deny)=0.01` in a reviewer's reason.
pub fn parse_p_deny(reason: &str) -> Option<f64> {
    let lower = reason.to_ascii_lowercase();
    let at = lower
        .find("deny)=")
        .map(|i| i + 6)
        .or_else(|| lower.find("deny=").map(|i| i + 5))?;
    let num: String = lower[at..]
        .trim_start()
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    num.parse::<f64>().ok().filter(|p| (0.0..=1.0).contains(p))
}

impl MissionTap {
    /// Follows the turns that end in any session.
    pub fn ended(&self) -> broadcast::Receiver<(String, Option<String>)> {
        self.ended.subscribe()
    }

    /// Follows what the notification center needs to know.
    pub fn notices(&self) -> broadcast::Receiver<(String, TapNotice)> {
        self.notices.subscribe()
    }

    /// The notice an envelope makes, read before `observe` forgets the turn.
    fn notice(&self, session_id: &str, env: &Envelope) -> Option<TapNotice> {
        let started_ms = || self.lock_turns().get(session_id).copied();
        match env {
            Envelope::Agent { event, .. } => match event {
                AgentEvent::Completed => Some(TapNotice::TurnEnded {
                    error: None,
                    started_ms: started_ms(),
                }),
                AgentEvent::Halted { reason } => Some(TapNotice::TurnEnded {
                    error: Some(reason.clone()),
                    started_ms: started_ms(),
                }),
                AgentEvent::ApprovalRequired { calls } => Some(TapNotice::ApprovalRequired {
                    calls: calls.clone(),
                }),
                AgentEvent::ToolStarted { call } => Some(TapNotice::CallSettled {
                    call_id: call.id.clone(),
                }),
                AgentEvent::ToolFinished { result } => Some(TapNotice::CallSettled {
                    call_id: result.tool_call_id.clone(),
                }),
                AgentEvent::ElicitationRequested {
                    request_id,
                    request,
                    ..
                } => Some(TapNotice::QuestionAsked {
                    request_id: request_id.clone(),
                    request: request.clone(),
                }),
                AgentEvent::ElicitationResolved { request_id } => {
                    Some(TapNotice::QuestionSettled {
                        request_id: request_id.clone(),
                    })
                }
                _ => None,
            },
            // A loop that fails mid-turn (a turn that ended already was forgotten).
            Envelope::LoopExited {
                error: Some(error), ..
            } if *error != oort_agent::AgentError::Cancelled.to_string() => {
                started_ms().map(|at| TapNotice::TurnEnded {
                    error: Some(error.clone()),
                    started_ms: Some(at),
                })
            }
            _ => None,
        }
    }

    /// Called by every session hub for each envelope it publishes (under the hub's lock: cheap).
    pub fn observe(&self, session_id: &str, env: &Envelope) {
        if let Some(n) = self.notice(session_id, env) {
            let _ = self.notices.send((session_id.to_string(), n));
        }
        match env {
            Envelope::LoopExited { .. } | Envelope::Deleted { .. } => {
                self.lock_turns().remove(session_id);
            }
            _ => {}
        }
        match env {
            Envelope::Agent {
                event: AgentEvent::Completed,
                ..
            } => drop(self.ended.send((session_id.to_string(), None))),
            Envelope::Agent {
                event: AgentEvent::Halted { reason },
                ..
            } => drop(
                self.ended
                    .send((session_id.to_string(), Some(reason.clone()))),
            ),
            // Stopped by the user (or by a shutdown) is neither an end nor an error.
            Envelope::LoopExited {
                error: Some(error), ..
            } if *error != oort_agent::AgentError::Cancelled.to_string() => drop(
                self.ended
                    .send((session_id.to_string(), Some(error.clone()))),
            ),
            _ => {}
        }
        if let Envelope::Agent { event, .. } = env {
            match event {
                AgentEvent::TurnStarted { .. } => {
                    let first = match self.lock_turns().entry(session_id.to_string()) {
                        std::collections::btree_map::Entry::Vacant(v) => {
                            v.insert(crate::now_ms());
                            true
                        }
                        std::collections::btree_map::Entry::Occupied(_) => false,
                    };
                    if first {
                        let _ = self
                            .notices
                            .send((session_id.to_string(), TapNotice::TurnStarted));
                    }
                }
                AgentEvent::Completed | AgentEvent::Halted { .. } => {
                    self.lock_turns().remove(session_id);
                }
                AgentEvent::ApprovalEvaluated {
                    call_id,
                    decision,
                    source,
                    reason,
                    latency_ms,
                    ..
                } => self.remember_verdict(
                    session_id,
                    call_id,
                    ReviewerVerdict {
                        decision: decision.clone(),
                        source: source.clone(),
                        p_deny: reason.as_deref().and_then(parse_p_deny),
                        reason: reason.clone(),
                        latency_ms: *latency_ms,
                    },
                ),
                AgentEvent::ToolFinished { result } => {
                    self.lock_verdicts()
                        .remove(&(session_id.to_string(), result.tool_call_id.clone()));
                    // A tool may have written files: the next card recomputes the diff.
                    self.lock_diffs().remove(session_id);
                }
                _ => {}
            }
        }
        if is_coarse(env) {
            let _ = self.dirty.send(session_id.to_string());
        }
    }

    fn lock_verdicts(
        &self,
    ) -> std::sync::MutexGuard<'_, BTreeMap<(String, String), (u64, ReviewerVerdict)>> {
        self.verdicts.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn lock_diffs(
        &self,
    ) -> std::sync::MutexGuard<'_, BTreeMap<String, (Instant, Option<DiffSummary>)>> {
        self.diffs.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn lock_turns(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, i64>> {
        self.turns.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// When the session's work in progress started (Unix ms), if it is working.
    pub fn turn_started(&self, session_id: &str) -> Option<i64> {
        self.lock_turns().get(session_id).copied()
    }

    fn remember_verdict(&self, session_id: &str, call_id: &str, verdict: ReviewerVerdict) {
        let seq = {
            let mut s = self.verdict_seq.lock().unwrap_or_else(|e| e.into_inner());
            *s += 1;
            *s
        };
        let mut all = self.lock_verdicts();
        all.insert(
            (session_id.to_string(), call_id.to_string()),
            (seq, verdict),
        );
        if all.len() > MAX_VERDICTS
            && let Some(oldest) = all
                .iter()
                .min_by_key(|(_, (s, _))| *s)
                .map(|(k, _)| k.clone())
        {
            all.remove(&oldest);
        }
    }

    /// The verdict recorded for a call this process evaluated, if any.
    pub fn verdict(&self, session_id: &str, call_id: &str) -> Option<ReviewerVerdict> {
        self.lock_verdicts()
            .get(&(session_id.to_string(), call_id.to_string()))
            .map(|(_, v)| v.clone())
    }

    /// Session ids whose cards may have changed.
    pub fn subscribe(&self) -> broadcast::Receiver<String> {
        self.dirty.subscribe()
    }

    /// Marks a session changed (for changes that do not go through its hub).
    pub fn touch(&self, session_id: &str) {
        let _ = self.dirty.send(session_id.to_string());
    }

    /// A diff stat computed less than `ttl` ago (`Some(None)`: no diff available).
    pub fn cached_diff(&self, session_id: &str, ttl: Duration) -> Option<Option<DiffSummary>> {
        self.lock_diffs()
            .get(session_id)
            .filter(|(at, _)| at.elapsed() < ttl)
            .map(|(_, d)| *d)
    }

    pub fn store_diff(&self, session_id: &str, diff: Option<DiffSummary>) {
        let mut all = self.lock_diffs();
        all.retain(|_, (at, _)| at.elapsed() < IDLE_DIFF_TTL * 2);
        all.insert(session_id.to_string(), (Instant::now(), diff));
    }

    /// Drops a session's cached diff stat (its worktree changed outside a tool call).
    pub fn forget_diff(&self, session_id: &str) {
        self.lock_diffs().remove(session_id);
        self.touch(session_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn p_deny_is_read_from_reviewer_reasons() {
        assert_eq!(
            parse_p_deny("local onnx uncertain (allow=0.700, deny=0.012)"),
            Some(0.012)
        );
        assert_eq!(parse_p_deny("Ask · P(deny)=0.01 · 3.8ms"), Some(0.01));
        assert_eq!(parse_p_deny("local onnx deny (p=0.990)"), None);
        assert_eq!(parse_p_deny("needs approval"), None);
    }

    #[test]
    fn only_coarse_events_mark_a_session_dirty() {
        let tap = MissionTap::default();
        let mut rx = tap.subscribe();
        tap.observe(
            "s1",
            &Envelope::Agent {
                seq: 1,
                event: AgentEvent::TextDelta {
                    step_index: 1,
                    block_id: "1:text".into(),
                    delta: "hi".into(),
                },
            },
        );
        assert!(rx.try_recv().is_err());
        tap.observe(
            "s1",
            &Envelope::Agent {
                seq: 2,
                event: AgentEvent::TurnStarted { turn: 1 },
            },
        );
        assert_eq!(rx.try_recv().unwrap(), "s1");
    }

    #[test]
    fn verdicts_are_kept_until_the_call_finishes() {
        let tap = MissionTap::default();
        tap.observe(
            "s1",
            &Envelope::Agent {
                seq: 1,
                event: AgentEvent::ApprovalEvaluated {
                    call_id: "c1".into(),
                    tool_name: "run_command".into(),
                    target: "cargo test".into(),
                    decision: "ask".into(),
                    source: "reviewer".into(),
                    matched_rule_id: None,
                    reason: Some("local onnx uncertain (allow=0.6, deny=0.01)".into()),
                    latency_ms: 4,
                },
            },
        );
        let v = tap.verdict("s1", "c1").unwrap();
        assert_eq!(v.p_deny, Some(0.01));
        tap.observe(
            "s1",
            &Envelope::Agent {
                seq: 2,
                event: AgentEvent::ToolFinished {
                    result: oort_llm::ToolResult {
                        images: Vec::new(),
                        tool_call_id: "c1".into(),
                        name: Some("run_command".into()),
                        content: "ok".into(),
                        is_error: false,
                        ui_call: None,
                    },
                },
            },
        );
        assert!(tap.verdict("s1", "c1").is_none());
    }
}
