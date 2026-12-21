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
    assert!(names.iter().any(|i| i == "render_canvas"), "{names:?}");
    assert!(names.iter().any(|i| i == "render_widget"), "{names:?}");

    let off = s
        .create(json!({
            "provider_id": "mock",
            "builtin_tools": false,
            "visuals": "off"
        }))
        .await;
    let off_names = tool_names(&s.get(&format!("/sessions/{off}")).await);
    assert!(
        !off_names.iter().any(|i| i == "render_canvas"),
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

#[tokio::test]
async fn canvas_preview_route_serves_sandboxed_html_versions() {
    use oort_agent::SessionStore;
    use oort_llm::{ContentPart, Message, Role, ToolCall, ToolResult};

    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let ws = temp_dir("canvas-preview");
    let s = Server::start(store.clone(), &ws, vec![]).await;

    let id = s
        .create(json!({ "provider_id": "mock", "builtin_tools": false }))
        .await;

    // Seed v1 (full HTML) and v2 (patched) into the session's message history.
    for (seq, msg) in (0u64..).zip([
        Message::new(
            Role::Assistant,
            vec![ContentPart::ToolCall(ToolCall {
                id: "call_1".into(),
                name: "render_canvas".into(),
                arguments: json!({
                    "id": "whale",
                    "title": "Whale 3D",
                    "kind": "html",
                    "content": "<!doctype html><html><head><title>Whale</title></head><body><h1>v1</h1></body></html>"
                }),
                signature: None,
            })],
        ),
        Message::new(
            Role::Tool,
            vec![ContentPart::ToolResult(ToolResult::ok(
                "call_1",
                Some("render_canvas"),
                "Displayed canvas",
            ))],
        ),
        Message::new(
            Role::Assistant,
            vec![ContentPart::ToolCall(ToolCall {
                id: "call_2".into(),
                name: "render_canvas".into(),
                arguments: json!({
                    "id": "whale",
                    "title": "Whale 3D",
                    "patches": [{ "search": "<h1>v1</h1>", "replace": "<h1>v2</h1>" }]
                }),
                signature: None,
            })],
        ),
        Message::new(
            Role::Tool,
            vec![ContentPart::ToolResult(ToolResult::ok(
                "call_2",
                Some("render_canvas"),
                "Updated canvas",
            ))],
        ),
    ]) {
        store.append_message(&id, seq, &msg, None).await.unwrap();
    }

    // Latest version (v2)
    let resp = s
        .send("GET", &format!("/sessions/{id}/canvas/preview/whale"), None)
        .await;
    assert_eq!(resp.status(), 200);
    assert_eq!(
        resp.headers().get("content-type").unwrap(),
        "text/html; charset=utf-8"
    );
    assert_eq!(
        resp.headers().get("content-security-policy").unwrap(),
        "sandbox allow-scripts"
    );
    assert_eq!(resp.headers().get("cache-control").unwrap(), "no-store");
    let body = resp.text().await.unwrap();
    assert!(body.contains("<h1>v2</h1>"), "{body}");
    assert!(body.contains("data-oort-canvas-bridge"), "{body}");

    // Explicit v1
    let v1 = s
        .send(
            "GET",
            &format!("/sessions/{id}/canvas/preview/whale?v=1"),
            None,
        )
        .await;
    assert_eq!(v1.status(), 200);
    assert!(v1.text().await.unwrap().contains("<h1>v1</h1>"));

    // Unknown canvas id -> 404
    let missing = s
        .send("GET", &format!("/sessions/{id}/canvas/preview/nope"), None)
        .await;
    assert_eq!(missing.status(), 404);

    s.stop().await;
}
