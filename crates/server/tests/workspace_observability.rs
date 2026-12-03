//! Integration tests for workspace observability endpoints (background tasks + git changes/diff).

mod common;

use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

use axum::http::StatusCode;
use common::*;
use oort_storage::SqliteSessionStore;
use serde_json::{Value, json};

fn temp_git_workspace(tag: &str) -> PathBuf {
    let dir = temp_dir(tag);
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(&dir)
            .output()
            .expect("git must be installed");
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "-b", "main"]);
    git(&["config", "user.email", "test@example.com"]);
    git(&["config", "user.name", "Test User"]);
    std::fs::write(dir.join("hello.txt"), "line1\nline2\n").unwrap();
    git(&["add", "hello.txt"]);
    git(&["commit", "-m", "init"]);
    dir.canonicalize().unwrap()
}

#[tokio::test]
async fn workspace_bg_tasks_and_git_changes_api() {
    let ws = temp_git_workspace("obs-api");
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

    // 1. Background tasks: start one via the session's manager and inspect via HTTP
    let ctx =
        s.manager
            .registry()
            .builtin_context_for_session(Some(ws.clone()), None, Some(sid.clone()));
    let started = ctx
        .bg_tasks
        .start("echo hello-obs; sleep 10", &ws, None)
        .await
        .unwrap();

    let body = s.get(&format!("/sessions/{sid}/bg-tasks")).await;
    let tasks = body["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0]["task_id"], started.task_id);

    tokio::time::sleep(std::time::Duration::from_millis(120)).await;
    let out = s
        .get(&format!(
            "/sessions/{sid}/bg-tasks/{}/output?offset=0",
            started.task_id
        ))
        .await;
    assert!(
        out["output"].as_str().unwrap().contains("hello-obs"),
        "out={out}"
    );

    let http = reqwest::Client::new();
    let stop_res = http
        .post(format!(
            "{}/sessions/{sid}/bg-tasks/{}/stop",
            s.base, started.task_id
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(stop_res.status(), StatusCode::OK);
    let stopped: Value = stop_res.json().await.unwrap();
    assert_eq!(stopped["status"], "stopped");

    // 2. Git changes & diff: modify tracked file + add untracked file
    std::fs::write(ws.join("hello.txt"), "line1\nline2-edited\nline3\n").unwrap();
    std::fs::write(ws.join("new_note.md"), "# Note\nhello world\n").unwrap();

    let changes = s.get(&format!("/sessions/{sid}/changes")).await;
    assert_eq!(changes["has_workspace"], true);
    assert_eq!(changes["is_git_repo"], true);
    assert_eq!(changes["branch"], "main");
    let files = changes["files"].as_array().unwrap();
    assert_eq!(files.len(), 2, "files={files:?}");

    let diff = s
        .get(&format!("/sessions/{sid}/changes/diff?path=hello.txt"))
        .await;
    assert!(diff["diff"].as_str().unwrap().contains("+line2-edited"));

    let diff = s
        .get(&format!("/sessions/{sid}/changes/diff?path=new_note.md"))
        .await;
    assert!(diff["diff"].as_str().unwrap().contains("+# Note"));

    // Path traversal rejected
    let res = http
        .get(format!(
            "{}/sessions/{sid}/changes/diff?path=../etc/passwd",
            s.base
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);

    let _ = std::fs::remove_dir_all(&ws);
}
