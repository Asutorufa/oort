//! Plan Mode (#201): the read-only barrier, plan reviews and what an approval does.

mod common;

use std::path::Path;
use std::sync::Arc;

use common::*;
use oort_storage::SqliteSessionStore;
use serde_json::{Value, json};

fn plan(title: &str) -> Value {
    json!({
        "title": title,
        "summary": "Do it in two steps",
        "steps": [
            {"id": "step_1", "title": "Write it", "description": "d1", "files": ["a.txt"]},
            {"id": "step_2", "title": "Document it", "description": "d2"},
        ],
        "verification_commands": ["cargo test"],
    })
}

fn propose(title: &str) -> String {
    format!("@propose_plan {}", plan(title))
}

async fn start(tag: &str, ws: &Path) -> Server {
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let wts = temp_dir(&format!("{tag}-wts"));
    Server::start_with(store, ws, vec![], |r| r.with_worktree_dir(&wts)).await
}

async fn plan_session(s: &Server, ws: &Path, message: &str) -> String {
    s.create(json!({
        "provider_id": "mock",
        "builtin_groups": ["workspace"],
        "workspace_root": ws.display().to_string(),
        "approval_policy": "auto_all",
        "session_mode": "plan",
        "message": message,
    }))
    .await
}

/// The pending review of the session: its call id, and the card's version info.
async fn pending(s: &Server, id: &str) -> (String, Value) {
    let d = s
        .wait_for(id, |d| {
            d["pending_approvals"]
                .as_array()
                .is_some_and(|p| !p.is_empty())
        })
        .await;
    let p = &d["pending_approvals"][0];
    assert_eq!(p["call"]["name"], "propose_plan");
    assert_eq!(p["kind"], "input");
    (
        p["call"]["id"].as_str().unwrap().to_string(),
        p["preview"].clone(),
    )
}

async fn resolve(s: &Server, id: &str, call_id: &str, body: Value) -> Value {
    s.ok(
        "POST",
        &format!("/sessions/{id}/plan-review/{call_id}/resolve"),
        Some(body),
    )
    .await
}

fn review_result(d: &Value) -> Value {
    let all = results(d);
    let last = all
        .iter()
        .rev()
        .find(|r| r["name"] == "propose_plan")
        .unwrap();
    serde_json::from_str(last["content"].as_str().unwrap()).unwrap()
}

#[tokio::test]
async fn plan_mode_is_read_only_until_the_plan_is_approved() {
    let ws = temp_dir("plan-barrier");
    let s = start("plan-barrier", &ws).await;
    let id = plan_session(
        &s,
        &ws,
        "@write_file {\"path\": \"a.txt\", \"content\": \"x\"}",
    )
    .await;
    let d = s.wait_for(&id, |d| status(d) == "idle").await;
    assert_eq!(d["session_mode"], "plan");
    // The tool is there (core_ux joined), the mode is in the message and not in the prompt.
    assert!(tool_names(&d).iter().any(|n| n == "propose_plan"));
    assert!(text_of(&d["raw"][0]).starts_with("<session_mode mode=\"plan\">"));
    assert!(
        !d["system_prompt"]
            .as_str()
            .unwrap()
            .contains("session_mode")
    );
    let blocked = &results(&d)[0];
    assert_eq!(blocked["is_error"], true);
    assert!(
        blocked["content"]
            .as_str()
            .unwrap()
            .contains("currently in Plan Mode")
    );
    assert!(!ws.join("a.txt").exists());

    // Revise: still read-only, and the next proposal is version 2.
    s.steer(&id, &propose("First")).await;
    let (call, preview) = pending(&s, &id).await;
    assert_eq!(preview, json!({"version": 1}));
    resolve(
        &s,
        &id,
        &call,
        json!({"decision": "revise", "step_notes": {"step_1": "use b.txt"}, "skipped_step_ids": ["step_2"]}),
    )
    .await;
    let d = s.wait_for(&id, |d| status(d) == "idle").await;
    assert_eq!(d["session_mode"], "plan");
    let sent = review_result(&d);
    assert_eq!(sent["status"], "revision_requested");
    assert_eq!(sent["plan"]["steps"][0]["user_note"], "use b.txt");

    let mut second = plan("Second");
    second["steps"][0]["files"] = json!(["b.txt"]);
    s.steer(&id, &format!("@propose_plan {second}")).await;
    let (call, preview) = pending(&s, &id).await;
    assert_eq!(preview["version"], 2);
    assert_eq!(preview["previous"]["plan"]["title"], "First");

    // Approve with edits: Act Mode, the new policy, the plan seeds the progress tracker.
    let before = s.get(&format!("/sessions/{id}")).await;
    let d = resolve(
        &s,
        &id,
        &call,
        json!({"decision": "approve", "skipped_step_ids": ["step_2"], "approval_policy": "auto_readonly"}),
    )
    .await;
    assert_eq!(d["session_mode"], "act");
    assert_eq!(d["approval_policy"], "auto_readonly");
    let d = s.wait_for(&id, |d| status(d) == "idle").await;
    let sent = review_result(&d);
    assert_eq!(sent["status"], "approved");
    assert_eq!(sent["version"], 2);
    assert_eq!(
        d["plan"],
        json!([
            {"id": "step_1", "title": "Write it", "status": "pending"},
            {"id": "step_2", "title": "Document it", "status": "skipped"},
        ])
    );
    // Nothing the provider has cached changed: same prompt and tools, history only appended.
    assert_eq!(before["system_prompt"], d["system_prompt"]);
    assert_eq!(before["tools"], d["tools"]);
    let (old, new) = (
        before["raw"].as_array().unwrap(),
        d["raw"].as_array().unwrap(),
    );
    for (a, b) in old.iter().zip(new) {
        assert_eq!(a["content"], b["content"]);
    }

    // Already reviewed.
    let r = s
        .send(
            "POST",
            &format!("/sessions/{id}/plan-review/{call}/resolve"),
            Some(json!({"decision": "approve"})),
        )
        .await;
    assert_eq!(r.status(), 409);

    // Act Mode was announced by the approval, so the next message is the user's alone.
    s.steer(&id, "and now").await;
    let d = s
        .wait_for(&id, |d| status(d) == "idle" && raw_len(d) >= new.len() + 2)
        .await;
    assert_eq!(text_of(&d["raw"][new.len()]), "and now");
    s.stop().await;
}

