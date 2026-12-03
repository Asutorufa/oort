//! Integration tests for First-Class Projects with Multi-Root Workspaces (#62).

mod common;

use std::process::Command;
use std::sync::Arc;

use axum::http::StatusCode;
use oort_storage::SqliteSessionStore;
use serde_json::{Value, json};

fn init_git_repo(dir: &std::path::Path) {
    for args in [
        &["init", "-q"][..],
        &["config", "user.email", "test@oort.local"],
        &["config", "user.name", "Oort Test"],
    ] {
        let status = Command::new("git")
            .args(args)
            .current_dir(dir)
            .status()
            .expect("git");
        assert!(status.success(), "git {args:?} failed");
    }
}

async fn req_json(
    srv: &common::Server,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let r = srv.send(method, path, body).await;
    let status = StatusCode::from_u16(r.status().as_u16()).unwrap();
    let text = r.text().await.unwrap();
    let val = if text.is_empty() {
        Value::Null
    } else {
        serde_json::from_str(&text).unwrap_or(Value::String(text))
    };
    (status, val)
}

#[tokio::test]
async fn projects_crud_multi_root_mentions_and_git_changes() {
    let tmp = common::temp_dir("projects");
    let backend_dir = tmp.join("backend");
    let web_dir = tmp.join("web");
    let ref_dir = tmp.join("ref");
    std::fs::create_dir_all(&backend_dir).unwrap();
    std::fs::create_dir_all(&web_dir).unwrap();
    std::fs::create_dir_all(&ref_dir).unwrap();

    init_git_repo(&backend_dir);
    std::fs::write(backend_dir.join("main.rs"), "fn main() {}\n").unwrap();
    Command::new("git")
        .args(["add", "."])
        .current_dir(&backend_dir)
        .status()
        .unwrap();
    Command::new("git")
        .args(["commit", "-q", "-m", "init"])
        .current_dir(&backend_dir)
        .status()
        .unwrap();
    std::fs::write(
        backend_dir.join("main.rs"),
        "fn main() {\n    println!(\"hi\");\n}\n",
    )
    .unwrap();

    init_git_repo(&web_dir);
    std::fs::write(web_dir.join("App.tsx"), "export const App = () => null;\n").unwrap();

    std::fs::write(ref_dir.join("schema.json"), "{\"v\":1}\n").unwrap();

    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let srv = common::Server::start(store, &backend_dir, vec![]).await;

    // 1. Create Project via REST API
    let (status, created) = req_json(
        &srv,
        "POST",
        "/projects",
        Some(json!({
            "name": "Oort Core",
            "description": "Multi-root workspace",
            "default_provider_id": "mock",
            "instructions": "Never modify @ref.",
            "roots": [
                { "alias": "backend", "path": backend_dir.to_string_lossy(), "is_primary": true },
                { "alias": "web", "path": web_dir.to_string_lossy() },
                { "alias": "ref", "path": ref_dir.to_string_lossy(), "read_only": true }
            ]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let project_id = created["id"].as_str().unwrap().to_string();
    assert_eq!(created["roots"].as_array().unwrap().len(), 3);

    // 2. Create session bound to the Project
    let (status, sess) = req_json(
        &srv,
        "POST",
        "/sessions",
        Some(json!({
            "project_id": project_id,
            "mentioned_files": ["backend/main.rs", "ref/schema.json"],
            "message": "check both files"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{sess}");
    let sid = sess["id"].as_str().unwrap().to_string();

    let (status, detail) = req_json(&srv, "GET", &format!("/sessions/{sid}"), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        detail["lineage"]["project_id"].as_str(),
        Some(project_id.as_str())
    );
    assert_eq!(detail["lineage"]["kind"].as_str(), Some("chat"));
    assert_eq!(detail["lineage"]["trigger_mode"].as_str(), Some("always"));

    // 3. Multi-root @file autocomplete prefixes `<alias>/`
    let (status, files) = req_json(&srv, "GET", &format!("/sessions/{sid}/files?q="), None).await;
    assert_eq!(status, StatusCode::OK);
    let paths: Vec<&str> = files
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v["path"].as_str())
        .collect();
    assert!(paths.contains(&"backend/main.rs"), "paths: {paths:?}");
    assert!(paths.contains(&"web/App.tsx"), "paths: {paths:?}");
    assert!(paths.contains(&"ref/schema.json"), "paths: {paths:?}");

    // 4. Multi-root Git changes grouped by root
    let (status, changes) = req_json(&srv, "GET", &format!("/sessions/{sid}/changes"), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(changes["has_workspace"], Value::Bool(true));
    assert_eq!(changes["is_git_repo"], Value::Bool(true));
    let roots = changes["roots"].as_array().unwrap();
    assert_eq!(roots.len(), 3);
    assert_eq!(roots[0]["alias"], "backend");
    assert_eq!(roots[0]["is_primary"], true);
    assert!(!roots[0]["files"].as_array().unwrap().is_empty());
    assert_eq!(roots[1]["alias"], "web");
    assert!(!roots[1]["files"].as_array().unwrap().is_empty());
    assert_eq!(roots[2]["alias"], "ref");
    assert_eq!(roots[2]["read_only"], true);

    // 5. Diff for a specific root
    let (status, diff) = req_json(
        &srv,
        "GET",
        &format!("/sessions/{sid}/changes/diff?root=backend&path=main.rs"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{diff}");
    assert!(diff["diff"].as_str().unwrap().contains("println!"));

    // 6. Read-only enforcement on workspace-file write
    let (status, err) = req_json(
        &srv,
        "POST",
        &format!("/sessions/{sid}/workspace-file"),
        Some(json!({
            "root": "ref",
            "path": "schema.json",
            "content": "{}"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{err}");
    assert!(err["error"].as_str().unwrap().contains("read-only"));

    // 7. Deleting project leaves session intact with project_id = null
    let (status, _) = req_json(&srv, "DELETE", &format!("/projects/{project_id}"), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, detail_after) = req_json(&srv, "GET", &format!("/sessions/{sid}"), None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(detail_after["lineage"]["project_id"].is_null());

    srv.stop().await;
    let _ = std::fs::remove_dir_all(&tmp);
}
