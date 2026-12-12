//! What an unattended run may do: no one is there to ask, so whatever would ask is refused, and
//! the run ends at its turn and cost limits.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use oort_agent::hook::{BeforeLlm, HookAction};
use oort_agent::{ToolDecision, hook};
use oort_llm::{Message, ToolCall};
use oort_storage::analytics::AnalyticsStore;

/// Which tools an unattended run may use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolPolicy {
    /// Only read-only tools that do not look at the workspace.
    None,
    /// Read-only tools.
    ReadOnly,
    /// What the session's policy and the saved rules allow.
    ApprovalRules,
}

impl ToolPolicy {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "none" => Some(Self::None),
            "read_only" => Some(Self::ReadOnly),
            "approval_rules" => Some(Self::ApprovalRules),
            _ => None,
        }
    }
}

/// Read-only tools that look at the workspace, or start an agent that does.
const WORKSPACE_READERS: [&str; 8] = [
    "read_file",
    "search_in_file",
    "glob",
    "grep_files",
    "list_dir",
    crate::session_tools::PRESENT_FILE,
    crate::subagent::SPAWN_SUBAGENT,
    crate::acp::subagent::SPAWN_ACP_SUBAGENT,
];

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub policy: ToolPolicy,
    pub max_turns: u32,
    pub max_budget_usd: Option<f64>,
}

pub struct Guard {
    limits: Limits,
    /// What the session had cost before the run.
    base_cost: f64,
    turns: AtomicU32,
    stopped: Mutex<Option<String>>,
}

impl Guard {
    pub fn turns(&self) -> u32 {
        self.turns.load(Ordering::SeqCst)
    }

    /// Why the run was ended early.
    pub fn stopped(&self) -> Option<String> {
        self.stopped
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn stop(&self, reason: String) -> HookAction {
        *self.stopped.lock().unwrap_or_else(|e| e.into_inner()) = Some(reason.clone());
        HookAction::EndTurn(reason)
    }
}

/// The unattended runs going on now, by session.
pub struct Guards {
    analytics: Arc<dyn AnalyticsStore>,
    runs: Mutex<BTreeMap<String, Arc<Guard>>>,
}

impl Guards {
    pub fn new(analytics: Arc<dyn AnalyticsStore>) -> Self {
        Self {
            analytics,
            runs: Mutex::default(),
        }
    }

    fn runs(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Arc<Guard>>> {
        self.runs.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn get(&self, session_id: &str) -> Option<Arc<Guard>> {
        self.runs().get(session_id).cloned()
    }

    pub async fn cost(&self, session_id: &str) -> f64 {
        match self.analytics.session_costs().await {
            Ok(costs) => costs.get(session_id).copied().unwrap_or(0.0),
            Err(e) => {
                tracing::warn!(error = %e, "session cost unknown");
                0.0
            }
        }
    }

    /// Starts guarding a session; `None` when a run is already going on in it.
    pub async fn begin(self: &Arc<Self>, session_id: &str, limits: Limits) -> Option<Guarded> {
        let guard = Arc::new(Guard {
            limits,
            base_cost: self.cost(session_id).await,
            turns: AtomicU32::new(0),
            stopped: Mutex::default(),
        });
        let mut runs = self.runs();
        if runs.contains_key(session_id) {
            return None;
        }
        runs.insert(session_id.to_string(), guard.clone());
        drop(runs);
        Some(Guarded {
            guards: self.clone(),
            session_id: session_id.to_string(),
            guard,
        })
    }

    /// Ends the turn at the run's limits. The last model call is told to answer.
    pub async fn before_llm(&self, session_id: &str, ctx: &mut BeforeLlm<'_>) -> HookAction {
        let Some(g) = self.get(session_id) else {
            return hook::HookAction::Continue;
        };
        if let Some(budget) = g.limits.max_budget_usd {
            let spent = self.cost(session_id).await - g.base_cost;
            if spent >= budget {
                return g.stop(format!("budget of ${budget:.2} used up (${spent:.2})"));
            }
        }
        let max = g.limits.max_turns;
        let turn = g.turns.fetch_add(1, Ordering::SeqCst) + 1;
        if turn > max {
            g.turns.store(max, Ordering::SeqCst);
            return g.stop(format!("turn limit of {max} reached"));
        }
        if turn == max && max > 1 {
            ctx.append_tail(Message::user(
                "[Turn limit: this is the last turn of this unattended run. Do not call tools; \
                 reply now with the result so far and what remains open.]",
            ));
        }
        HookAction::Continue
    }

    /// Nobody can answer during an unattended run, so a call that would wait is refused.
    pub fn judge(
        &self,
        session_id: &str,
        call: &ToolCall,
        read_only: bool,
        decision: ToolDecision,
    ) -> ToolDecision {
        let Some(g) = self.get(session_id) else {
            return decision;
        };
        let deny = |reason: String| ToolDecision::Deny { reason };
        match g.limits.policy {
            ToolPolicy::None if !read_only || WORKSPACE_READERS.contains(&&*call.name) => {
                return deny(
                    "this unattended run may only use read-only tools outside the workspace".into(),
                );
            }
            ToolPolicy::ReadOnly if !read_only => {
                return deny("this unattended run may only use read-only tools".into());
            }
            _ => {}
        }
        match decision {
            ToolDecision::NeedHumanApproval { reason } => deny(format!(
                "nobody is here to approve this unattended run's calls ({reason}). Go on without \
                 it, or say in your answer what needs approval"
            )),
            ToolDecision::NeedUserInput { .. } => deny(
                "nobody is here to answer: decide yourself, and say in your answer what you assumed"
                    .into(),
            ),
            d => d,
        }
    }
}

/// Guards a session until dropped.
pub struct Guarded {
    guards: Arc<Guards>,
    session_id: String,
    pub guard: Arc<Guard>,
}

impl Guarded {
    /// What the run has cost so far.
    pub async fn cost(&self) -> f64 {
        (self.guards.cost(&self.session_id).await - self.guard.base_cost).max(0.0)
    }
}

impl Drop for Guarded {
    fn drop(&mut self) {
        self.guards.runs().remove(&self.session_id);
    }
}
