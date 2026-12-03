//! End-to-end tests for in-place message editing, regenerate with model switch,
//! and multi-branch switching (#96).

mod common;

use std::sync::Arc;

use axum::http::StatusCode;
use common::*;
use oort_storage::SqliteSessionStore;
use serde_json::{Value, json};

async fn start_server(tag: &str) -> Server {
    let dir = temp_dir(tag);
    let store = Arc::new(
        SqliteSessionStore::connect("sqlite::memory:")
            .await
            .unwrap(),
    );
    Server::start(store, &dir, vec![]).await
}

#[tokio::test]
async fn edit_regenerate_and_switch_nested_branches_with_single_sidebar_entry() {
    let s = start_server("branches").await;

    let root_id = s
        .create(json!({ "provider_id": "mock", "title": "Storage migration review" }))
        .await;

    // Turn 1: seq 0 (user), seq 1 (assistant)
    s.steer(&root_id, "first prompt").await;
    s.wait_for(&root_id, |d| {
        d["status"] == "idle" && d["raw"].as_array().unwrap().len() == 2
    })
    .await;

    // Turn 2: seq 2 (user), seq 3 (assistant)
    s.steer(&root_id, "second prompt original").await;
    s.wait_for(&root_id, |d| {
        d["status"] == "idle" && d["raw"].as_array().unwrap().len() == 4
    })
    .await;

    // 1. In-place edit of user message at seq 2
    let edit1: Value = s
        .ok(
            "POST",
            &format!("/sessions/{root_id}/messages/2/edit"),
            Some(json!({ "content": "second prompt edited v2" })),
        )
        .await;
    let branch_v2 = edit1["id"].as_str().unwrap().to_string();
    assert_ne!(branch_v2, root_id);
    assert_eq!(edit1["title"], "Storage migration review");

    let v2_done = s
        .wait_for(&branch_v2, |d| {
            d["status"] == "idle" && d["raw"].as_array().unwrap().len() == 4
        })
        .await;
    assert_eq!(
        v2_done["raw"][2]["content"][0]["text"],
        "second prompt edited v2"
    );

    // Sidebar collapses sibling branches into one entry with branch_count == 2
    let list = s.get("/sessions").await;
    let items = list.as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["id"], branch_v2);
    assert_eq!(items[0]["branch_count"], 2);

    // 2. Regenerate assistant turn at seq 3 on branch_v2 with a different model override
    let regen: Value = s
        .ok(
            "POST",
            &format!("/sessions/{branch_v2}/messages/3/regenerate"),
            Some(json!({ "model": "mock-alt-model" })),
        )
        .await;
    let branch_v3 = regen["id"].as_str().unwrap().to_string();
    assert_ne!(branch_v3, branch_v2);
    assert_eq!(regen["model"], "mock-alt-model");

    s.wait_for(&branch_v3, |d| {
        d["status"] == "idle" && d["raw"].as_array().unwrap().len() == 4
    })
    .await;

    // Sidebar still shows 1 entry with branch_count == 3 and active head == branch_v3
    let list = s.get("/sessions").await;
    let items = list.as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["id"], branch_v3);
    assert_eq!(items[0]["branch_count"], 3);

    // 3. Branch tree along branch_v3 shows BOTH nested branch points: seq 2 (edit) and seq 3 (regen)
    let branches = s.get(&format!("/sessions/{branch_v3}/branches")).await;
    assert_eq!(branches["branch_root_id"], root_id);
    assert_eq!(branches["total_branches"], 3);
    let points = branches["branch_points"].as_array().unwrap();
    assert_eq!(points.len(), 2);
    assert_eq!(points[0]["fork_point_seq"], 2);
    assert_eq!(points[0]["branches"].as_array().unwrap().len(), 2);
    assert_eq!(points[0]["active_index"], 1);
    assert_eq!(points[1]["fork_point_seq"], 3);
    assert_eq!(points[1]["branches"].as_array().unwrap().len(), 2);
    assert_eq!(points[1]["active_index"], 1);

    // 4. Switch back to root_id via branches/switch
    let switched: Value = s
        .ok(
            "POST",
            &format!("/sessions/{branch_v3}/branches/switch"),
            Some(json!({ "target_session_id": root_id })),
        )
        .await;
    assert_eq!(switched["id"], root_id);
    assert_eq!(
        switched["raw"][2]["content"][0]["text"],
        "second prompt original"
    );

    // Sidebar now remembers root_id as active head
    let list = s.get("/sessions").await;
    let items = list.as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["id"], root_id);
    assert_eq!(items[0]["branch_count"], 3);

    // 5. Explicit top-level fork still creates a separate conversation in sidebar
    let standalone: Value = s
        .ok(
            "POST",
            &format!("/sessions/{root_id}/fork"),
            Some(json!({ "up_to_seq": 2 })),
        )
        .await;
    assert_eq!(standalone["branch_count"], 1);
    let list = s.get("/sessions").await;
    assert_eq!(list.as_array().unwrap().len(), 2);

    // Editing a non-user message returns 400
    let bad = s
        .send(
            "POST",
            &format!("/sessions/{root_id}/messages/1/edit"),
            Some(json!({ "content": "nope" })),
        )
        .await;
    assert_eq!(bad.status(), StatusCode::BAD_REQUEST);

    s.stop().await;
}