#[tokio::test]
async fn cancelling_a_plan_ends_the_turn() {
    let ws = temp_dir("plan-cancel");
    let s = start("plan-cancel", &ws).await;
    let id = plan_session(&s, &ws, &propose("Nope")).await;
    let (call, _) = pending(&s, &id).await;
    resolve(&s, &id, &call, json!({"decision": "cancel"})).await;
    let d = s.wait_for(&id, |d| status(d) == "idle").await;
    assert_eq!(review_result(&d)["status"], "cancelled");
    assert_eq!(d["session_mode"], "plan");
    // The model was not asked again.
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    let d = s.get(&format!("/sessions/{id}")).await;
    assert_eq!(d["raw"].as_array().unwrap().last().unwrap()["role"], "tool");
    assert_eq!(d["plan"], Value::Null);
    s.stop().await;
}

#[tokio::test]
async fn the_mode_can_be_switched_by_hand() {
    let ws = temp_dir("plan-switch");
    let s = start("plan-switch", &ws).await;
    let id = plan_session(&s, &ws, "hello").await;
    s.wait_for(&id, |d| status(d) == "idle").await;
    let d = s
        .ok(
            "PATCH",
            &format!("/sessions/{id}/mode"),
            Some(json!({"mode": "act"})),
        )
        .await;
    assert_eq!(d["session_mode"], "act");
    s.steer(&id, "@write_file {\"path\": \"a.txt\", \"content\": \"x\"}")
        .await;
    let d = s
        .wait_for(&id, |d| status(d) == "idle" && raw_len(d) >= 6)
        .await;
    assert!(text_of(&d["raw"][2]).starts_with("<session_mode mode=\"act\">"));
    assert!(ws.join("a.txt").exists());
    // Titles come from the user's words.
    assert!(!d["title"].as_str().unwrap().contains("session_mode"));
    let r = s
        .send(
            "PATCH",
            &format!("/sessions/{id}/mode"),
            Some(json!({"mode": "yolo"})),
        )
        .await;
    assert!(r.status().is_client_error());
    s.stop().await;
}

#[tokio::test]
async fn an_approved_plan_can_run_in_a_worktree_with_a_clean_context() {
    let ws = repo(&temp_dir("plan-worktree"));
    let s = start("plan-worktree", &ws).await;
    let id = plan_session(&s, &ws, "please add a greeting").await;
    s.wait_for(&id, |d| status(d) == "idle").await;
    s.steer(&id, &propose("Greeting")).await;
    let (call, _) = pending(&s, &id).await;
    let d = resolve(
        &s,
        &id,
        &call,
        json!({"decision": "approve", "create_worktree": true, "clear_context": true}),
    )
    .await;
    let wt = d["lineage"]["worktree"]["path"]
        .as_str()
        .unwrap()
        .to_string();
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && !d["checkpoints"].as_array().unwrap().is_empty()
        })
        .await;
    assert!(
        review_result(&d)["workspace"]
            .as_str()
            .unwrap()
            .contains(&wt)
    );
    // The new epoch knows the request and the plan, not the exploration.
    let summary = text_of(&d["checkpoints"][0]["summary"]);
    assert!(summary.contains("please add a greeting") && summary.contains("step_1"));
    assert_eq!(
        d["active_view"]["messages"].as_array().unwrap().len(),
        3,
        "summary, marker and the reply"
    );

    // Tools now work in the worktree.
    s.steer(&id, "@write_file {\"path\": \"a.txt\", \"content\": \"x\"}")
        .await;
    s.wait_for(&id, |d| {
        status(d) == "idle" && results(d).iter().any(|r| r["name"] == "write_file")
    })
    .await;
    assert!(Path::new(&wt).join("a.txt").exists());
    assert!(!ws.join("a.txt").exists());
    s.stop().await;
}
