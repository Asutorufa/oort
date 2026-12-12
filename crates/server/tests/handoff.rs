//! Agent handoff (#200) between native sessions: the brief, workspace ownership, the delivery.

mod common;

use std::path::Path;
use std::sync::Arc;

use common::*;
use oort_storage::SqliteSessionStore;
use serde_json::{Value, json};

async fn start(tag: &str) -> (Server, std::path::PathBuf) {
    let tmp = temp_dir(tag);
    let ws = repo(&tmp);
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start_with(store, &ws, vec![], |r| r.with_worktree_dir(tmp.join("wts"))).await;
    (s, ws)
}

async fn source(s: &Server, ws: &Path, message: &str) -> String {
    let id = s
        .create(json!({
            "provider_id": "mock",
            "builtin_groups": ["workspace", "core_ux"],
            "workspace_root": ws.display().to_string(),
            "approval_policy": "auto_all",
            "title": "Pool",
            "message": message,
        }))
        .await;
    s.wait_for(&id, |d| status(d) == "idle").await;
    id
}

fn native(extra: Value) -> Value {
    let mut v = json!({
        "target_protocol": "native",
        "mode": "fast",
        "worktree_mode": "takeover",
    });
    v.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    v
}

/// Hands `id` off and waits for the first reply of the new session.
async fn hand_off(s: &Server, id: &str, extra: Value) -> String {
    let preview = s
        .ok(
            "POST",
            &format!("/sessions/{id}/handoff/preview"),
            Some(native(extra.clone())),
        )
        .await;
    let mut body = native(extra);
    body["packet_text"] = preview["packet_markdown"].clone();
    let r = s
        .ok("POST", &format!("/sessions/{id}/handoff"), Some(body))
        .await;
    let child = r["session"]["id"].as_str().unwrap().to_string();
    s.wait_for(&child, |d| status(d) == "idle" && raw_len(d) >= 2)
        .await;
    child
}

async fn refused(s: &Server, path: &str, body: Value) -> String {
    let r = s.send("POST", path, Some(body)).await;
    assert!(r.status().is_client_error(), "{path}: {}", r.status());
    r.text().await.unwrap()
}

async fn write(s: &Server, id: &str, path: &str, text: &str) -> Value {
    let before = raw_len(&s.get(&format!("/sessions/{id}")).await);
    s.steer(
        id,
        &format!("@write_file {}", json!({ "path": path, "content": text })),
    )
    .await;
    let d = s
        .wait_for(id, |d| status(d) == "idle" && raw_len(d) >= before + 4)
        .await;
    results(&d).last().unwrap().clone()
}

#[tokio::test]
async fn a_task_goes_to_another_agent_and_comes_back() {
    let (s, ws) = start("handoff-return").await;
    let a = source(&s, &ws, "Pool the connections").await;
    std::fs::write(ws.join("draft.txt"), "wip\n").unwrap();
    let before = s.get(&format!("/sessions/{a}")).await;

    let preview = s
        .ok(
            "POST",
            &format!("/sessions/{a}/handoff/preview"),
            Some(native(json!({"mode": "distilled"}))),
        )
        .await;
    assert_eq!(preview["branch"], "main");
    assert_eq!(preview["dirty_files_count"], 1);
    // The offline model writes no briefs.
    assert_eq!(preview["mode"], "fast");
    assert!(preview["fallback_reason"].is_string());
    let packet = preview["packet_markdown"].as_str().unwrap();
    assert!(packet.contains("Pool the connections") && packet.contains("draft.txt"));
    assert!(preview["estimated_tokens"].as_u64().unwrap() <= 2100);

    let b = hand_off(&s, &a, json!({})).await;
    let d = s.get(&format!("/sessions/{b}")).await;
    assert_eq!(
        d["title"],
        "Pool · mock-model".replace("mock-model", d["model"].as_str().unwrap())
    );
    assert!(text_of(&d["raw"][0]).starts_with("<handoff_context from="));
    assert_eq!(raw_len(&d), 2, "only the brief crosses over");
    assert_eq!(d["tools"], before["tools"], "the source's own tools");
    assert_eq!(d["handoff"]["parent"]["session_id"], a.as_str());
    assert_eq!(d["handoff"]["status"], "active");
    // Both are ordinary sessions of the list.
    let list = s.get("/sessions").await;
    assert_eq!(list.as_array().unwrap().len(), 2);

    // A gave its workspace away: it can read but not write, B can.
    let d = s.get(&format!("/sessions/{a}")).await;
    assert_eq!(d["handoff"]["workspace_locked"], true);
    assert_eq!(d["handoff"]["children"][0]["session_id"], b.as_str());
    let r = write(&s, &a, "x.txt", "no").await;
    assert_eq!(r["is_error"], true, "{r}");
    assert!(r["content"].as_str().unwrap().contains("handed off"));
    assert!(!ws.join("x.txt").exists());
    let r = write(&s, &b, "done.txt", "one\ntwo\n").await;
    assert_ne!(r["is_error"], true, "{r}");
    refused(
        &s,
        &format!("/sessions/{a}/handoff"),
        native(json!({"packet_text": "again"})),
    )
    .await;

    // Back to A.
    let preview = s
        .ok(
            "POST",
            &format!("/sessions/{b}/handoff/return/preview"),
            None,
        )
        .await;
    assert_eq!(preview["parent_session_id"], a.as_str());
    assert_eq!(preview["process_alive"], false);
    assert_eq!(preview["diff_summary"]["files"], 2);
    let text = preview["return_markdown"].as_str().unwrap();
    assert!(text.contains("done.txt") && text.contains("status=\"completed\""));
    let at_return = s.get(&format!("/sessions/{a}")).await;
    s.ok(
        "POST",
        &format!("/sessions/{b}/handoff/return"),
        Some(json!({"return_text": text, "delivery_mode": "send_now"})),
    )
    .await;
    let d = s
        .wait_for(&a, |d| {
            status(d) == "idle" && raw_len(d) == raw_len(&at_return) + 2
        })
        .await;
    assert!(text_of(&d["raw"][raw_len(&at_return)]).starts_with("<handoff_return from="));
    assert_eq!(d["handoff"]["status"], "active");
    assert_eq!(d["handoff"]["children"][0]["status"], "returned");
    // The cached prefix is intact: same prompt and tools, one more message at the end.
    assert_eq!(d["system_prompt"], before["system_prompt"]);
    assert_eq!(d["tools"], before["tools"]);
    for (old, new) in at_return["raw"]
        .as_array()
        .unwrap()
        .iter()
        .zip(d["raw"].as_array().unwrap())
    {
        assert_eq!(old["content"], new["content"]);
    }
    // Ownership went back, and B cannot return twice.
    assert_ne!(write(&s, &a, "x.txt", "yes").await["is_error"], true);
    assert_eq!(write(&s, &b, "y.txt", "no").await["is_error"], true);
    refused(
        &s,
        &format!("/sessions/{b}/handoff/return"),
        json!({"return_text": "x", "delivery_mode": "send_now"}),
    )
    .await;

    // Ownership survives a restart.
    let store = s.store.clone();
    s.stop().await;
    let s = Server::start(store, &ws, vec![]).await;
    assert_eq!(write(&s, &b, "y.txt", "no").await["is_error"], true);
    s.stop().await;
}

