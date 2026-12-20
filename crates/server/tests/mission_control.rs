//! Mission Control (#199): board snapshot, the multiplexed event stream, server-side
//! re-validation of batch approvals, and one-step dispatch.

mod common;

use std::sync::Arc;

use common::*;
use oort_storage::SqliteSessionStore;
use serde_json::{Value, json};

fn at(tool: &str, args: Value) -> String {
    format!("@{tool} {args}")
}

fn card<'a>(snap: &'a Value, id: &str) -> Option<&'a Value> {
    snap["cards"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["session_id"] == id)
}

#[tokio::test]
async fn board_shows_top_level_sessions_with_their_pending_requests() {
    let ws = temp_dir("mc-board");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let idle = s
        .create(json!({ "provider_id": "mock", "title": "idle one" }))
        .await;
    let asking = s
        .create(json!({
            "provider_id": "mock", "builtin_tools": false, "widgets": false,
            "builtin_groups": ["workspace"], "workspace_root": ws.display().to_string(),
            "approval_policy": "auto_readonly", "title": "asking",
        }))
        .await;
    let archived = s
        .create(json!({ "provider_id": "mock", "title": "archived" }))
        .await;
    s.ok(
        "PATCH",
        &format!("/sessions/{archived}"),
        Some(json!({ "archived": true })),
    )
    .await;

    // run_command asks under auto_readonly; without a reviewer verdict it is never batch
    // eligible.
    s.steer(&asking, &at("run_command", json!({ "command": "echo hi" })))
        .await;
    s.wait_for(&asking, |d| status(d) == "needs_approval").await;

    let snap = s.get("/mission-control/snapshot").await;
    assert!(
        card(&snap, &archived).is_none(),
        "archived sessions stay off the board"
    );
    let idle_card = card(&snap, &idle).unwrap();
    assert_eq!(idle_card["status"], "idle");
    assert_eq!(idle_card["protocol"], "native");
    let c = card(&snap, &asking).unwrap();
    assert_eq!(c["status"], "needs_approval");
    assert_eq!(c["workspace"]["kind"], "local");
    let req = &c["pending_requests"][0];
    assert_eq!(req["tool_name"], "run_command");
    assert_eq!(req["kind"], "approval");
    assert_eq!(req["summary"], "echo hi");
    assert_eq!(req["sandbox_mode"], "offline");
    assert_eq!(req["batch_eligible"], false);
    assert_eq!(snap["counts"]["needs_approval"], 1);

    // The protocol filter applies on the server.
    let codex = s
        .get("/mission-control/snapshot?protocol=codex_app_server")
        .await;
    assert!(codex["cards"].as_array().unwrap().is_empty());

    // Idle history is paged; the waiting session is never pushed out by it.
    let older = s
        .create(json!({ "provider_id": "mock", "title": "older idle" }))
        .await;
    let one = s.get("/mission-control/snapshot?idle_limit=1").await;
    let shown: Vec<&Value> = one["cards"].as_array().unwrap().iter().collect();
    assert_eq!(shown.iter().filter(|c| c["status"] == "idle").count(), 1);
    assert!(card(&one, &asking).is_some(), "waiting cards always show");
    assert!(
        card(&one, &older).is_some(),
        "the most recent idle card shows"
    );
    assert_eq!(one["counts"]["idle"], 2);
    assert_eq!(one["counts"]["has_more_idle"], true);
    assert!(
        card(&one, &asking).unwrap()["metrics"]["started_at"].is_i64(),
        "waiting cards carry a fixed start time"
    );
    assert!(
        card(&one, &older).unwrap()["metrics"]
            .get("started_at")
            .is_none(),
        "idle cards have no timer"
    );
    let all = s.get("/mission-control/snapshot").await;
    assert_eq!(all["counts"]["has_more_idle"], false);

    // The client's eligibility claim is not trusted.
    let res = s
        .ok(
            "POST",
            "/mission-control/batch-approve",
            Some(json!({ "items": [{ "session_id": asking, "request_id": req["request_id"] }] })),
        )
        .await;
    assert_eq!(res["approved"], 0);
    assert_eq!(res["rejected"], 1);
    assert!(
        res["results"][0]["error"]
            .as_str()
            .unwrap()
            .contains("reviewer"),
        "{res}"
    );
    let d = s.get(&format!("/sessions/{asking}")).await;
    assert_eq!(status(&d), "needs_approval", "nothing was approved");
    s.stop().await;
}

#[tokio::test]
async fn event_stream_starts_with_a_snapshot_and_sends_card_deltas() {
    let ws = temp_dir("mc-events");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let id = s
        .create(json!({ "provider_id": "mock", "title": "watched" }))
        .await;

    let resp = reqwest::get(format!("{}/mission-control/events", s.base))
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let target = id.clone();
    let steer = {
        let base = s.base.clone();
        let id = id.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            reqwest::Client::new()
                .post(format!("{base}/sessions/{id}/input"))
                .json(&json!({ "type": "steer", "text": "hello" }))
                .send()
                .await
                .unwrap();
        })
    };
    let events = read_sse(resp, |evs| {
        evs.iter()
            .any(|e| e["kind"] == "card_upsert" && e["card"]["session_id"] == target.as_str())
    })
    .await;
    steer.await.unwrap();
    assert_eq!(events[0]["kind"], "snapshot");
    assert!(card(&events[0], &id).is_some());
    assert!(
        events
            .iter()
            .any(|e| e["kind"] == "card_upsert" && e["card"]["session_id"] == id.as_str()),
        "{events:?}"
    );
    // Token deltas never reach the board stream.
    assert!(events.iter().all(|e| e["kind"] != "agent"));
    s.stop().await;
}

#[tokio::test]
async fn dispatch_creates_a_session_and_sends_the_prompt() {
    let ws = temp_dir("mc-dispatch");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;

    let missing = s
        .send(
            "POST",
            "/mission-control/dispatch",
            Some(json!({ "provider_id": "mock" })),
        )
        .await;
    assert_eq!(missing.status(), 400);
    let goal_native = s
        .send(
            "POST",
            "/mission-control/dispatch",
            Some(json!({ "provider_id": "mock", "message": "x", "goal": "ship it" })),
        )
        .await;
    assert_eq!(goal_native.status(), 400);

    let res = s
        .ok(
            "POST",
            "/mission-control/dispatch",
            Some(json!({ "provider_id": "mock", "message": "hello there", "title": "task" })),
        )
        .await;
    let id = res["session_id"].as_str().unwrap().to_string();
    let d = s
        .wait_for(&id, |d| status(d) == "idle" && raw_len(d) >= 2)
        .await;
    assert_eq!(d["raw"][0]["role"], "user");
    let snap = s.get("/mission-control/snapshot").await;
    assert_eq!(card(&snap, &id).unwrap()["title"], "task");
    s.stop().await;
}
