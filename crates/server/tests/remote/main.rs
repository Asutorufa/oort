//! Workspaces on other machines: SSH hosts (#100) and nodes that dial in (#322). The nodes are
//! the real `oort-node`, run inside the test and connected over a real socket.

#[path = "../acp/mock.rs"]
mod agent;
#[path = "../common/mod.rs"]
mod common;
mod ssh;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use clap::Parser;
use common::*;
use oort_server::external_agent::BridgeGrant;
use oort_storage::SqliteSessionStore;
use oort_storage::acp::{ExternalSessionControl, SessionControlTargetScope};
use serde_json::{Value, json};
use tokio::task::JoinHandle;

struct Node {
    id: String,
    dir: PathBuf,
    config: PathBuf,
    task: JoinHandle<Result<(), String>>,
}

async fn server(tag: &str) -> (Server, PathBuf) {
    let tmp = temp_dir(tag).canonicalize().unwrap();
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let web = tmp.join("web");
    std::fs::create_dir_all(&web).unwrap();
    (Server::start(store, &web, vec![]).await, tmp)
}

/// Runs `oort-node <args>` in the background.
fn run_node(config: &Path, args: &[&str]) -> JoinHandle<Result<(), String>> {
    let config = config.display().to_string();
    let mut argv = vec!["oort-node", "connect", "--config", &config];
    argv.extend(args);
    tokio::spawn(oort_node::cli::run(oort_node::cli::Cli::parse_from(argv)))
}

