//! Server notifications (`thread/*`, `turn/*`, `item/*`, …).

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::*;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoApprovalReview {
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub risk_level: Option<String>,
    #[serde(default)]
    pub user_authorization: Option<String>,
    #[serde(default)]
    pub rationale: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanStepItem {
    pub step: String,
    pub status: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenUsageBreakdown {
    #[serde(default)]
    pub total_tokens: u64,
    #[serde(default)]
    pub input_tokens: u64,
    #[serde(default)]
    pub cached_input_tokens: u64,
    #[serde(default)]
    pub output_tokens: u64,
    #[serde(default)]
    pub reasoning_output_tokens: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadTokenUsagePayload {
    #[serde(default)]
    pub total: Option<TokenUsageBreakdown>,
    #[serde(default)]
    pub last: Option<TokenUsageBreakdown>,
    #[serde(default)]
    pub model_context_window: Option<u64>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Parsed server notification. Unknown method names or unexpected payloads cleanly yield
/// [`CodexNotification::Unknown`].
#[derive(Debug, Clone)]
pub enum CodexNotification {
    ThreadStarted {
        thread: Box<ThreadObject>,
    },
    ThreadNameUpdated {
        thread_id: String,
        name: Option<String>,
    },
    ThreadTokenUsageUpdated {
        thread_id: Option<String>,
        turn_id: Option<String>,
        token_usage: ThreadTokenUsagePayload,
        raw: Value,
    },
    ThreadGoalUpdated {
        thread_id: String,
        goal: ThreadGoal,
    },
    ThreadGoalCleared {
        thread_id: String,
    },
    TurnStarted {
        thread_id: Option<String>,
        turn: TurnObject,
    },
    TurnCompleted {
        thread_id: Option<String>,
        turn: TurnObject,
    },
    TurnDiffUpdated {
        thread_id: Option<String>,
        turn_id: Option<String>,
        diff: String,
    },
    TurnPlanUpdated {
        thread_id: Option<String>,
        turn_id: Option<String>,
        explanation: Option<String>,
        plan: Vec<PlanStepItem>,
    },
    ItemStarted {
        thread_id: Option<String>,
        turn_id: Option<String>,
        item: ThreadItem,
    },
    ItemCompleted {
        thread_id: Option<String>,
        turn_id: Option<String>,
        item: ThreadItem,
    },
    AgentMessageDelta {
        thread_id: Option<String>,
        turn_id: Option<String>,
        item_id: Option<String>,
        delta: String,
    },
    PlanDelta {
        thread_id: Option<String>,
        turn_id: Option<String>,
        item_id: Option<String>,
        delta: String,
    },
    ReasoningSummaryTextDelta {
        thread_id: Option<String>,
        turn_id: Option<String>,
        item_id: Option<String>,
        delta: String,
    },
    ReasoningTextDelta {
        thread_id: Option<String>,
        turn_id: Option<String>,
        item_id: Option<String>,
        delta: String,
    },
    CommandExecutionOutputDelta {
        thread_id: Option<String>,
        turn_id: Option<String>,
        item_id: String,
        delta: String,
    },
    FileChangeOutputDelta {
        thread_id: Option<String>,
        turn_id: Option<String>,
        item_id: String,
        delta: String,
    },
    McpToolCallProgress {
        thread_id: Option<String>,
        turn_id: Option<String>,
        item_id: String,
        message: String,
    },
    TerminalInteraction {
        thread_id: Option<String>,
        turn_id: Option<String>,
        item_id: String,
        process_id: Option<String>,
        stdin: String,
    },
    /// `item/autoApprovalReview/started`: Guardian automated approval review began.
    AutoApprovalReviewStarted {
        thread_id: Option<String>,
        turn_id: Option<String>,
        review_id: String,
        target_item_id: Option<String>,
        review: AutoApprovalReview,
        action: Value,
    },
    /// `item/autoApprovalReview/completed`: Guardian automated approval review finished.
    AutoApprovalReviewCompleted {
        thread_id: Option<String>,
        turn_id: Option<String>,
        review_id: String,
        target_item_id: Option<String>,
        decision_source: Option<String>,
        review: AutoApprovalReview,
        action: Value,
    },
    ThreadCompacted {
        thread_id: Option<String>,
        turn_id: Option<String>,
    },
    ModelRerouted {
        thread_id: Option<String>,
        from_model: Option<String>,
        to_model: Option<String>,
        reason: Option<String>,
    },
    ServerRequestResolved {
        thread_id: Option<String>,
        request_id: Option<RpcId>,
    },
    Error {
        message: String,
        will_retry: bool,
        thread_id: Option<String>,
        raw: Value,
    },
    /// `warning`: something the user should know about, optionally for one thread.
    Warning {
        message: String,
        thread_id: Option<String>,
        raw: Value,
    },
    /// `mcpServer/startupStatus/updated`: an MCP server is `starting`, `ready`, `failed` or
    /// `cancelled`.
    McpServerStartupStatus {
        thread_id: Option<String>,
        name: String,
        status: String,
        error: Option<String>,
    },
    /// `hook/completed`: a hook run ended (`completed`, `failed`, `blocked`, `stopped`).
    HookCompleted {
        thread_id: Option<String>,
        event_name: Option<String>,
        status: String,
        status_message: Option<String>,
    },
    /// `account/rateLimits/updated`: a sparse rolling update of the account's limits.
    AccountRateLimitsUpdated {
        rate_limits: RateLimitsSnapshot,
    },
    /// `skills/changed`: available skills changed on disk; clients should re-query `skills/list`.
    SkillsChanged,
    /// A known notification Oort has no use for (thread status, hooks, MCP startup, …).
    Ignored {
        method: String,
    },
    Unknown {
        method: String,
        params: Value,
    },
}

/// Notifications Codex sends that carry nothing Oort shows or acts on.
const QUIET_METHODS: [&str; 7] = [
    "thread/status/changed",
    "thread/readState/changed",
    "thread/settings/updated",
    "hook/started",
    "turn/moderationMetadata",
    "remoteControl/status/changed",
    "account/updated",
];

impl CodexNotification {
    pub fn parse(method: String, params: Value) -> Self {
        let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(ToString::to_string);
        match method.as_str() {
            "thread/started" => {
                if let Some(t) = params
                    .get("thread")
                    .and_then(|t| serde_json::from_value::<ThreadObject>(t.clone()).ok())
                {
                    return Self::ThreadStarted {
                        thread: Box::new(t),
                    };
                }
            }
            "thread/name/updated" => {
                if let Some(thread_id) = s(&params, "threadId") {
                    let name = s(&params, "threadName").or_else(|| s(&params, "name"));
                    return Self::ThreadNameUpdated { thread_id, name };
                }
            }
            "thread/tokenUsage/updated" => {
                let usage_val = params
                    .get("tokenUsage")
                    .cloned()
                    .unwrap_or_else(|| params.clone());
                if let Ok(token_usage) =
                    serde_json::from_value::<ThreadTokenUsagePayload>(usage_val)
                {
                    return Self::ThreadTokenUsageUpdated {
                        thread_id: s(&params, "threadId"),
                        turn_id: s(&params, "turnId"),
                        token_usage,
                        raw: params,
                    };
                }
            }
            "thread/goal/updated" => {
                if let (Some(thread_id), Some(goal)) = (
                    s(&params, "threadId"),
                    params
                        .get("goal")
                        .and_then(|g| serde_json::from_value::<ThreadGoal>(g.clone()).ok()),
                ) {
                    return Self::ThreadGoalUpdated { thread_id, goal };
                }
            }
            "thread/goal/cleared" => {
                if let Some(thread_id) = s(&params, "threadId") {
                    return Self::ThreadGoalCleared { thread_id };
                }
            }
            "turn/started" => {
                if let Some(turn) = params
                    .get("turn")
                    .and_then(|t| serde_json::from_value::<TurnObject>(t.clone()).ok())
                {
                    return Self::TurnStarted {
                        thread_id: s(&params, "threadId"),
                        turn,
                    };
                }
            }
            "turn/completed" => {
                if let Some(turn) = params
                    .get("turn")
                    .and_then(|t| serde_json::from_value::<TurnObject>(t.clone()).ok())
                {
                    return Self::TurnCompleted {
                        thread_id: s(&params, "threadId"),
                        turn,
                    };
                }
            }
            "turn/diff/updated" => {
                if let Some(diff) = s(&params, "diff") {
                    return Self::TurnDiffUpdated {
                        thread_id: s(&params, "threadId"),
                        turn_id: s(&params, "turnId"),
                        diff,
                    };
                }
            }
            "turn/plan/updated" => {
                if let Some(plan) = params
                    .get("plan")
                    .and_then(|p| serde_json::from_value::<Vec<PlanStepItem>>(p.clone()).ok())
                {
                    return Self::TurnPlanUpdated {
                        thread_id: s(&params, "threadId"),
                        turn_id: s(&params, "turnId"),
                        explanation: s(&params, "explanation"),
                        plan,
                    };
                }
            }
            "item/started" => {
                if let Some(item) = params.get("item").cloned() {
                    return Self::ItemStarted {
                        thread_id: s(&params, "threadId"),
                        turn_id: s(&params, "turnId"),
                        item: ThreadItem::from_value(item),
                    };
                }
            }
            "item/completed" => {
                if let Some(item) = params.get("item").cloned() {
                    return Self::ItemCompleted {
                        thread_id: s(&params, "threadId"),
                        turn_id: s(&params, "turnId"),
                        item: ThreadItem::from_value(item),
                    };
                }
            }
            "item/agentMessage/delta" => {
                if let Some(delta) = s(&params, "delta") {
                    return Self::AgentMessageDelta {
                        thread_id: s(&params, "threadId"),
                        turn_id: s(&params, "turnId"),
                        item_id: s(&params, "itemId"),
                        delta,
                    };
                }
            }
            "item/plan/delta" => {
                if let Some(delta) = s(&params, "delta") {
                    return Self::PlanDelta {
                        thread_id: s(&params, "threadId"),
                        turn_id: s(&params, "turnId"),
                        item_id: s(&params, "itemId"),
                        delta,
                    };
                }
            }
            "item/reasoning/summaryTextDelta" => {
                if let Some(delta) = s(&params, "delta") {
                    return Self::ReasoningSummaryTextDelta {
                        thread_id: s(&params, "threadId"),
                        turn_id: s(&params, "turnId"),
                        item_id: s(&params, "itemId"),
                        delta,
                    };
                }
            }
            "item/reasoning/textDelta" => {
                if let Some(delta) = s(&params, "delta") {
                    return Self::ReasoningTextDelta {
                        thread_id: s(&params, "threadId"),
                        turn_id: s(&params, "turnId"),
                        item_id: s(&params, "itemId"),
                        delta,
                    };
                }
            }
            "item/commandExecution/outputDelta" => {
                if let (Some(item_id), Some(delta)) = (s(&params, "itemId"), s(&params, "delta")) {
                    return Self::CommandExecutionOutputDelta {
                        thread_id: s(&params, "threadId"),
                        turn_id: s(&params, "turnId"),
                        item_id,
                        delta,
                    };
                }
            }
            "item/fileChange/outputDelta" => {
                if let (Some(item_id), Some(delta)) = (s(&params, "itemId"), s(&params, "delta")) {
                    return Self::FileChangeOutputDelta {
                        thread_id: s(&params, "threadId"),
                        turn_id: s(&params, "turnId"),
                        item_id,
                        delta,
                    };
                }
            }
            "item/mcpToolCall/progress" => {
                if let (Some(item_id), Some(message)) =
                    (s(&params, "itemId"), s(&params, "message"))
                {
                    return Self::McpToolCallProgress {
                        thread_id: s(&params, "threadId"),
                        turn_id: s(&params, "turnId"),
                        item_id,
                        message,
                    };
                }
            }
            "item/commandExecution/terminalInteraction" => {
                if let (Some(item_id), Some(stdin)) = (s(&params, "itemId"), s(&params, "stdin")) {
                    return Self::TerminalInteraction {
                        thread_id: s(&params, "threadId"),
                        turn_id: s(&params, "turnId"),
                        item_id,
                        process_id: s(&params, "processId"),
                        stdin,
                    };
                }
            }
            "item/autoApprovalReview/started" => {
                if let Some(review_id) =
                    s(&params, "reviewId").or_else(|| s(&params, "targetItemId"))
                {
                    let review = params
                        .get("review")
                        .and_then(|r| serde_json::from_value::<AutoApprovalReview>(r.clone()).ok())
                        .unwrap_or_default();
                    return Self::AutoApprovalReviewStarted {
                        thread_id: s(&params, "threadId"),
                        turn_id: s(&params, "turnId"),
                        review_id,
                        target_item_id: s(&params, "targetItemId"),
                        review,
                        action: params.get("action").cloned().unwrap_or(Value::Null),
                    };
                }
            }
            "item/autoApprovalReview/completed" => {
                if let Some(review_id) =
                    s(&params, "reviewId").or_else(|| s(&params, "targetItemId"))
                {
                    let review = params
                        .get("review")
                        .and_then(|r| serde_json::from_value::<AutoApprovalReview>(r.clone()).ok())
                        .unwrap_or_default();
                    return Self::AutoApprovalReviewCompleted {
                        thread_id: s(&params, "threadId"),
                        turn_id: s(&params, "turnId"),
                        review_id,
                        target_item_id: s(&params, "targetItemId"),
                        decision_source: s(&params, "decisionSource"),
                        review,
                        action: params.get("action").cloned().unwrap_or(Value::Null),
                    };
                }
            }
            "thread/compacted" => {
                return Self::ThreadCompacted {
                    thread_id: s(&params, "threadId"),
                    turn_id: s(&params, "turnId"),
                };
            }
            "model/rerouted" => {
                return Self::ModelRerouted {
                    thread_id: s(&params, "threadId"),
                    from_model: s(&params, "fromModel"),
                    to_model: s(&params, "toModel"),
                    reason: s(&params, "reason"),
                };
            }
            "serverRequest/resolved" => {
                let request_id = params
                    .get("requestId")
                    .and_then(|v| serde_json::from_value::<RpcId>(v.clone()).ok());
                return Self::ServerRequestResolved {
                    thread_id: s(&params, "threadId"),
                    request_id,
                };
            }
            "error" => {
                let message = params
                    .get("error")
                    .and_then(|e| e.get("message"))
                    .and_then(Value::as_str)
                    .or_else(|| params.get("message").and_then(Value::as_str))
                    .unwrap_or("codex app-server error")
                    .to_string();
                let will_retry = params
                    .get("willRetry")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                return Self::Error {
                    message,
                    will_retry,
                    thread_id: s(&params, "threadId"),
                    raw: params,
                };
            }
            "warning" | "guardianWarning" => {
                if let Some(message) = s(&params, "message") {
                    return Self::Warning {
                        message,
                        thread_id: s(&params, "threadId").or_else(|| s(&params, "thread_id")),
                        raw: params,
                    };
                }
            }
            "configWarning" => {
                if let Some(summary) = s(&params, "summary") {
                    let message = match s(&params, "details") {
                        Some(d) if !d.is_empty() => format!("{summary}: {d}"),
                        _ => summary,
                    };
                    return Self::Warning {
                        message,
                        thread_id: None,
                        raw: params,
                    };
                }
            }
            "mcpServer/startupStatus/updated" => {
                if let (Some(name), Some(status)) = (s(&params, "name"), s(&params, "status")) {
                    return Self::McpServerStartupStatus {
                        thread_id: s(&params, "threadId"),
                        name,
                        status,
                        error: s(&params, "error"),
                    };
                }
            }
            "hook/completed" => {
                if let Some(run) = params.get("run") {
                    return Self::HookCompleted {
                        thread_id: s(&params, "threadId"),
                        event_name: s(run, "eventName"),
                        status: s(run, "status").unwrap_or_default(),
                        status_message: s(run, "statusMessage"),
                    };
                }
            }
            "account/rateLimits/updated" => {
                let snapshot = params
                    .get("rateLimits")
                    .or_else(|| params.get("rate_limits"))
                    .and_then(RateLimitsSnapshot::parse);
                if let Some(rate_limits) = snapshot {
                    return Self::AccountRateLimitsUpdated { rate_limits };
                }
            }
            "skills/changed" => return Self::SkillsChanged,
            m if QUIET_METHODS.contains(&m) => return Self::Ignored { method },
            _ => {}
        }
        Self::Unknown { method, params }
    }
}
