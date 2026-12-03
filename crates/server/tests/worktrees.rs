//! Git worktree isolated sessions (#106): creation, diff against the base, merge, discard,
//! orphaned cleanup.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use axum::http::StatusCode;
use common::*;
use oort_storage::SqliteSessionStore;
use serde_json::{Value, json};

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git must be installed");
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn repo(root: &Path) -> PathBuf {
    let dir = root.join("repo");
    std::fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["config", "user.email", "test@example.com"]);
    git(&dir, &["config", "user.name", "Test User"]);
    std::fs::write(dir.join("hello.txt"), "line1\n").unwrap();
    git(&dir, &["add", "."]);
    git(&dir, &["commit", "-q", "-m", "init"]);
    dir.canonicalize().unwrap()
}

async fn send(s: &Server, method: &str, path: &str, body: Option<Value>) -> (StatusCode, Value) {
    let r = s.send(method, path, body).await;
    let status = StatusCode::from_u16(r.status().as_u16()).unwrap();
    let text = r.text().await.unwrap();
    let v = serde_json::from_str(&text).unwrap_or(Value::String(text));
    (status, v)
}

async fn isolated(s: &Server, ws: &Path, message: Option<&str>) -> (String, Value) {
    let mut body = json!({
        "provider_id": "mock",
        "builtin_groups": ["workspace"],
        "workspace_root": ws.to_string_lossy(),
        "isolation": "worktree",
    });
    if let Some(m) = message {
        body["title"] = json!(m);
    }
    let id = s.create(body).await;
    let d = s.get(&format!("/sessions/{id}")).await;
    let wt = d["lineage"]["worktree"].clone();
    assert!(wt.is_object(), "no worktree in {d}");
    (id, wt)
}

