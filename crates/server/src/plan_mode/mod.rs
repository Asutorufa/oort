//! Plan and Act mode (#201).
//!
//! In Plan Mode the agent explores read-only and proposes a plan (`propose_plan`) that the user
//! reviews as a card: approving it switches the session to Act. The mode is enforced when tools
//! are dispatched ([`barrier`]) and announced to the model in the user's next message
//! ([`directive`]), so neither the system prompt nor the frozen tool catalog ever changes.

mod commands;
mod review;
mod routes;

pub(crate) use review::result;
pub use review::{
    PlanDecision, PlanReview, ResolvePlanRequest, approved_steps, dismissed, proposed_plan, review,
};
pub use routes::{SetModeRequest, routes};

use oort_agent::{AgentState, SessionMode, ToolDecision};
use oort_llm::{ContentPart, Message, Role, ToolCall};

use crate::approval::ApprovalHandle;

pub const BLOCKED_IN_PLAN_MODE: &str = "Blocked: session is currently in Plan Mode (read-only). \
Do not modify files yet—finish exploration and call propose_plan when ready.";

pub const BLOCKED_HANDED_OFF: &str = "Blocked: the workspace was handed off and another session works \
in it, so this one may only read it. Do not retry; tell the user to return the handoff (or take the \
workspace back) first.";

/// What Plan Mode, a handoff (#200) and `propose_plan` decide before any approval policy or
/// rule: `None` lets the call go on to them.
pub fn barrier(handle: &ApprovalHandle, call: &ToolCall, read_only: bool) -> Option<ToolDecision> {
    if call.name == oort_tools::PROPOSE_PLAN {
        return Some(match oort_tools::ProposedPlan::parse(&call.arguments) {
            Ok(_) => ToolDecision::NeedUserInput {
                reason: "the proposed plan needs your review".into(),
            },
            Err(e) => ToolDecision::Deny {
                reason: e.to_string(),
            },
        });
    }
    let reason = if handle.handed_off() {
        BLOCKED_HANDED_OFF
    } else if handle.mode() == SessionMode::Plan {
        BLOCKED_IN_PLAN_MODE
    } else {
        return None;
    };
    // A command that can only read goes on to the usual command approval.
    let allowed =
        read_only || (call.name == "run_command" && commands::is_read_only(&call.arguments));
    (!allowed).then(|| ToolDecision::Deny {
        reason: reason.into(),
    })
}

const TAG: &str = "<session_mode mode=\"";

/// The mode the model was last told about in the current epoch (sessions start in Act).
fn announced(state: &AgentState) -> SessionMode {
    let from = state.latest_checkpoint().map_or(0, |c| c.up_to_index);
    state.messages()[from..]
        .iter()
        .chain(&state.pending_steers)
        .rev()
        .find_map(announced_by)
        .unwrap_or_default()
}

fn announced_by(m: &Message) -> Option<SessionMode> {
    if m.role == Role::User {
        let text = m.text();
        let rest = &text[text.rfind(TAG)? + TAG.len()..];
        return SessionMode::parse(rest.split('"').next()?).ok();
    }
    m.content.iter().find_map(|p| match p {
        ContentPart::ToolResult(r) if review::approved(r).is_some() => Some(SessionMode::Act),
        _ => None,
    })
}

/// The block that tells the model about `mode`. `can_propose`: the session's frozen catalog has
/// `propose_plan` (older sessions and ones without the `core_ux` tools lack it).
pub fn directive(mode: SessionMode, can_propose: bool) -> String {
    let body = match (mode, can_propose) {
        (SessionMode::Plan, true) => {
            "You are in Plan Mode: read-only. Explore with the reading and searching tools; edits, \
             commands with side effects and other changes are blocked. Once you understand the \
             task, call `propose_plan` with concrete steps, the files they touch, how each is \
             verified, the risks and what is out of scope, and wait for the review. Use `ask_user` \
             only for a decision the plan depends on."
        }
        (SessionMode::Plan, false) => {
            "You are in Plan Mode: read-only. Explore with the reading and searching tools; edits, \
             commands with side effects and other changes are blocked. Once you understand the \
             task, reply with a concrete plan (steps, files, verification, risks, out of scope) and \
             wait: the user switches to Act Mode to have it carried out."
        }
        (SessionMode::Act, _) => {
            "You are in Act Mode: you may change files and run commands again (subject to approval)."
        }
    };
    format!("{TAG}{}\">\n{body}\n</session_mode>", mode.as_str())
}

/// [`directive`], when the next user message has to carry it.
pub fn pending_directive(state: &AgentState, mode: SessionMode) -> Option<String> {
    (announced(state) != mode).then(|| {
        let can_propose = state
            .tool_snapshot()
            .is_some_and(|t| t.iter().any(|d| d.name == oort_tools::PROPOSE_PLAN));
        directive(mode, can_propose)
    })
}

/// `text` with the mode directive in front, if one is due.
pub fn announce(state: &AgentState, mode: SessionMode, text: String) -> String {
    match pending_directive(state, mode) {
        Some(d) if text.trim().is_empty() => d,
        Some(d) => format!("{d}\n\n{text}"),
        None => text,
    }
}

#[cfg(test)]
mod tests;