#[tokio::test]
async fn a_chain_returns_step_by_step() {
    let (s, ws) = start("handoff-chain").await;
    let a = source(&s, &ws, "Pool the connections").await;
    let b = hand_off(&s, &a, json!({})).await;
    let c = hand_off(&s, &b, json!({})).await;
    let d = s.get(&format!("/sessions/{c}")).await;
    assert!(
        text_of(&d["raw"][0]).contains("Pool the connections"),
        "the goal survives the chain"
    );
    // B cannot return what it no longer has; nor can A take it from under C.
    refused(
        &s,
        &format!("/sessions/{b}/handoff/return"),
        json!({"return_text": "x", "delivery_mode": "send_now"}),
    )
    .await;
    refused(&s, &format!("/sessions/{a}/handoff/reclaim"), json!({})).await;

    let r = s
        .ok(
            "POST",
            &format!("/sessions/{c}/handoff/return"),
            Some(json!({"return_text": "<summary>reviewed</summary>", "delivery_mode": "prefill_composer"})),
        )
        .await;
    assert_eq!(r["parent_session_id"], b.as_str());
    assert!(
        r["return_text"]
            .as_str()
            .unwrap()
            .starts_with("<handoff_return from=")
    );
    let d = s.get(&format!("/sessions/{b}")).await;
    assert_eq!(raw_len(&d), 2, "nothing was sent");
    assert_eq!(d["handoff"]["status"], "active");
    s.ok(
        "POST",
        &format!("/sessions/{b}/handoff/return"),
        Some(json!({"return_text": "done", "delivery_mode": "send_now"})),
    )
    .await;
    s.wait_for(&a, |d| status(d) == "idle" && raw_len(d) == 4)
        .await;
    s.stop().await;
}

#[tokio::test]
async fn a_forked_worktree_starts_with_the_uncommitted_work() {
    let (s, ws) = start("handoff-fork").await;
    let a = source(&s, &ws, "Pool the connections").await;
    std::fs::write(ws.join("hello.txt"), "changed\n").unwrap();
    std::fs::write(ws.join("new.txt"), "n\n").unwrap();
    let b = hand_off(&s, &a, json!({"worktree_mode": "fork_worktree"})).await;
    let d = s.get(&format!("/sessions/{b}")).await;
    let wt = d["lineage"]["worktree"]["path"]
        .as_str()
        .unwrap()
        .to_string();
    assert_ne!(wt, ws.display().to_string());
    let read = |p: &str| std::fs::read_to_string(Path::new(&wt).join(p)).unwrap();
    assert_eq!(read("hello.txt"), "changed\n");
    assert_eq!(read("new.txt"), "n\n");
    // Both may write, each in its own folder.
    assert_ne!(write(&s, &a, "a.txt", "a").await["is_error"], true);
    assert_ne!(write(&s, &b, "b.txt", "b").await["is_error"], true);
    assert!(ws.join("a.txt").exists() && !ws.join("b.txt").exists());
    assert!(Path::new(&wt).join("b.txt").exists());
    s.ok(
        "POST",
        &format!("/sessions/{b}/handoff/return"),
        Some(json!({"return_text": "done", "delivery_mode": "send_now"})),
    )
    .await;
    // Its own worktree stays usable after the return.
    assert_ne!(write(&s, &b, "c.txt", "c").await["is_error"], true);
    s.stop().await;
}

