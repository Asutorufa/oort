//! Remote SSH workspaces (#100): host management API, SSH Project roots and standalone SSH
//! sessions. No SSH server is needed: the hosts point at an unresolvable name, so every
//! connection fails fast and must surface as a clean error rather than a crash.

use std::sync::Arc;

use axum::http::StatusCode;
use oort_storage::SqliteSessionStore;
use serde_json::{Value, json};

use crate::common;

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
async fn ssh_hosts_crud_projects_sessions_and_failures() {
    let tmp = common::temp_dir("ssh-hosts");
    let web = tmp.join("web");
    std::fs::create_dir_all(&web).unwrap();
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let srv = common::Server::start(store, &web, vec![]).await;

    // Validation: option injection, unknown strictness, relative default path.
    for bad in [
        json!({"name": "x", "host": "-oProxyCommand=sh"}),
        json!({"name": "x", "host": "h", "strict_host_key": "no"}),
        json!({"name": "x", "host": "h", "default_path": "srv/app"}),
        json!({"name": " ", "host": "h"}),
    ] {
        let (status, body) = req_json(&srv, "POST", "/ssh/hosts", Some(bad.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad} -> {body}");
    }

    let (status, host) = req_json(
        &srv,
        "POST",
        "/ssh/hosts",
        Some(json!({
            "name": "gpu-box",
            "host": "gpu-box.invalid",
            "username": " ubuntu ",
            "port": 2222,
            "default_path": "/srv/train/",
            "identity_file": ""
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{host}");
    let host_id = host["id"].as_str().unwrap().to_string();
    assert_eq!(host["username"], "ubuntu");
    assert_eq!(host["default_path"], "/srv/train");
    assert_eq!(host["identity_file"], Value::Null);
    assert_eq!(host["strict_host_key"], "yes");

    let (status, dup) = req_json(
        &srv,
        "POST",
        "/ssh/hosts",
        Some(json!({"name": "gpu-box", "host": "other"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{dup}");

    let (status, updated) = req_json(
        &srv,
        "PATCH",
        &format!("/ssh/hosts/{host_id}"),
        Some(json!({
            "name": "gpu-box",
            "host": "gpu-box.invalid",
            "strict_host_key": "accept-new",
            "default_path": "/srv/train"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    assert_eq!(updated["strict_host_key"], "accept-new");
    let (_, list) = req_json(&srv, "GET", "/ssh/hosts", None).await;
    assert_eq!(list.as_array().unwrap().len(), 1);

    let (status, cfg) = req_json(&srv, "GET", "/ssh/config-hosts", None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(cfg.is_array());

    // A failing probe is a report, not an error.
    let (status, report) =
        req_json(&srv, "POST", &format!("/ssh/hosts/{host_id}/test"), None).await;
    assert_eq!(status, StatusCode::OK, "{report}");
    assert_eq!(report["ok"], false);
    assert!(report["error"]["message"].is_string(), "{report}");
    let (status, st) = req_json(&srv, "GET", &format!("/ssh/hosts/{host_id}/status"), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(st["connected"], false);

    // Remote browsing fails cleanly.
    let (status, _) = req_json(
        &srv,
        "GET",
        &format!("/fs/list?ssh_host_id={host_id}&path=/srv"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);

    // Mixed local + SSH project; unknown hosts and relative remote paths are rejected.
    let (status, bad) = req_json(
        &srv,
        "POST",
        "/projects",
        Some(json!({
            "name": "bad",
            "roots": [{ "alias": "gpu", "path": "/srv", "ssh_host_id": "nope" }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
    let (status, bad) = req_json(
        &srv,
        "POST",
        "/projects",
        Some(json!({
            "name": "bad",
            "roots": [{ "alias": "gpu", "path": "../srv", "ssh_host_id": host_id }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");

    let (status, project) = req_json(
        &srv,
        "POST",
        "/projects",
        Some(json!({
            "name": "ML stack",
            "default_provider_id": "mock",
            "roots": [
                { "alias": "web", "path": web.to_string_lossy(), "is_primary": true },
                { "alias": "gpu", "path": "/srv/train/", "ssh_host_id": host_id },
                { "alias": "logs", "path": "/var/log/app", "ssh_host_id": host_id, "read_only": true }
            ]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    let project_id = project["id"].as_str().unwrap().to_string();
    assert_eq!(project["roots"][1]["path"], "/srv/train");

    let (status, sess) = req_json(
        &srv,
        "POST",
        "/sessions",
        Some(json!({ "project_id": project_id })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{sess}");
    let sid = sess["id"].as_str().unwrap().to_string();
    let detail = srv.get(&format!("/sessions/{sid}")).await;
    // The local primary stays the session's (local) workspace_root.
    assert_eq!(
        detail["lineage"]["workspace_root"]
            .as_str()
            .map(std::path::Path::new),
        Some(web.canonicalize().unwrap().as_path())
    );
    let tools: Vec<String> = common::tool_names(&detail);
    assert!(tools.iter().any(|t| t == "run_command"), "{tools:?}");

    // Git changes list every root; the unreachable SSH roots degrade to "not a repo".
    let (status, changes) = req_json(&srv, "GET", &format!("/sessions/{sid}/changes"), None).await;
    assert_eq!(status, StatusCode::OK, "{changes}");
    let roots = changes["roots"].as_array().unwrap();
    assert_eq!(roots.len(), 3, "{changes}");
    let gpu = roots.iter().find(|r| r["alias"] == "gpu").unwrap();
    assert_eq!(gpu["ssh_host"], "gpu-box");
    assert_eq!(gpu["is_git_repo"], false);
    assert!(roots.iter().find(|r| r["alias"] == "web").unwrap()["ssh_host"].is_null());

    // `@file` autocomplete still answers with the local root's files.
    std::fs::write(web.join("App.tsx"), "x").unwrap();
    let (status, files) =
        req_json(&srv, "GET", &format!("/sessions/{sid}/files?q=app"), None).await;
    assert_eq!(status, StatusCode::OK, "{files}");
    assert!(
        files
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["path"] == "web/App.tsx"),
        "{files}"
    );

    // The host cannot be removed while a project root uses it.
    let (status, err) = req_json(&srv, "DELETE", &format!("/ssh/hosts/{host_id}"), None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{err}");
    assert!(err["error"].as_str().unwrap().contains("gpu-box"));

    // Standalone session on a remote directory.
    let (status, bad) = req_json(
        &srv,
        "POST",
        "/sessions",
        Some(json!({
            "provider_id": "mock",
            "builtin_groups": ["workspace"],
            "workspace_root": "relative/dir",
            "workspace_ssh_host_id": host_id
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
    let remote_sid = srv
        .create(json!({
            "provider_id": "mock",
            "builtin_groups": ["workspace"],
            "workspace_root": "/srv/train",
            "workspace_ssh_host_id": host_id
        }))
        .await;
    let detail = srv.get(&format!("/sessions/{remote_sid}")).await;
    assert_eq!(detail["lineage"]["workspace_root"], "/srv/train");
    assert_eq!(detail["lineage"]["workspace_ssh_host_id"], host_id.as_str());
    let (status, changes) = req_json(
        &srv,
        "GET",
        &format!("/sessions/{remote_sid}/changes"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{changes}");
    assert_eq!(changes["ssh_host"], "gpu-box");
    assert_eq!(changes["has_workspace"], true);

    // Detach the roots, then the host can go.
    srv.ok("DELETE", &format!("/projects/{project_id}"), None)
        .await;
    let (status, _) = req_json(&srv, "DELETE", &format!("/ssh/hosts/{host_id}"), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    // The standalone session lost its host (ON DELETE SET NULL).
    let detail = srv.get(&format!("/sessions/{remote_sid}")).await;
    assert!(detail["lineage"]["workspace_ssh_host_id"].is_null());

    srv.stop().await;
    let _ = std::fs::remove_dir_all(&tmp);
}