#[tokio::test]
async fn worktree_sessions_merge_discard_and_cleanup() {
    let tmp = temp_dir("worktrees");
    let wts = tmp.join("wts");
    // SAFETY: the only test in this binary; nothing else reads the environment concurrently.
    unsafe { std::env::set_var("OORT_WORKTREE_DIR", &wts) };
    let ws = repo(&tmp);
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;

    // The new-chat probe.
    let probe = s
        .get(&format!("/git/repo?path={}", ws.to_string_lossy()))
        .await;
    assert_eq!(probe["is_git_repo"], true, "{probe}");
    assert_eq!(probe["is_toplevel"], true);
    assert_eq!(probe["repo"]["current_branch"], "main");
    let plain = tmp.join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    let probe = s
        .get(&format!("/git/repo?path={}", plain.to_string_lossy()))
        .await;
    // `plain` sits in the temp dir, which may itself be inside a repository.
    assert_eq!(probe["is_toplevel"], false, "{probe}");

    // Not the top level of a repository: refused, nothing left behind.
    let (status, body) = send(
        &s,
        "POST",
        "/sessions",
        Some(json!({
            "provider_id": "mock",
            "builtin_groups": ["workspace"],
            "workspace_root": plain.to_string_lossy(),
            "isolation": "worktree",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, _) = send(
        &s,
        "POST",
        "/sessions",
        Some(json!({
            "provider_id": "mock",
            "builtin_groups": ["workspace"],
            "workspace_root": ws.to_string_lossy(),
            "isolation": "sideways",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(s.get("/worktrees").await["worktrees"], json!([]));

    // 1. Create, change, commit, merge (squash) and clean up.
    let (sid, wt) = isolated(&s, &ws, Some("Fix auth token refresh")).await;
    let branch = wt["branch"].as_str().unwrap().to_string();
    assert!(
        branch.starts_with("oort/fix-auth-token-refresh-"),
        "{branch}"
    );
    assert_eq!(wt["base_ref"], "main");
    let path = PathBuf::from(wt["path"].as_str().unwrap());
    assert!(path.starts_with(wts.canonicalize().unwrap()), "{path:?}");
    assert!(path.join("hello.txt").is_file());
    let d = s.get(&format!("/sessions/{sid}")).await;
    assert_eq!(
        d["lineage"]["workspace_root"],
        ws.to_string_lossy().as_ref(),
        "workspace_root keeps the source repository"
    );

    std::fs::write(path.join("hello.txt"), "line1\nline2\n").unwrap();
    std::fs::write(path.join("new.txt"), "fresh\n").unwrap();
    let changes = s.get(&format!("/sessions/{sid}/changes")).await;
    assert_eq!(changes["branch"], branch.as_str());
    assert_eq!(changes["base"].as_str().unwrap().len(), 7);
    let files: Vec<&str> = changes["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["path"].as_str().unwrap())
        .collect();
    assert_eq!(files, ["hello.txt", "new.txt"], "{changes}");
    // The source checkout is untouched.
    assert_eq!(
        std::fs::read_to_string(ws.join("hello.txt")).unwrap(),
        "line1\n"
    );

    git(&path, &["add", "."]);
    git(&path, &["commit", "-q", "-m", "work"]);
    let changes = s.get(&format!("/sessions/{sid}/changes")).await;
    assert_eq!(
        changes["files"].as_array().unwrap().len(),
        2,
        "committed changes stay visible"
    );
    let diff = s
        .get(&format!("/sessions/{sid}/changes/diff?path=hello.txt"))
        .await;
    assert!(diff["diff"].as_str().unwrap().contains("+line2"), "{diff}");

    let st = s.get(&format!("/sessions/{sid}/worktree")).await;
    assert_eq!(st["worktree"]["ahead"], 1, "{st}");
    assert_eq!(st["worktree"]["dirty_files"], json!([]));
    assert_eq!(st["worktree"]["status"], "active");

    // Unmerged commits: a plain discard is refused.
    let (status, body) = send(
        &s,
        "POST",
        &format!("/sessions/{sid}/worktree/discard"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");

    // The target dirty: refused without touching it.
    std::fs::write(ws.join("hello.txt"), "local\n").unwrap();
    let (status, body) = send(
        &s,
        "POST",
        &format!("/sessions/{sid}/worktree/merge"),
        Some(json!({"mode": "squash"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    git(&ws, &["checkout", "--", "hello.txt"]);

    let merged = s
        .ok(
            "POST",
            &format!("/sessions/{sid}/worktree/merge"),
            Some(json!({"mode": "squash", "commit_message": "Squash fix", "cleanup_after": true})),
        )
        .await;
    assert_eq!(merged["merged"], true, "{merged}");
    assert_eq!(merged["cleaned_up"], true);
    assert_eq!(git(&ws, &["log", "-1", "--format=%s"]), "Squash fix");
    assert_eq!(
        std::fs::read_to_string(ws.join("new.txt")).unwrap(),
        "fresh\n"
    );
    assert!(!path.exists());
    assert!(git(&ws, &["branch", "--list", &branch]).is_empty());
    let d = s.get(&format!("/sessions/{sid}")).await;
    assert!(d["lineage"].get("worktree").is_none(), "{d}");
    assert_eq!(
        s.get(&format!("/sessions/{sid}/worktree")).await["worktree"],
        Value::Null
    );
    // Detached: the session works in the source repository again.
    let changes = s.get(&format!("/sessions/{sid}/changes")).await;
    assert_eq!(changes["branch"], "main");
    assert!(changes.get("base").is_none());

    // 2. Uncommitted work: a plain discard is refused, a forced one removes everything.
    let (sid2, wt2) = isolated(&s, &ws, None).await;
    let branch2 = wt2["branch"].as_str().unwrap().to_string();
    assert!(branch2.starts_with("oort/session-"), "{branch2}");
    let path2 = PathBuf::from(wt2["path"].as_str().unwrap());
    std::fs::write(path2.join("scratch.txt"), "wip\n").unwrap();
    let (status, body) = send(
        &s,
        "POST",
        &format!("/sessions/{sid2}/worktree/discard"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(path2.join("scratch.txt").exists());
    let res = s
        .ok(
            "POST",
            &format!("/sessions/{sid2}/worktree/discard"),
            Some(json!({"force": true})),
        )
        .await;
    assert_eq!(res["branch_deleted"], true, "{res}");
    assert!(!path2.exists());
    assert!(git(&ws, &["branch", "--list", &branch2]).is_empty());

    // 3. A deleted session leaves its worktree orphaned until it is cleaned up.
    let (sid3, wt3) = isolated(&s, &ws, Some("orphan")).await;
    let path3 = PathBuf::from(wt3["path"].as_str().unwrap());
    s.ok("DELETE", &format!("/sessions/{sid3}"), None).await;
    assert!(
        path3.exists(),
        "deleting a session never removes its worktree"
    );
    let list = s.get("/worktrees").await;
    let item = list["worktrees"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["id"] == wt3["id"])
        .cloned()
        .unwrap();
    assert_eq!(item["status"], "orphaned", "{item}");
    assert_eq!(item["exists"], true);
    assert!(item["disk_bytes"].as_u64().unwrap() > 0);
    assert_eq!(item["session_title"], Value::Null);
    let id3 = item["id"].as_str().unwrap();
    s.ok("DELETE", &format!("/worktrees/{id3}"), None).await;
    assert!(!path3.exists());
    let list = s.get("/worktrees").await;
    assert!(
        !list["worktrees"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["id"] == wt3["id"])
    );
    s.ok("POST", "/worktrees/prune", None).await;

    s.stop().await;
    let _ = std::fs::remove_dir_all(&tmp);
}
