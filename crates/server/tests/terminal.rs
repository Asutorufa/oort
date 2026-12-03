//! Integration tests for live background-task tails and the PTY terminal API (#107).

mod common;

use std::sync::Arc;
use std::time::Duration;

use axum::http::StatusCode;
use common::*;
use futures_util::StreamExt;
use oort_storage::SqliteSessionStore;
use serde_json::{Value, json};

async fn server(tag: &str) -> (Server, std::path::PathBuf, String) {
    let ws = temp_dir(tag).canonicalize().unwrap();
    let store = Arc::new(
        SqliteSessionStore::connect("sqlite::memory:")
            .await
            .unwrap(),
    );
    let s = Server::start(store, &ws, vec![]).await;
    let sid = s
        .create(json!({
            "provider_id": "mock",
            "builtin_groups": ["workspace"],
            "workspace_root": ws.to_string_lossy()
        }))
        .await;
    (s, ws, sid)
}

#[tokio::test]
async fn bg_task_stream_tails_output_then_reports_status() {
    let (s, ws, sid) = server("bg-stream").await;
    let ctx =
        s.manager
            .registry()
            .builtin_context_for_session(Some(ws.clone()), None, Some(sid.clone()));
    let task = ctx
        .bg_tasks
        .start("echo first; sleep 0.3; echo second", &ws, None)
        .await
        .unwrap();

    let res = reqwest::Client::new()
        .get(format!(
            "{}/sessions/{sid}/bg-tasks/{}/stream?offset=0",
            s.base, task.task_id
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let mut body = res.bytes_stream();
    let mut text = String::new();
    let read = async {
        while let Some(chunk) = body.next().await {
            text.push_str(&String::from_utf8_lossy(&chunk.unwrap()));
            if text.contains("event: status") {
                break;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(10), read)
        .await
        .expect("stream ends with a status event");
    assert!(text.contains("first") && text.contains("second"), "{text}");
    assert!(text.contains("\"status\":\"exited\""), "{text}");

    let missing = reqwest::Client::new()
        .get(format!("{}/sessions/{sid}/bg-tasks/bg_404/stream", s.base))
        .send()
        .await
        .unwrap();
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn terminal_rest_lifecycle_and_origin_check() {
    if !cfg!(unix) {
        return;
    }
    let (s, ws, sid) = server("term-api").await;
    let http = reqwest::Client::new();

    let cfg = s.get("/terminal/config").await;
    assert!(cfg["max_terminals"].as_u64().is_some_and(|n| n > 0));

    // A cross-site page may not open a shell.
    let res = http
        .post(format!("{}/terminal/sessions", s.base))
        .header("origin", "https://evil.example")
        .json(&json!({ "session_id": sid }))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    // The browser's own `Sec-Fetch-Site` can't make a foreign page pass...
    let res = http
        .post(format!("{}/terminal/sessions", s.base))
        .header("origin", "https://evil.example")
        .header("sec-fetch-site", "cross-site")
        .json(&json!({ "session_id": sid }))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    // ...but lets this server's own page through a proxy that rewrites Host.
    let res = http
        .post(format!("{}/terminal/sessions", s.base))
        .header("origin", "https://oort.proxy.example:5000")
        .header("sec-fetch-site", "same-origin")
        .json(&json!({ "session_id": sid }))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let proxied: Value = res.json().await.unwrap();
    let res = http
        .delete(format!(
            "{}/terminal/sessions/{}",
            s.base,
            proxied["term_id"].as_str().unwrap()
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NO_CONTENT);

    let res = http
        .post(format!("{}/terminal/sessions", s.base))
        .json(&json!({ "session_id": sid, "cols": 90, "rows": 20 }))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let info: Value = res.json().await.unwrap();
    let term_id = info["term_id"].as_str().unwrap().to_string();
    assert_eq!(info["kind"], "local");
    assert_eq!(info["cwd"], ws.to_string_lossy().as_ref());
    assert_eq!(info["cols"], 90);

    let list = s.get(&format!("/terminal/sessions?session_id={sid}")).await;
    assert_eq!(list.as_array().unwrap().len(), 1);

    let term = s.manager.terminals().get(&term_id).unwrap();
    term.write(b"echo term-$((6*7))\n").unwrap();
    let mut buf = Value::Null;
    for _ in 0..100 {
        buf = s.get(&format!("/terminal/sessions/{term_id}/buffer")).await;
        if buf["text"].as_str().unwrap_or("").contains("term-42") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        buf["text"].as_str().unwrap().contains("term-42"),
        "buf={buf}"
    );

    let res = http
        .delete(format!("{}/terminal/sessions/{term_id}", s.base))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    let list = s.get(&format!("/terminal/sessions?session_id={sid}")).await;
    assert!(list.as_array().unwrap().is_empty());
}
