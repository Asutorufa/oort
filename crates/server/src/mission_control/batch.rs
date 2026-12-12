//! `POST /api/mission-control/batch-approve`: approves several low-risk tool calls at once.
//!
//! The client's `batch_eligible` flag is never trusted: every request is re-checked against the
//! session's current phase and Oort's approval invariants before it is approved.

use oort_agent::{ApprovalDecision, Phase, ToolDecision};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::card::asks_secret;
use super::tap::ReviewerVerdict;
use crate::api::InputRequest;
use crate::manager::{ACP_PROVIDER, SessionManager};

/// Highest reviewer deny probability a batch approval accepts.
pub const MAX_BATCH_P_DENY: f64 = 0.05;

/// Requests in one batch at most.
pub const MAX_BATCH: usize = 50;

/// Why a request cannot be approved in a batch (`Ok` when it can).
pub fn eligibility(
    tool_name: &str,
    args: &Value,
    kind: &str,
    is_secret: bool,
    verdict: Option<&ReviewerVerdict>,
    external: bool,
) -> Result<(), &'static str> {
    if kind != "approval"
        || tool_name == oort_tools::ASK_USER
        || tool_name == oort_tools::PROPOSE_PLAN
    {
        return Err("it needs an answer, not an approval");
    }
    if is_secret {
        return Err("it asks for a secret");
    }
    if external {
        // External agents' permissions are never classified by Oort's reviewer.
        return Err("external agent permissions are approved one by one");
    }
    if oort_tools::ALWAYS_ASK.contains(&tool_name) && tool_name != "run_command" {
        return Err("this tool always needs a human");
    }
    if crate::session_tools::is_approval_widget(tool_name, args) {
        return Err("it proposes a change for review");
    }
    if tool_name == "run_command" && oort_tools::sandboxing::command_flags(args).1 {
        return Err("it runs outside the sandbox");
    }
    let Some(v) = verdict else {
        return Err("no reviewer classified it");
    };
    let reviewed = matches!(v.source.as_str(), "reviewer" | "reviewer_cache");
    let low_risk = v.decision != "deny" && v.p_deny.is_some_and(|p| p <= MAX_BATCH_P_DENY);
    if !reviewed || !low_risk {
        return Err("the reviewer did not classify it as low risk");
    }
    Ok(())
}

#[derive(Debug, Clone, Deserialize)]
pub struct BatchItem {
    pub session_id: String,
    pub request_id: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct BatchApproveRequest {
    pub items: Vec<BatchItem>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BatchItemResult {
    pub session_id: String,
    pub request_id: String,
    pub approved: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BatchApproveResponse {
    pub approved: usize,
    pub rejected: usize,
    pub results: Vec<BatchItemResult>,
}

/// Checks one request against the session's current state.
async fn check(m: &SessionManager, item: &BatchItem) -> Result<(), String> {
    let stored = m
        .store()
        .load_state(&item.session_id)
        .await
        .map_err(|e| e.to_string())?;
    let Phase::AwaitingApproval { calls, decisions } = &stored.state.phase else {
        return Err("the session is not waiting for approval".into());
    };
    let call = calls
        .iter()
        .find(|c| c.id == item.request_id)
        .ok_or("no such pending request")?;
    let kind = match decisions.get(&call.id) {
        Some(ToolDecision::NeedHumanApproval { .. }) => "approval",
        Some(ToolDecision::NeedUserInput { .. }) => "elicitation",
        _ => return Err("the request is no longer pending".into()),
    };
    let external = stored.meta.provider == ACP_PROVIDER;
    let preview = if external {
        m.acp().preview(&item.session_id, &call.id)
    } else {
        None
    };
    let verdict = m.mission().verdict(&item.session_id, &call.id);
    eligibility(
        &call.name,
        &call.arguments,
        kind,
        asks_secret(&call.arguments, preview.as_ref()),
        verdict.as_ref(),
        external,
    )
    .map_err(str::to_string)
}

pub async fn batch_approve(m: &SessionManager, req: BatchApproveRequest) -> BatchApproveResponse {
    let mut results = Vec::new();
    for item in req.items.into_iter().take(MAX_BATCH) {
        let outcome = match check(m, &item).await {
            Ok(()) => m
                .input(
                    &item.session_id,
                    InputRequest::Approval {
                        call_id: item.request_id.clone(),
                        decision: ApprovalDecision::Approve,
                    },
                )
                .await
                .map_err(|e| e.to_string()),
            Err(e) => Err(e),
        };
        results.push(BatchItemResult {
            session_id: item.session_id,
            request_id: item.request_id,
            approved: outcome.is_ok(),
            error: outcome.err(),
        });
    }
    let approved = results.iter().filter(|r| r.approved).count();
    BatchApproveResponse {
        approved,
        rejected: results.len() - approved,
        results,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn verdict(source: &str, decision: &str, p: Option<f64>) -> ReviewerVerdict {
        ReviewerVerdict {
            decision: decision.into(),
            source: source.into(),
            reason: None,
            latency_ms: 3,
            p_deny: p,
        }
    }

    #[test]
    fn only_reviewed_low_risk_approvals_are_eligible() {
        let cmd = json!({"command": "cargo test"});
        let low = verdict("reviewer", "ask", Some(0.01));
        assert!(eligibility("run_command", &cmd, "approval", false, Some(&low), false).is_ok());
        // No verdict, a high deny probability, or a rule verdict: not eligible.
        assert!(eligibility("run_command", &cmd, "approval", false, None, false).is_err());
        let high = verdict("reviewer", "ask", Some(0.4));
        assert!(eligibility("run_command", &cmd, "approval", false, Some(&high), false).is_err());
        let rule = verdict("remote", "ask", Some(0.0));
        assert!(eligibility("run_command", &cmd, "approval", false, Some(&rule), false).is_err());
    }

    #[test]
    fn invariants_are_never_batch_approved() {
        let low = verdict("reviewer", "ask", Some(0.0));
        let args = json!({});
        assert!(
            eligibility(
                oort_tools::ASK_USER,
                &args,
                "approval",
                false,
                Some(&low),
                false
            )
            .is_err()
        );
        assert!(eligibility("write_file", &args, "elicitation", false, Some(&low), false).is_err());
        assert!(eligibility("write_file", &args, "approval", true, Some(&low), false).is_err());
        assert!(eligibility("write_file", &args, "approval", false, Some(&low), true).is_err());
        for tool in oort_tools::ALWAYS_ASK
            .iter()
            .filter(|t| **t != "run_command")
        {
            assert!(eligibility(tool, &args, "approval", false, Some(&low), false).is_err());
        }
        let unsandboxed = json!({"command": "rm -rf build", "sandbox": false});
        assert!(
            eligibility(
                "run_command",
                &unsandboxed,
                "approval",
                false,
                Some(&low),
                false
            )
            .is_err()
        );
    }
}
