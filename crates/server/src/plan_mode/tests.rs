use oort_agent::{AgentState, ApprovalPolicyKind};
use oort_llm::{ContentPart, Message, ToolCall, ToolResult};
use serde_json::{Value, json};

use super::*;

fn plan(title: &str) -> Value {
    json!({
        "title": title, "summary": "S",
        "steps": [
            {"id": "a", "title": "A", "description": "da", "files": ["a.rs"]},
            {"id": "b", "title": "B", "description": "db"},
        ],
    })
}

fn call(id: &str, args: Value) -> ToolCall {
    ToolCall::new(id, oort_tools::PROPOSE_PLAN, args)
}

fn proposes(id: &str, args: Value) -> Message {
    let mut m = Message::assistant("");
    m.content = vec![ContentPart::ToolCall(call(id, args))];
    m
}

fn reviewed(id: &str, content: String) -> Message {
    let mut m = Message::user("");
    m.role = oort_llm::Role::Tool;
    m.content = vec![ContentPart::ToolResult(ToolResult::ok(
        id,
        Some(oort_tools::PROPOSE_PLAN),
        content,
    ))];
    m
}

fn request(v: Value) -> ResolvePlanRequest {
    serde_json::from_value(v).unwrap()
}

#[test]
fn plan_mode_blocks_every_side_effect() {
    let handle = ApprovalHandle::new(ApprovalPolicyKind::AutoAll);
    let write = ToolCall::new("1", "write_file", json!({"path": "a"}));
    let read = ToolCall::new("2", "read_file", json!({"path": "a"}));
    let sh = |c: &str| ToolCall::new("3", "run_command", json!({ "command": c }));
    assert_eq!(barrier(&handle, &write, false), None);

    handle.set_mode(SessionMode::Plan);
    let denied = |d: Option<ToolDecision>, want: &str| matches!(d, Some(ToolDecision::Deny { reason }) if reason == want);
    assert!(denied(
        barrier(&handle, &write, false),
        BLOCKED_IN_PLAN_MODE
    ));
    assert!(denied(
        barrier(&handle, &sh("rm -rf x"), false),
        BLOCKED_IN_PLAN_MODE
    ));
    // These still go through the approval policy and rules.
    assert_eq!(barrier(&handle, &read, true), None);
    assert_eq!(barrier(&handle, &sh("git status"), false), None);

    handle.set_handed_off(true);
    handle.set_mode(SessionMode::Act);
    assert!(denied(barrier(&handle, &write, false), BLOCKED_HANDED_OFF));
    assert_eq!(barrier(&handle, &read, true), None);
}

#[test]
fn a_plan_waits_for_its_review_in_either_mode() {
    let handle = ApprovalHandle::new(ApprovalPolicyKind::AutoAll);
    assert!(matches!(
        barrier(&handle, &call("1", plan("T")), true),
        Some(ToolDecision::NeedUserInput { .. })
    ));
    assert!(matches!(
        barrier(
            &handle,
            &call("1", json!({"title": "T", "steps": []})),
            true
        ),
        Some(ToolDecision::Deny { .. })
    ));
}

#[test]
fn exploring_never_asks_in_plan_mode() {
    let handle = ApprovalHandle::new(ApprovalPolicyKind::AlwaysAsk);
    assert_eq!(handle.effective(true), ApprovalPolicyKind::AlwaysAsk);
    handle.set_mode(SessionMode::Plan);
    assert_eq!(handle.effective(true), ApprovalPolicyKind::AutoReadonly);
    assert_eq!(handle.effective(false), ApprovalPolicyKind::AlwaysAsk);
}

#[test]
fn the_mode_is_announced_once_per_change() {
    let mut state = AgentState::without_tools("sys", vec![Message::user("hi")]);
    assert_eq!(
        announce(&state, SessionMode::Act, "go".into()),
        "go",
        "sessions start in Act"
    );
    let text = announce(&state, SessionMode::Plan, "look".into());
    assert!(text.starts_with("<session_mode mode=\"plan\">") && text.ends_with("look"));
    state.append_external(Message::user(text));
    assert_eq!(announce(&state, SessionMode::Plan, "more".into()), "more");
    assert!(
        announce(&state, SessionMode::Act, "do it".into())
            .starts_with("<session_mode mode=\"act\">")
    );
    // Approving a plan tells the model by itself.
    let ok = result(
        &call("p", plan("T")),
        &request(json!({"decision": "approve"})),
        1,
        None,
    )
    .unwrap();
    state.append_external(proposes("p", plan("T")));
    state.append_external(reviewed("p", ok));
    assert_eq!(announce(&state, SessionMode::Act, "next".into()), "next");
}

#[test]
fn versions_count_revisions_and_restart_after_approval() {
    let revise = request(json!({"decision": "revise", "step_notes": {"a": "split it"}}));
    let approve = request(json!({"decision": "approve"}));
    let mut messages = vec![Message::user("x"), proposes("p1", plan("one"))];
    assert_eq!(review(&messages, "p1").version, 1);
    assert!(review(&messages, "p1").previous.is_none());

    let sent = result(&call("p1", plan("one")), &revise, 1, None).unwrap();
    messages.push(reviewed("p1", sent));
    messages.push(proposes("p2", plan("two")));
    let second = review(&messages, "p2");
    assert_eq!(second.version, 2);
    let previous = second.previous.unwrap();
    assert_eq!(previous.plan["title"], "one");
    assert_eq!(previous.review["plan"]["steps"][0]["user_note"], "split it");

    let sent = result(&call("p2", plan("two")), &approve, 2, None).unwrap();
    messages.push(reviewed("p2", sent));
    messages.push(proposes("p3", plan("three")));
    let third = review(&messages, "p3");
    assert_eq!(third.version, 1);
    assert!(third.previous.is_none());
}

#[test]
fn an_approval_carries_the_plan_the_user_left() {
    let req = request(json!({
        "decision": "approve",
        "steps": [
            {"id": "b", "title": "B first", "description": "db"},
            {"id": "new", "title": "Added"},
            {"id": "a", "title": "A", "description": "da", "files": ["a.rs", " "]},
        ],
        "step_notes": {"b": "  mind the cache ", "a": " "},
        "skipped_step_ids": ["a"],
        "verification_commands": ["cargo test", ""],
        "note": "thanks",
    }));
    let sent = result(&call("p", plan("T")), &req, 3, Some("moved".into())).unwrap();
    let v: Value = serde_json::from_str(&sent).unwrap();
    assert_eq!(v["status"], "approved");
    assert_eq!(v["version"], 3);
    assert_eq!(v["user_note"], "thanks");
    assert_eq!(v["workspace"], "moved");
    assert_eq!(
        v["plan"]["steps"],
        json!([
            {"id": "b", "title": "B first", "description": "db", "status": "pending", "user_note": "mind the cache"},
            {"id": "new", "title": "Added", "status": "pending"},
            {"id": "a", "title": "A", "description": "da", "files": ["a.rs"], "status": "skipped"},
        ])
    );
    assert_eq!(v["plan"]["verification_commands"], json!(["cargo test"]));
    let steps = approved_steps(&ToolResult::ok("p", Some(oort_tools::PROPOSE_PLAN), sent)).unwrap();
    assert_eq!(steps.len(), 3);
    assert_eq!(steps[2].status, oort_agent::PlanStatus::Skipped);

    let unknown = request(json!({"decision": "approve", "skipped_step_ids": ["zzz"]}));
    assert!(result(&call("p", plan("T")), &unknown, 1, None).is_err());
}
