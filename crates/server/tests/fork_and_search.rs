//! End-to-end tests for session full-text search and session forking / message editing.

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
async fn search_matches_titles_and_multilingual_message_bodies() {
    let s = start_server("search").await;

    let id1 = s
        .create(json!({ "provider_id": "mock", "title": "Rust deployment guide" }))
        .await;
    s.steer(&id1, "讨论一下蓝绿发布和数据库回滚策略").await;
    s.wait_for(&id1, |d| {
        d["status"] == "idle" && d["raw"].as_array().unwrap().len() >= 2
    })
    .await;

    let id2 = s
        .create(json!({ "provider_id": "mock", "title": "Tokyo trip" }))
        .await;
    s.steer(&id2, "新宿の美味しいラーメン屋を教えて").await;
    s.wait_for(&id2, |d| {
        d["status"] == "idle" && d["raw"].as_array().unwrap().len() >= 2
    })
    .await;

    // Chinese body search (FTS5 trigram)
    let hits = s
        .get("/sessions/search?q=%E8%93%9D%E7%BB%BF%E5%8F%91%E5%B8%83")
        .await;
    let arr = hits.as_array().unwrap();
    assert_eq!(arr.len(), 1);
    assert_eq!(arr[0]["id"], id1);
    assert!(arr[0]["snippet"].as_str().unwrap().contains("蓝绿发布"));

    // Japanese body search (FTS5 trigram)
    let hits = s
        .get("/sessions/search?q=%E3%83%A9%E3%83%BC%E3%83%A1%E3%83%B3")
        .await;
    let arr = hits.as_array().unwrap();
    assert_eq!(arr.len(), 1);
    assert_eq!(arr[0]["id"], id2);
    assert!(arr[0]["snippet"].as_str().unwrap().contains("ラーメン"));

    // Short (<3 chars) LIKE fallback
    let hits = s.get("/sessions/search?q=%E5%9B%9E%E6%BB%9A").await;
    let arr = hits.as_array().unwrap();
    assert_eq!(arr.len(), 1);
    assert_eq!(arr[0]["id"], id1);

    // Title search
    let hits = s.get("/sessions/search?q=deployment").await;
    let arr = hits.as_array().unwrap();
    assert_eq!(arr.len(), 1);
    assert_eq!(arr[0]["id"], id1);

    // Deleting a session removes it from FTS results
    let resp = s.send("DELETE", &format!("/sessions/{id1}"), None).await;
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    let hits = s
        .get("/sessions/search?q=%E8%93%9D%E7%BB%BF%E5%8F%91%E5%B8%83")
        .await;
    assert!(hits.as_array().unwrap().is_empty());

    s.stop().await;
}

#[tokio::test]
async fn fork_at_turn_boundary_and_edit_message_preserve_original() {
    let s = start_server("fork").await;
    let id = s
        .create(json!({ "provider_id": "mock", "title": "Original chat" }))
        .await;

    // Turn 1: seq 0 (user), seq 1 (assistant)
    s.steer(&id, "first question").await;
    s.wait_for(&id, |d| {
        d["status"] == "idle" && d["raw"].as_array().unwrap().len() == 2
    })
    .await;

    // Turn 2: seq 2 (user), seq 3 (assistant)
    s.steer(&id, "second question").await;
    s.wait_for(&id, |d| {
        d["status"] == "idle" && d["raw"].as_array().unwrap().len() == 4
    })
    .await;

    // 1. Fork after turn 1 (up_to_seq = 2) without a new message
    let forked: Value = s
        .ok(
            "POST",
            &format!("/sessions/{id}/fork"),
            Some(json!({ "up_to_seq": 2 })),
        )
        .await;
    let forked_id = forked["id"].as_str().unwrap().to_string();
    assert_ne!(forked_id, id);
    assert_eq!(forked["title"], "Original chat (fork)");
    assert_eq!(forked["raw"].as_array().unwrap().len(), 2);

    // 2. Edit turn 2's user message (fork at up_to_seq = 2 with replacement message)
    let edited: Value = s
        .ok(
            "POST",
            &format!("/sessions/{id}/fork"),
            Some(json!({ "up_to_seq": 2, "message": "revised second question" })),
        )
        .await;
    let edited_id = edited["id"].as_str().unwrap().to_string();
    let edited_done = s
        .wait_for(&edited_id, |d| {
            d["status"] == "idle" && d["raw"].as_array().unwrap().len() == 4
        })
        .await;
    assert_eq!(
        edited_done["raw"][2]["content"][0]["text"],
        "revised second question"
    );

    // Original session is untouched
    let orig = s.get(&format!("/sessions/{id}")).await;
    assert_eq!(orig["raw"].as_array().unwrap().len(), 4);
    assert_eq!(orig["raw"][2]["content"][0]["text"], "second question");

    // Out-of-range up_to_seq returns 400
    let bad = s
        .send(
            "POST",
            &format!("/sessions/{id}/fork"),
            Some(json!({ "up_to_seq": 99 })),
        )
        .await;
    assert_eq!(bad.status(), StatusCode::BAD_REQUEST);

    s.stop().await;
}
