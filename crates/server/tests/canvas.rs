//! End-to-end tests for `render_canvas` tool registration, validation, and workspace file APIs.

mod common;

use std::sync::Arc;

use common::*;
use oort_storage::SqliteSessionStore;
use serde_json::json;

#[tokio::test]
async fn render_canvas_tool_available_with_visuals_and_disabled_when_off() {
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let ws = temp_dir("canvas-ws-a");
    let s = Server::start(store, &ws, vec![]).await;

    let id = s
        .create(json!({ "provider_id": "mock", "builtin_tools": false }))
        .await;
    let names = tool_names(&s.get(&format!("/sessions/{id}")).await);
    assert!(names.contains(&"render_canvas".to_string()), "{names:?}");
    assert!(names.contains(&"render_widget".to_string()), "{names:?}");

    let off = s
        .create(json!({
            "provider_id": "mock",
            "builtin_tools": false,
            "visuals": "off"
        }))
        .await;
    let off_names = tool_names(&s.get(&format!("/sessions/{off}")).await);
    assert!(
        !off_names.contains(&"render_canvas".to_string()),
        "{off_names:?}"
    );
    s.stop().await;
}

#[tokio::test]
async fn workspace_file_endpoints_save_read_and_enforce_containment() {
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let ws = temp_dir("canvas-ws-b");
    let s = Server::start(store, &ws, vec![]).await;

    let id = s
        .create(json!({
            "provider_id": "mock",
            "builtin_groups": ["workspace"],
            "workspace_root": ws.to_string_lossy()
        }))
        .await;

    // Save a canvas file into a nested relative path.
    let saved = s
        .ok(
            "POST",
            &format!("/sessions/{id}/workspace-file"),
            Some(json!({
                "path": "artifacts/demo.html",
                "content": "<!doctype html><h1>Hello Canvas</h1>"
            })),
        )
        .await;
    assert_eq!(saved["path"], "artifacts/demo.html");
    assert_eq!(saved["bytes"], "<!doctype html><h1>Hello Canvas</h1>".len());

    // Read it back via the workspace-file preview endpoint.
    let loaded = s
        .get(&format!(
            "/sessions/{id}/workspace-file?path=artifacts/demo.html"
        ))
        .await;
    assert_eq!(loaded["path"], "artifacts/demo.html");
    assert_eq!(loaded["content"], "<!doctype html><h1>Hello Canvas</h1>");

    // Path traversal is rejected on both read and write.
    assert_eq!(
        s.send(
            "GET",
            &format!("/sessions/{id}/workspace-file?path=../escape.html"),
            None,
        )
        .await
        .status(),
        400
    );
    assert_eq!(
        s.send(
            "POST",
            &format!("/sessions/{id}/workspace-file"),
            Some(json!({ "path": "../escape.html", "content": "nope" })),
        )
        .await
        .status(),
        400
    );

    s.stop().await;
}