async fn wait_node(s: &Server, id: &str, online: bool) -> Value {
    for _ in 0..500 {
        let n = s.get(&format!("/nodes/{id}")).await;
        if n["online"] == online {
            return n;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the node did not become online={online}");
}

/// Pairs a node that exposes `<tmp>/<name>`, by the command the server shows.
async fn pair(s: &Server, tmp: &Path, name: &str, extra: &[&str]) -> Node {
    let dir = tmp.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let config = tmp.join(format!("{name}.json"));
    let e = s
        .ok("POST", "/nodes/enroll", Some(json!({ "name": name })))
        .await;
    let command = e["command"].as_str().unwrap().to_string();
    let root = dir.display().to_string();
    let mut args: Vec<&str> = command.split(' ').skip(2).collect();
    args.extend(["--root", &root]);
    args.extend(extra);
    let task = run_node(&config, &args);
    for _ in 0..500 {
        let nodes = s.get("/nodes").await;
        let found = nodes.as_array().unwrap().iter().find(|n| n["name"] == name);
        if let Some(n) = found
            && n["online"] == true
        {
            return Node {
                id: n["id"].as_str().unwrap().to_string(),
                dir,
                config,
                task,
            };
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the node did not connect: {task:?}");
}

async fn failed(s: &Server, method: &str, path: &str, body: Option<Value>, status: u16) -> String {
    let r = s.send(method, path, body).await;
    let got = r.status().as_u16();
    let text = r.text().await.unwrap();
    assert_eq!(got, status, "{method} {path}: {text}");
    text
}

async fn node_session(s: &Server, n: &Node) -> String {
    s.create(json!({
        "provider_id": "mock",
        "approval_policy": "auto_all",
        "builtin_groups": ["workspace"],
        "workspace_root": n.dir.display().to_string(),
        "remote_node_id": n.id,
    }))
    .await
}

/// Lets the mock model call one tool and returns its result.
async fn tool(s: &Server, sid: &str, name: &str, args: Value) -> Value {
    let before = results(&s.get(&format!("/sessions/{sid}")).await).len();
    s.steer(sid, &format!("@{name} {args}")).await;
    let mut d = s
        .wait_for(sid, |d| {
            results(d).len() > before || status(d) == "needs_approval"
        })
        .await;
    // A command on another machine asks even with `auto_all`.
    assert_eq!(status(&d) == "needs_approval", name == "run_command");
    if name == "run_command" {
        let id = d["pending_approvals"][0]["call"]["id"].clone();
        let ok = json!({ "type": "approval", "call_id": id, "decision": "approve" });
        let r = s
            .send("POST", &format!("/sessions/{sid}/input"), Some(ok))
            .await;
        assert!(r.status().is_success());
        d = s.wait_for(sid, |d| results(d).len() > before).await;
    }
    s.wait_for(sid, |d| status(d) == "idle").await;
    results(&d)[before].clone()
}

#[tokio::test]
async fn a_node_is_paired_revoked_and_removed() {
    let (s, tmp) = server("node-pair").await;
    let n = pair(&s, &tmp, "box", &[]).await;
    let view = wait_node(&s, &n.id, true).await;
    assert_eq!(view["os"], std::env::consts::OS);
    assert_eq!(view["declared_roots"][0], n.dir.display().to_string());
    let caps = view["capabilities"].as_array().unwrap();
    assert!(caps.contains(&json!("pty")) && caps.contains(&json!("stdio_proxy")));
    // No token leaves the server again.
    assert!(!view.to_string().contains("token"), "{view}");

    let root = n.dir.display().to_string();
    // The saved identity is enough to come back; the newer connection wins.
    let again = run_node(&n.config, &["--root", &root]);
    let ended = tokio::time::timeout(Duration::from_secs(10), n.task).await;
    assert!(
        ended
            .unwrap()
            .unwrap()
            .unwrap_err()
            .contains("another oort-node")
    );
    wait_node(&s, &n.id, true).await;

    let renamed = s
        .ok(
            "PATCH",
            &format!("/nodes/{}", n.id),
            Some(json!({ "name": "gpu" })),
        )
        .await;
    assert_eq!(renamed["name"], "gpu");

    let revoked = s.ok("POST", &format!("/nodes/{}/revoke", n.id), None).await;
    assert_eq!(
        (&revoked["paired"], &revoked["online"]),
        (&json!(false), &json!(false))
    );
    let ended = tokio::time::timeout(Duration::from_secs(10), again).await;
    assert!(ended.unwrap().unwrap().unwrap_err().contains("new token"));
    let refused = run_node(&n.config, &["--root", &root])
        .await
        .unwrap()
        .unwrap_err();
    assert!(refused.contains("revoked"), "{refused}");

    // Paired again it is the same node.
    let e = s
        .ok("POST", "/nodes/enroll", Some(json!({ "node_id": n.id })))
        .await;
    let token = e["token"].as_str().unwrap();
    let back = run_node(
        &n.config,
        &["--server", &s.origin, "--token", token, "--root", &root],
    );
    let view = wait_node(&s, &n.id, true).await;
    assert_eq!(view["name"], "gpu");
    // The token worked once.
    let other = tmp.join("other.json");
    let used = run_node(
        &other,
        &["--server", &s.origin, "--token", token, "--root", &root],
    )
    .await;
    assert!(used.unwrap().unwrap_err().contains("already used"));

    let project = s
        .ok(
            "POST",
            "/projects",
            Some(json!({ "name": "p", "roots": [{
                "alias": "gpu", "path": n.dir.display().to_string(), "remote_node_id": n.id
            }] })),
        )
        .await;
    let path = format!("/nodes/{}", n.id);
    assert!(failed(&s, "DELETE", &path, None, 409).await.contains("gpu"));
    s.ok(
        "DELETE",
        &format!("/projects/{}", project["id"].as_str().unwrap()),
        None,
    )
    .await;
    assert_eq!(s.send("DELETE", &path, None).await.status(), 204);
    let ended = tokio::time::timeout(Duration::from_secs(10), back).await;
    assert!(ended.unwrap().unwrap().is_err());
    s.stop().await;
}

#[tokio::test]
async fn a_session_works_on_a_node() {
    let (s, tmp) = server("node-session").await;
    let n = pair(&s, &tmp, "box", &[]).await;
    std::fs::create_dir_all(n.dir.join("src")).unwrap();
    std::fs::write(n.dir.join("src/main.rs"), "fn main() {}\n").unwrap();
    git(&n.dir, &["init", "-q", "-b", "main"]);
    git(&n.dir, &["add", "."]);
    git(&n.dir, &["commit", "-q", "-m", "first"]);

    // Only what the node declared can be browsed or used.
    let list = s.get(&format!("/fs/list?remote_node_id={}", n.id)).await;
    assert_eq!(list["current_path"], n.dir.display().to_string());
    assert!(list["parent_path"].is_null());
    assert_eq!(list["entries"][0]["name"], "src");
    let outside = json!({
        "provider_id": "mock", "builtin_groups": ["workspace"],
        "workspace_root": tmp.join("web").display().to_string(), "remote_node_id": n.id,
    });
    failed(&s, "POST", "/sessions", Some(outside), 403).await;
    let both = json!({
        "provider_id": "mock", "builtin_groups": ["workspace"], "workspace_root": "/x",
        "remote_node_id": n.id, "workspace_ssh_host_id": "h",
    });
    failed(&s, "POST", "/sessions", Some(both), 400).await;

    let sid = node_session(&s, &n).await;
    let detail = s.get(&format!("/sessions/{sid}")).await;
    assert_eq!(detail["lineage"]["remote_node_id"], n.id.as_str());

    // The model's tools act on the node.
    let args = json!({ "path": "note.txt", "content": "from afar\n" });
    tool(&s, &sid, "write_file", args).await;
    assert_eq!(
        std::fs::read_to_string(n.dir.join("note.txt")).unwrap(),
        "from afar\n"
    );
    let found = tool(&s, &sid, "grep_files", json!({ "pattern": "main" })).await;
    assert!(found.to_string().contains("src/main.rs"), "{found}");
    #[cfg(unix)]
    {
        let ran = tool(&s, &sid, "run_command", json!({ "command": "pwd; exit 3" })).await;
        let ran = ran.to_string();
        assert!(ran.contains(&n.dir.display().to_string()), "{ran}");
        assert!(ran.contains('3'), "{ran}");
    }

    // The workspace pane too.
    let changes = s.get(&format!("/sessions/{sid}/changes")).await;
    assert_eq!(changes["remote_node"], "box");
    assert_eq!(changes["branch"], "main");
    assert_eq!(changes["files"][0]["path"], "note.txt");
    let files = s.get(&format!("/sessions/{sid}/files?q=main")).await;
    assert_eq!(files[0]["path"], "src/main.rs");
    let base = format!("/sessions/{sid}/workspace");
    let tree = s.get(&format!("{base}/tree")).await;
    assert!(tree.to_string().contains("note.txt"), "{tree}");
    let stage = json!({ "paths": ["note.txt"] });
    s.ok("POST", &format!("{base}/git/stage"), Some(stage))
        .await;
    let commit = json!({ "message": "second" });
    s.ok("POST", &format!("{base}/git/commit"), Some(commit))
        .await;
    assert_eq!(git(&n.dir, &["log", "-1", "--format=%s"]).trim(), "second");

    let data: Vec<u8> = (0..3 * 1024 * 1024u32).map(|i| (i % 251) as u8).collect();
    let http = reqwest::Client::new();
    let up = http
        .post(format!("{}{base}/upload?path=big.bin", s.base))
        .body(data.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(up.status(), 200, "{}", up.text().await.unwrap());
    assert_eq!(std::fs::read(n.dir.join("big.bin")).unwrap(), data);
    let down = s
        .send("GET", &format!("{base}/download?path=big.bin"), None)
        .await;
    assert_eq!(down.bytes().await.unwrap(), data);

    // A session made by this one works in the same folder of the same node.
    let parent = json!({
        "provider_id": "mock", "approval_policy": "auto_all",
        "builtin_groups": ["workspace", "session_control"],
        "workspace_root": n.dir.display().to_string(), "remote_node_id": n.id,
    });
    let parent = s.create(parent).await;
    let made = tool(&s, &parent, "create_session", json!({ "title": "Kid" })).await;
    let made: Value = serde_json::from_str(made["content"].as_str().unwrap()).unwrap();
    let kid = made["session_id"].as_str().unwrap();
    let lineage = s.get(&format!("/sessions/{kid}")).await["lineage"].clone();
    assert_eq!(lineage["remote_node_id"], n.id.as_str());
    let read = tool(&s, kid, "read_file", json!({ "path": "note.txt" })).await;
    assert!(read.to_string().contains("from afar"), "{read}");

    // Offline: clean errors; back: the same session goes on.
    n.task.abort();
    wait_node(&s, &n.id, false).await;
    let lost = tool(&s, &sid, "read_file", json!({ "path": "note.txt" })).await;
    assert!(lost.to_string().contains("offline"), "{lost}");
    let task = run_node(&n.config, &["--root", &n.dir.display().to_string()]);
    wait_node(&s, &n.id, true).await;
    let read = tool(&s, &sid, "read_file", json!({ "path": "note.txt" })).await;
    assert!(read.to_string().contains("from afar"), "{read}");
    task.abort();
    s.stop().await;
}

#[cfg(unix)]
#[tokio::test]
async fn terminals_and_agents_run_on_a_node() {
    let (s, tmp) = server("node-pty").await;
    let n = pair(&s, &tmp, "box", &[]).await;
    let sid = node_session(&s, &n).await;
    let body = json!({ "session_id": sid, "cols": 90, "rows": 20 });
    let info = s.ok("POST", "/terminal/sessions", Some(body)).await;
    assert_eq!(
        (&info["kind"], &info["remote_node"]),
        (&json!("node"), &json!("box"))
    );
    let id = info["term_id"].as_str().unwrap();
    let term = s.manager.terminals().get(id).unwrap();
    term.write(b"stty size; echo at-$PWD\n").unwrap();
    let want = format!("at-{}", n.dir.display());
    let mut text = String::new();
    for _ in 0..200 {
        let buf = s.get(&format!("/terminal/sessions/{id}/buffer")).await;
        text = buf["text"].as_str().unwrap().replace(['\r', '\n'], "");
        if text.contains(&want) && text.contains("20 90") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(text.contains(&want) && text.contains("20 90"), "{text}");

    // An external agent, named by the node's name, with its tools bridged back to the server.
    let rec = s
        .ok(
            "POST",
            "/acp/agents",
            Some(json!({
                "name": "Remote",
                "transport": {
                    "type": "node", "remote_node_id": "box",
                    "command": agent::mock_bin().display().to_string(), "env": {},
                },
                "options": { "expose_oort_internal_mcp": true }
            })),
        )
        .await;
    assert_eq!(rec["transport"]["remote_node_id"], n.id.as_str());
    let agent_id = rec["id"].as_str().unwrap();
    let probe = s
        .ok("POST", &format!("/acp/agents/{agent_id}/test"), None)
        .await;
    assert_eq!(probe["ok"], true, "{probe}");
    let local = json!({
        "acp_agent_id": agent_id, "workspace_root": tmp.join("web").display().to_string(),
    });
    failed(&s, "POST", "/sessions", Some(local), 400).await;
    let chat = s
        .create(json!({
            "acp_agent_id": agent_id, "workspace_root": n.dir.display().to_string(),
            "remote_node_id": n.id, "message": "hello there",
        }))
        .await;
    let d = s
        .wait_for(&chat, |d| {
            status(d) == "idle" && !agent::assistant_text(d).is_empty()
        })
        .await;
    assert!(agent::assistant_text(&d).contains("hello"), "{d}");

    // A session its agent makes runs on the node too.
    let token = s.manager.acp().mint_bridge_token(BridgeGrant::from_options(
        chat.as_str(),
        None,
        0,
        ExternalSessionControl::Control,
        SessionControlTargetScope::All,
    ));
    let call = json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": "create_session", "arguments": { "title": "Kid" } },
    });
    let made: Value = reqwest::Client::new()
        .post(format!("{}/acp/mcp", s.base))
        .bearer_auth(token)
        .json(&call)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let text = made["result"]["content"][0]["text"].as_str().unwrap();
    let made: Value = serde_json::from_str(text).unwrap_or_else(|_| panic!("{text}"));
    let kid = made["session_id"].as_str().unwrap();
    let lineage = s.get(&format!("/sessions/{kid}")).await["lineage"].clone();
    assert_eq!(lineage["remote_node_id"], n.id.as_str());
    n.task.abort();
    s.stop().await;
}

#[tokio::test]
async fn a_read_only_node_changes_nothing() {
    let (s, tmp) = server("node-ro").await;
    let n = pair(&s, &tmp, "box", &["--read-only"]).await;
    std::fs::write(n.dir.join("a.txt"), "kept").unwrap();
    let sid = node_session(&s, &n).await;
    let args = json!({ "path": "a.txt", "content": "lost" });
    let r = tool(&s, &sid, "write_file", args).await;
    assert!(r.to_string().contains("read-only"), "{r}");
    let r = tool(&s, &sid, "run_command", json!({ "command": "rm a.txt" })).await;
    assert!(r.to_string().contains("read-only"), "{r}");
    let entry = format!("/sessions/{sid}/workspace/entry?path=a.txt");
    assert!(!s.send("DELETE", &entry, None).await.status().is_success());
    let body = json!({ "session_id": sid });
    let term = s.send("POST", "/terminal/sessions", Some(body)).await;
    assert!(!term.status().is_success());
    assert_eq!(
        std::fs::read_to_string(n.dir.join("a.txt")).unwrap(),
        "kept"
    );
    n.task.abort();
    s.stop().await;
}