#[tokio::test]
async fn the_workspace_comes_back_without_a_delivery() {
    let (s, ws) = start("handoff-reclaim").await;
    let a = source(&s, &ws, "Pool the connections").await;
    let b = hand_off(&s, &a, json!({})).await;
    let d = s
        .ok("POST", &format!("/sessions/{a}/handoff/reclaim"), None)
        .await;
    assert_eq!(d["handoff"]["workspace_locked"], false);
    assert_eq!(write(&s, &b, "b.txt", "b").await["is_error"], true);
    assert_ne!(write(&s, &a, "a.txt", "a").await["is_error"], true);
    // And the other way round.
    s.ok("POST", &format!("/sessions/{b}/handoff/reclaim"), None)
        .await;
    assert_ne!(write(&s, &b, "b.txt", "b").await["is_error"], true);
    assert_eq!(write(&s, &a, "a2.txt", "a").await["is_error"], true);
    // Deleting the owner gives the files back too.
    s.send("DELETE", &format!("/sessions/{b}"), None).await;
    let d = s.get(&format!("/sessions/{a}")).await;
    assert_eq!(d["lineage"]["handoff_status"], "active");
    assert_ne!(write(&s, &a, "a3.txt", "a").await["is_error"], true);
    s.stop().await;
}

#[tokio::test]
async fn a_return_reaches_the_visible_branch_of_the_parent() {
    let (s, ws) = start("handoff-branch").await;
    let a = source(&s, &ws, "Pool the connections").await;
    let b = hand_off(&s, &a, json!({})).await;
    let edited = s
        .ok(
            "POST",
            &format!("/sessions/{a}/messages/0/edit"),
            Some(json!({"content": "Pool them, please"})),
        )
        .await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let d = s.wait_for(&edited, |d| status(d) == "idle").await;
    assert_eq!(d["handoff"]["workspace_locked"], true);
    assert_eq!(d["handoff"]["children"][0]["session_id"], b.as_str());
    let r = s
        .ok(
            "POST",
            &format!("/sessions/{b}/handoff/return"),
            Some(json!({"return_text": "done", "delivery_mode": "send_now"})),
        )
        .await;
    assert_eq!(r["parent_session_id"], edited.as_str());
    let d = s
        .wait_for(&edited, |d| status(d) == "idle" && raw_len(d) == 4)
        .await;
    assert_eq!(d["handoff"]["workspace_locked"], false);
    // A fork of it is its own conversation.
    let fork = s
        .ok("POST", &format!("/sessions/{b}/fork"), Some(json!({})))
        .await;
    assert!(fork.get("handoff").is_none(), "{}", fork["handoff"]);
    s.stop().await;
}

#[tokio::test]
async fn a_reviewed_plan_can_be_handed_off() {
    let (s, ws) = start("handoff-plan").await;
    let plan = json!({
        "title": "Pool", "summary": "s",
        "steps": [
            {"id": "one", "title": "Add the pool", "description": "d"},
            {"id": "two", "title": "Rename things", "description": "d"},
        ],
    });
    let a = s
        .create(json!({
            "provider_id": "mock",
            "builtin_groups": ["workspace"],
            "workspace_root": ws.display().to_string(),
            "session_mode": "plan",
            "message": format!("@propose_plan {plan}"),
        }))
        .await;
    let d = s
        .wait_for(&a, |d| {
            !d["pending_approvals"].as_array().unwrap().is_empty()
        })
        .await;
    let call = d["pending_approvals"][0]["call"]["id"].clone();
    // Without the plan the review blocks the handoff.
    refused(
        &s,
        &format!("/sessions/{a}/handoff/preview"),
        native(json!({})),
    )
    .await;
    let review = json!({"decision": "approve", "skipped_step_ids": ["two"]});
    let b = hand_off(&s, &a, json!({"plan": {"call_id": call, "review": review}})).await;
    let d = s.get(&format!("/sessions/{b}")).await;
    let brief = text_of(&d["raw"][0]);
    let steps = brief.split("<next_steps>").nth(1).unwrap();
    assert!(steps.contains("1. Add the pool") && !steps.contains("Rename things"));
    assert_eq!(d["session_mode"], "act");
    let d = s.wait_for(&a, |d| status(d) == "idle").await;
    let result = results(&d).last().unwrap()["content"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(result.contains("\"handed_off\""), "{result}");
    s.stop().await;
}
