//! Pinned and archived sessions in `GET`/`PATCH /api/sessions`.

mod common;

use std::sync::Arc;

use common::*;
use oort_storage::SqliteSessionStore;
use serde_json::{Value, json};

fn ids(list: &Value) -> Vec<&str> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap())
        .collect()
}

#[tokio::test]
async fn pinned_sessions_sort_first_and_archived_ones_are_hidden() {
    let dir = temp_dir("organize");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let server = Server::start(store, &dir, vec![]).await;
    let a = server
        .create(json!({ "provider_id": "mock", "title": "a" }))
        .await;
    let b = server
        .create(json!({ "provider_id": "mock", "title": "b" }))
        .await;
    let c = server
        .create(json!({ "provider_id": "mock", "title": "c" }))
        .await;

    let before = server.get(&format!("/sessions/{a}")).await;
    let patched = server
        .ok(
            "PATCH",
            &format!("/sessions/{a}"),
            Some(json!({ "pinned": true })),
        )
        .await;
    assert_eq!(patched["pinned"], true);
    assert_eq!(patched["archived"], false);
    assert_eq!(
        patched["updated_at"], before["updated_at"],
        "organizing is not activity"
    );
    assert_eq!(ids(&server.get("/sessions").await)[0], a);

    server
        .ok(
            "PATCH",
            &format!("/sessions/{b}"),
            Some(json!({ "archived": true })),
        )
        .await;
    let default = server.get("/sessions").await;
    assert_eq!(ids(&default), [a.as_str(), c.as_str()]);
    let only = server.get("/sessions?archived=true").await;
    assert_eq!(ids(&only), [b.as_str()]);
    let all = server.get("/sessions?include_archived=true").await;
    assert_eq!(ids(&all).len(), 3);

    // One flag at a time: restoring leaves the pin alone.
    for body in [json!({ "archived": true }), json!({ "archived": false })] {
        server
            .ok("PATCH", &format!("/sessions/{a}"), Some(body))
            .await;
    }
    let restored = server.get(&format!("/sessions/{a}")).await;
    assert_eq!(restored["pinned"], true);
    assert_eq!(restored["archived"], false);

    let missing = server
        .send("PATCH", "/sessions/nope", Some(json!({ "pinned": true })))
        .await;
    assert_eq!(missing.status(), 404);
    server.stop().await;
}
