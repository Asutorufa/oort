//! Projection of sessions onto Mission Control cards (#199), from SQLite and the in-memory
//! runtime (loops, hubs, live external-agent connections). Nothing is written.

use std::collections::BTreeMap;

use oort_agent::{ApprovalPolicyKind, Phase, SessionMeta, SessionStatus, ToolDecision};
use oort_storage::acp::{AcpAgentRecord, ExternalAgentProtocol};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::batch::eligibility;
use super::tap::{DiffSummary, ReviewerVerdict};
use crate::api::{ApiError, SessionSummary};
use crate::external_agent::driver::GoalStatus;
use crate::external_agent::events::ExternalRateLimits;
use crate::manager::{ACP_PROVIDER, SessionManager};

/// Cards returned at most by default.
const DEFAULT_LIMIT: usize = 100;
/// Subagents listed on a card at most (the counts cover all of them).
const MAX_SUBAGENT_ITEMS: usize = 8;

#[derive(Debug, Clone, Default, Deserialize)]
pub struct BoardQuery {
    #[serde(default)]
    pub limit: Option<usize>,
    #[serde(default)]
    pub project_id: Option<String>,
    /// `native`, `acp` or `codex_app_server`.
    #[serde(default)]
    pub protocol: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CardWorkspace {
    /// `local`, `worktree` or `ssh`.
    pub kind: &'static str,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_branch: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PendingRequest {
    pub request_id: String,
    /// `approval` (approve / deny) or `elicitation` (needs an answer).
    pub kind: &'static str,
    pub tool_name: String,
    pub summary: String,
    pub reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sandbox_mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reviewer_verdict: Option<ReviewerVerdict>,
    /// The Codex subagent that raised it (`codex:tester`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub child_agent: Option<String>,
    pub batch_eligible: bool,
    pub is_secret: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CardGoal {
    pub summary: String,
    /// `active`, `paused`, `completed`, `cancelled` or `other`.
    pub status: GoalStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<String>,
    /// Whether the backend can pause / resume it.
    pub controllable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SubagentItem {
    pub session_id: String,
    pub title: String,
    pub status: &'static str,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct SubagentRollup {
    pub total: usize,
    pub running: usize,
    pub items: Vec<SubagentItem>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct CardMetrics {
    /// Seconds the current work has been going on (or since the last update when idle).
    pub elapsed_secs: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_pct: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MissionSessionCard {
    pub session_id: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    /// `needs_approval`, `running`, `idle` or `halted`.
    pub status: &'static str,
    /// `running_tool`, `thinking`, `compacting`, `waiting_guardian`, `retrying`,
    /// `starting_mcp`, `connecting`, `goal_continue`, `autonomous`, `process_warm`, …
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sub_status: Option<String>,
    /// What it is doing right now (the running tool, the waiting target).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    /// `native`, `acp` or `codex_app_server`.
    pub protocol: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_name: Option<String>,
    pub model: String,
    pub approval_policy: ApprovalPolicyKind,
    pub pinned: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace: Option<CardWorkspace>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff_summary: Option<DiffSummary>,
    pub pending_requests: Vec<PendingRequest>,
    pub queued_steers: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub goal: Option<CardGoal>,
    pub subagents: SubagentRollup,
    pub metrics: CardMetrics,
    /// Whether the external agent's process is up (`None` for native sessions).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub process_alive: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub halt_reason: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AccountQuota {
    pub agent_id: String,
    pub agent_name: String,
    pub protocol: &'static str,
    pub limits: ExternalRateLimits,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct BoardCounts {
    pub needs_approval: usize,
    pub running: usize,
    pub idle: usize,
    pub halted: usize,
    pub worktree_files: usize,
    pub spend_usd: f64,
    pub batch_eligible: usize,
}

/// `GET /api/mission-control/snapshot`.
#[derive(Debug, Clone, Serialize)]
pub struct MissionSnapshot {
    pub cards: Vec<MissionSessionCard>,
    pub account_quotas: Vec<AccountQuota>,
    pub counts: BoardCounts,
    pub generated_at: i64,
}

fn protocol_name(p: &ExternalAgentProtocol) -> &'static str {
    match p {
        ExternalAgentProtocol::Acp => "acp",
        ExternalAgentProtocol::CodexAppServer => "codex_app_server",
    }
}

fn status_name(s: SessionStatus) -> &'static str {
    s.as_str()
}

/// A top-level session the board shows.
fn is_board_session(meta: &SessionMeta) -> bool {
    !meta.archived && !meta.is_branch_hidden && meta.lineage.parent_session_id.is_none()
}

/// A one-line summary of what a tool call does.
pub fn call_summary(name: &str, args: &Value) -> String {
    let pick = [
        "command",
        "cmd",
        "path",
        "file_path",
        "url",
        "question",
        "query",
        "message",
    ]
    .iter()
    .find_map(|k| args.get(*k).and_then(Value::as_str));
    let text = match pick {
        Some(s) => s.to_string(),
        None if args.is_null() => name.to_string(),
        None => readable_args(args).unwrap_or_else(|| name.to_string()),
    };
    let one_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.chars().count() > 160 {
        let cut: String = one_line.chars().take(157).collect();
        format!("{cut}…")
    } else {
        one_line
    }
}

/// Arguments as `key: value · key: value` (strings unquoted, lists joined) rather than raw JSON,
/// or `None` when there is nothing to show.
fn readable_args(args: &Value) -> Option<String> {
    fn scalar(v: &Value) -> String {
        match v {
            Value::String(s) => s.clone(),
            Value::Array(a) => a.iter().map(scalar).collect::<Vec<_>>().join(", "),
            Value::Object(o) => o
                .iter()
                .map(|(k, v)| format!("{k}={}", scalar(v)))
                .collect::<Vec<_>>()
                .join(" "),
            other => other.to_string(),
        }
    }
    let text = match args {
        Value::Object(o) => o
            .iter()
            .filter(|(_, v)| !v.is_null())
            .map(|(k, v)| format!("{k}: {}", scalar(v)))
            .collect::<Vec<_>>()
            .join(" · "),
        other => scalar(other),
    };
    Some(text).filter(|t| !t.trim().is_empty())
}

/// `[codex:tester] Run tests` → `codex:tester`.
fn child_label(text: &str) -> Option<String> {
    let rest = text.trim_start().strip_prefix('[')?;
    let end = rest.find(']')?;
    Some(rest[..end].to_string()).filter(|s| !s.is_empty())
}

/// Whether a request asks for a secret (`format: "password"`, `isSecret`).
pub fn asks_secret(args: &Value, preview: Option<&Value>) -> bool {
    fn walk(v: &Value) -> bool {
        match v {
            Value::Object(map) => map.iter().any(|(k, v)| {
                (k == "format" && v.as_str() == Some("password"))
                    || ((k == "isSecret" || k == "is_secret") && v.as_bool() == Some(true))
                    || walk(v)
            }),
            Value::Array(items) => items.iter().any(walk),
            _ => false,
        }
    }
    walk(args) || preview.is_some_and(walk)
}

/// The sandbox a `run_command` call would run in (`offline`, `network`, `unsandboxed`).
fn sandbox_mode(name: &str, args: &Value) -> Option<String> {
    if name != "run_command" {
        return None;
    }
    let (network, unsandboxed) = oort_tools::sandboxing::command_flags(args);
    Some(
        if unsandboxed {
            "unsandboxed"
        } else if network {
            "network"
        } else {
            "offline"
        }
        .into(),
    )
}

/// Requests waiting on the human in the session's current phase.
pub(super) async fn pending_requests(
    m: &SessionManager,
    session_id: &str,
    phase: &Phase,
    external: bool,
) -> Vec<PendingRequest> {
    let Phase::AwaitingApproval { calls, decisions } = phase else {
        return vec![];
    };
    let mut out = Vec::new();
    for call in calls {
        let (kind, reason) = match decisions.get(&call.id) {
            Some(ToolDecision::NeedHumanApproval { reason }) => ("approval", reason.clone()),
            Some(ToolDecision::NeedUserInput { reason }) => ("elicitation", reason.clone()),
            _ => continue,
        };
        let preview = if external {
            m.acp().preview(session_id, &call.id)
        } else {
            None
        };
        let is_secret = asks_secret(&call.arguments, preview.as_ref());
        let verdict = m.mission().verdict(session_id, &call.id);
        let batch_eligible = eligibility(
            &call.name,
            &call.arguments,
            kind,
            is_secret,
            verdict.as_ref(),
            external,
        )
        .is_ok();
        let title = call
            .arguments
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or_default();
        out.push(PendingRequest {
            request_id: call.id.clone(),
            kind,
            tool_name: call.name.clone(),
            summary: call_summary(&call.name, &call.arguments),
            child_agent: child_label(title).or_else(|| child_label(&reason)),
            reason,
            sandbox_mode: sandbox_mode(&call.name, &call.arguments),
            reviewer_verdict: verdict,
            batch_eligible,
            is_secret,
        });
    }
    out
}

/// Lines changed in a local worktree against its base commit (`None` when git fails).
async fn worktree_diff(path: &str, base: &str) -> Option<DiffSummary> {
    let root = std::path::Path::new(path);
    let out = crate::workspace_obs::run_git(root, &["diff", "--numstat", "-M", base]).await?;
    if !out.status.success() {
        return None;
    }
    let stats = crate::workspace_obs::parse_numstat(&String::from_utf8_lossy(&out.stdout));
    let untracked =
        crate::workspace_obs::run_git(root, &["ls-files", "--others", "--exclude-standard"])
            .await
            .filter(|o| o.status.success())
            .map(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .filter(|l| !l.is_empty())
                    .count()
            })
            .unwrap_or(0);
    Some(DiffSummary {
        files: stats.len() + untracked,
        additions: stats.values().map(|(a, _)| a).sum(),
        deletions: stats.values().map(|(_, d)| d).sum(),
    })
}

async fn diff_for(m: &SessionManager, meta: &SessionMeta) -> Option<DiffSummary> {
    let w = meta.lineage.worktree.as_ref()?;
    if let Some(cached) = m.mission().cached_diff(&meta.id) {
        return cached;
    }
    let diff = worktree_diff(&w.path, &w.base_commit).await;
    m.mission().store_diff(&meta.id, diff);
    diff
}

fn last_segment(path: &str) -> String {
    path.trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(path)
        .to_string()
}

struct Lookups {
    projects: BTreeMap<String, String>,
    ssh_hosts: BTreeMap<String, String>,
    agents: BTreeMap<String, AcpAgentRecord>,
    costs: BTreeMap<String, f64>,
}

impl Lookups {
    async fn load(m: &SessionManager) -> Self {
        let r = m.registry();
        Self {
            projects: r
                .projects
                .list_projects()
                .await
                .unwrap_or_default()
                .into_iter()
                .map(|p| (p.id, p.name))
                .collect(),
            ssh_hosts: r
                .ssh_hosts
                .list_ssh_hosts()
                .await
                .unwrap_or_default()
                .into_iter()
                .map(|h| (h.id, h.name))
                .collect(),
            agents: r
                .acp_agents
                .list_acp_agents()
                .await
                .unwrap_or_default()
                .into_iter()
                .map(|a| (a.id.clone(), a))
                .collect(),
            costs: r.analytics.session_costs().await.unwrap_or_default(),
        }
    }

    fn workspace(&self, meta: &SessionMeta) -> Option<CardWorkspace> {
        let l = &meta.lineage;
        if let Some(w) = &l.worktree {
            return Some(CardWorkspace {
                kind: "worktree",
                label: w.branch.clone(),
                branch: Some(w.branch.clone()),
                base_branch: Some(w.base_ref.clone()).filter(|b| !b.is_empty()),
            });
        }
        if let Some(host) = &l.workspace_ssh_host_id {
            return Some(CardWorkspace {
                kind: "ssh",
                label: self
                    .ssh_hosts
                    .get(host)
                    .cloned()
                    .unwrap_or_else(|| host.clone()),
                branch: None,
                base_branch: None,
            });
        }
        let label = l
            .project_id
            .as_ref()
            .and_then(|p| self.projects.get(p).cloned())
            .or_else(|| l.workspace_root.as_deref().map(last_segment))?;
        Some(CardWorkspace {
            kind: "local",
            label,
            branch: None,
            base_branch: None,
        })
    }
}

/// Builds the whole board.
pub async fn snapshot(m: &SessionManager, q: &BoardQuery) -> Result<MissionSnapshot, ApiError> {
    let all = m.list().await?;
    let lookups = Lookups::load(m).await;
    let mut children: BTreeMap<&str, Vec<&SessionSummary>> = BTreeMap::new();
    for s in &all {
        if let Some(p) = &s.meta.lineage.parent_session_id {
            children.entry(p.as_str()).or_default().push(s);
        }
    }
    let mut top: Vec<&SessionSummary> = all.iter().filter(|s| is_board_session(&s.meta)).collect();
    if let Some(p) = q.project_id.as_deref().filter(|p| !p.is_empty()) {
        top.retain(|s| s.meta.lineage.project_id.as_deref() == Some(p));
    }
    top.sort_by_key(|s| std::cmp::Reverse(s.meta.updated_at));

    let ids: Vec<String> = top.iter().map(|s| s.meta.id.clone()).collect();
    let runtime = m.runtime_view(&ids).await;
    let now = crate::now_ms();
    let mut cards = Vec::new();
    let mut quotas: BTreeMap<String, (i64, AccountQuota)> = BTreeMap::new();
    for s in top {
        let meta = &s.meta;
        let id = meta.id.as_str();
        // External agent: its record, live connection and goal.
        let (agent, binding) = if meta.provider == ACP_PROVIDER {
            let binding = m.acp_binding(id).await;
            let agent = binding
                .acp_agent_id
                .as_ref()
                .and_then(|a| lookups.agents.get(a));
            (agent, Some(binding))
        } else {
            (None, None)
        };
        let protocol = match (agent, &binding) {
            (Some(a), _) => protocol_name(&a.options.protocol),
            (None, Some(_)) => "acp",
            (None, None) => "native",
        };
        if let Some(want) = q
            .protocol
            .as_deref()
            .filter(|p| !p.is_empty() && *p != "all")
            && want != protocol
        {
            continue;
        }
        let conn = if binding.is_some() {
            m.acp().get(id).await
        } else {
            None
        };
        let live_state = conn.as_ref().map(|c| c.snapshot());
        let goal = live_state.as_ref().and_then(|s| {
            s.goal.as_ref().map(|g| CardGoal {
                summary: g.objective.clone(),
                status: g.status.clone(),
                progress: g.progress.clone(),
                controllable: s.goal_capability.is_some(),
            })
        });
        if let (Some(a), Some(limits)) = (
            agent,
            live_state.as_ref().and_then(|s| s.rate_limits.clone()),
        ) {
            let newer = quotas
                .get(&a.id)
                .is_none_or(|(at, _)| *at < meta.updated_at);
            if newer {
                quotas.insert(
                    a.id.clone(),
                    (
                        meta.updated_at,
                        AccountQuota {
                            agent_id: a.id.clone(),
                            agent_name: a.name.clone(),
                            protocol,
                            limits,
                        },
                    ),
                );
            }
        }

        // Status and what it is doing.
        let active = runtime.active.contains(id);
        let error = runtime.errors.get(id);
        let live = runtime.live.get(id);
        let goal_running = goal
            .as_ref()
            .is_some_and(|g| g.status == GoalStatus::Active);
        let mut halt_reason = None;
        let mut sub_status: Option<String> = None;
        let mut step: Option<String> = None;
        let status = match meta.status {
            SessionStatus::NeedsApproval => "needs_approval",
            SessionStatus::Halted => {
                halt_reason =
                    Some(error.map_or_else(|| "halted".to_string(), |e| e.message.clone()));
                "halted"
            }
            _ if error.is_some_and(|e| e.retry_at.is_some()) => {
                sub_status = Some("retrying".into());
                step = error.map(|e| e.message.clone());
                "running"
            }
            _ if error.is_some() && !active => {
                halt_reason = error.map(|e| e.message.clone());
                "halted"
            }
            SessionStatus::Running if active => "running",
            // Between autonomous goal turns the card stays in Running (#176).
            _ if goal_running && conn.is_some() => {
                sub_status = Some("goal_continue".into());
                "running"
            }
            SessionStatus::Running => "running",
            SessionStatus::Idle => "idle",
        };
        if let Some(live) = live.filter(|_| status == "running" && sub_status.is_none()) {
            if let Some(w) = &live.waiting {
                sub_status = Some(
                    match w.kind {
                        oort_agent::WaitingKind::StartingMcp => "starting_mcp",
                        oort_agent::WaitingKind::ConnectingAcp => "connecting",
                        oort_agent::WaitingKind::ReviewingApproval => "waiting_guardian",
                        oort_agent::WaitingKind::Retrying => "retrying",
                    }
                    .into(),
                );
                step = w.target.clone();
            } else if live.compacting {
                sub_status = Some("compacting".into());
            } else if let Some(tool) = live.running_tools.last() {
                sub_status = Some(
                    if tool.name == "sleep" {
                        "sleeping"
                    } else {
                        "running_tool"
                    }
                    .into(),
                );
                step = Some(format!(
                    "{} · {}",
                    tool.name,
                    call_summary(&tool.name, &tool.arguments)
                ));
            } else if !live.thinking.is_empty() && live.text.is_empty() {
                sub_status = Some("thinking".into());
            } else if live.turn.is_some() {
                sub_status = Some("generating".into());
            } else if protocol != "native" {
                // An external agent between notifications (quiet window, #172).
                sub_status = Some("autonomous".into());
            }
        }
        if status == "idle" && conn.is_some() {
            sub_status = Some("process_warm".into());
        }

        // Requests and queued input (only sessions that wait on the human load their state).
        let (pending, queued) = if status == "needs_approval" {
            match m.store().load_state(id).await {
                Ok(stored) => (
                    pending_requests(m, id, &stored.state.phase, binding.is_some()).await,
                    stored.state.pending_steers.len(),
                ),
                Err(_) => (vec![], 0),
            }
        } else {
            (vec![], 0)
        };

        let mut subagents = SubagentRollup::default();
        for c in children.get(id).map(Vec::as_slice).unwrap_or_default() {
            let child_status = if c.active && c.meta.status != SessionStatus::NeedsApproval {
                "running"
            } else {
                status_name(c.meta.status)
            };
            subagents.total += 1;
            if child_status == "running" {
                subagents.running += 1;
            }
            if subagents.items.len() < MAX_SUBAGENT_ITEMS {
                subagents.items.push(SubagentItem {
                    session_id: c.meta.id.clone(),
                    title: c.meta.title.clone(),
                    status: child_status,
                });
            }
        }

        let started = m.mission().turn_started(id).filter(|_| status != "idle");
        let since = started.unwrap_or(meta.updated_at);
        let context_pct = binding
            .as_ref()
            .and_then(|b| b.acp_usage.as_ref())
            .and_then(|u| {
                let used = u.get("used")?.as_f64()?;
                let size = u.get("size")?.as_f64()?;
                (size > 0.0).then(|| (used / size * 100.0).clamp(0.0, 100.0))
            });
        cards.push(MissionSessionCard {
            session_id: meta.id.clone(),
            title: meta.title.clone(),
            project_id: meta.lineage.project_id.clone(),
            status,
            sub_status,
            step,
            protocol,
            agent_name: agent.map(|a| a.name.clone()),
            model: meta.model.clone(),
            approval_policy: meta.approval_policy,
            pinned: meta.pinned,
            workspace: lookups.workspace(meta),
            diff_summary: diff_for(m, meta).await,
            pending_requests: pending,
            queued_steers: queued,
            goal,
            subagents,
            metrics: CardMetrics {
                elapsed_secs: ((now - since).max(0) / 1000) as u64,
                cost_usd: lookups.costs.get(id).copied().filter(|c| *c > 0.0),
                context_pct,
            },
            process_alive: binding.as_ref().map(|_| conn.is_some()),
            halt_reason,
            created_at: meta.created_at,
            updated_at: meta.updated_at,
        });
        if cards.len() >= q.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, 500) {
            break;
        }
    }

    let mut counts = BoardCounts::default();
    for c in &cards {
        match c.status {
            "needs_approval" => counts.needs_approval += 1,
            "running" => counts.running += 1,
            "halted" => counts.halted += 1,
            _ => counts.idle += 1,
        }
        counts.worktree_files += c.diff_summary.map_or(0, |d| d.files);
        counts.spend_usd += c.metrics.cost_usd.unwrap_or(0.0);
        counts.batch_eligible += c
            .pending_requests
            .iter()
            .filter(|r| r.batch_eligible)
            .count();
    }
    Ok(MissionSnapshot {
        cards,
        account_quotas: quotas.into_values().map(|(_, q)| q).collect(),
        counts,
        generated_at: now,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn summaries_prefer_the_command_and_stay_short() {
        assert_eq!(
            call_summary("run_command", &json!({"command": "cargo  test\n -p x"})),
            "cargo test -p x"
        );
        let long = "x".repeat(400);
        assert!(
            call_summary("write", &json!({"path": long}))
                .chars()
                .count()
                <= 160
        );
        // Other arguments read as `key: value`, never as raw JSON.
        assert_eq!(
            call_summary("run_command", &json!({"text": "run_command"})),
            "text: run_command"
        );
        assert_eq!(
            call_summary("edit", &json!({"files": ["a.rs", "b.rs"]})),
            "files: a.rs, b.rs"
        );
        assert_eq!(
            call_summary("edit", &json!({"dry_run": true})),
            "dry_run: true"
        );
        assert_eq!(call_summary("noop", &json!({})), "noop");
    }

    #[test]
    fn secrets_are_detected_anywhere_in_the_schema() {
        let args = json!({"elicitation": {"schema": {"properties": {"token": {"type": "string", "format": "password"}}}}});
        assert!(asks_secret(&args, None));
        assert!(asks_secret(
            &json!({}),
            Some(&json!({"questions": [{"isSecret": true}]}))
        ));
        assert!(!asks_secret(&json!({"command": "ls"}), None));
    }

    #[test]
    fn child_labels_come_from_the_bracket_prefix() {
        assert_eq!(
            child_label("[codex:tester] Run tests").as_deref(),
            Some("codex:tester")
        );
        assert_eq!(child_label("Run tests"), None);
    }
}
