//! Private chats (#278): nothing of them reaches the database on disk, and they expire.

use oort_server::PrivateLimits;
use serde_json::{Value, json};

use super::*;

/// Every table that could hold a conversation.
const TABLES: [&str; 15] = [
    "sessions",
    "messages",
    "compactions",
    "llm_calls",
    "messages_fts",
    "tool_output_blobs",
    "approval_feedback",
    "plugin_hook_runs",
    "notifications",
    "session_notices",
    "attachments",
    "recent_workspaces",
    "memories",
    "library_items",
    "session_canvas_index",
];

const NEVER: PrivateLimits = PrivateLimits {
    detached: Duration::from_secs(3600),
    inactive: Duration::from_secs(3600),
};

async fn start() -> (Arc<SqliteSessionStore>, Server) {
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store.clone(), &workspace()).await;
    (store, s)
}

async fn assert_disk_is_empty(store: &SqliteSessionStore) {
    for table in TABLES {
        let n: i64 = sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table}"))
            .fetch_one(store.pool())
            .await
            .unwrap();
        assert_eq!(n, 0, "{table} has rows");
    }
}

fn private(more: Value) -> Value {
    let mut body = json!({ "provider_id": "mock", "widgets": false, "ephemeral": true });
    body.as_object_mut()
        .unwrap()
        .extend(more.as_object().unwrap().clone());
    body
}

impl Server {
    async fn turns(&self, id: &str, messages: usize) -> Value {
        self.wait_for(id, |d| {
            status(d) == "idle" && d["raw"].as_array().unwrap().len() >= messages
        })
        .await
    }

    async fn code(&self, method: &str, path: &str, body: Option<Value>) -> StatusCode {
        self.send(method, path, body).await.status()
    }
}

#[tokio::test]
async fn a_private_chat_leaves_only_usage() {
    let (store, s) = start().await;
    let id = s
        .create_with(private(json!({
            "message": "@current_time {}\n@spawn_subagent {\"task\": \"look around\"}",
            "builtin_groups": ["memory", "utilities", "subagent", "workspace", "session_control", "self_config"],
            "workspace_root": workspace(),
            "approval_policy": "auto_all",
        })))
        .await;
    assert!(id.starts_with("private_"), "{id}");
    let d = s.turns(&id, 4).await;
    assert_eq!(d["ephemeral"], true);
    assert_eq!(d["title"], "");

    // Memory can be read only; nothing that outlives the chat can be made from it.
    let tools: Vec<&str> = d["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(tools.contains(&"memory_search"), "{tools:?}");
    assert!(tools.contains(&"spawn_subagent"), "{tools:?}");
    for gone in ["memory_save", "send_message_to_session", "create_session"] {
        assert!(!tools.contains(&gone), "{gone} in {tools:?}");
    }
    let prompt = d["system_prompt"].as_str().unwrap();
    assert!(prompt.contains("memory_search") && !prompt.contains("memory_save"));

    // Its subagent is private as well.
    let children = s.get(&format!("/sessions/{id}/children")).await;
    let child = children[0]["id"].as_str().unwrap().to_string();
    assert!(child.starts_with("private_"), "{child}");

    // It is in no list and no search.
    assert_eq!(s.get("/sessions").await, json!([]));
    assert_eq!(s.get("/sessions/search?q=around").await, json!([]));
    assert_disk_is_empty(&store).await;

    // Usage is counted without saying whose it was.
    let report = s.get("/analytics/usage?range=7d&tz_offset_minutes=0").await;
    let used = &report["private_usage"];
    assert!(used["calls"].as_u64().unwrap() >= 3, "{used}");
    assert!(used["tool_calls"].as_u64().unwrap() >= 2, "{used}");
    assert_eq!(used["total_tokens"], report["summary"]["total_tokens"]);
    let (rows, private, named, sub): (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT COUNT(*), SUM(is_private), COUNT(session_id) + COUNT(session_title_snapshot), \
         SUM(is_subagent) FROM usage_ledger",
    )
    .fetch_one(store.pool())
    .await
    .unwrap();
    assert_eq!((private, named), (rows, 0));
    assert!(sub > 0 && sub < rows, "{sub} of {rows}");
    let named: i64 = sqlx::query_scalar("SELECT COUNT(session_id) FROM tool_usage_ledger")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(named, 0);

    // Erasing it takes the subagent along; the usage stays.
    assert_eq!(
        s.code("DELETE", &format!("/sessions/{id}"), None).await,
        StatusCode::NO_CONTENT
    );
    for gone in [&id, &child] {
        assert_eq!(
            s.code("GET", &format!("/sessions/{gone}"), None).await,
            StatusCode::NOT_FOUND
        );
    }
    let after = s.get("/analytics/usage?range=7d&tz_offset_minutes=0").await;
    assert_eq!(&after["private_usage"], used);
    s.stop().await;
}

#[tokio::test]
async fn private_chats_expire_with_all_their_branches() {
    let (store, s) = start().await;
    let id = s.create_with(private(json!({ "message": "first" }))).await;
    s.turns(&id, 2).await;
    let edited = s
        .ok(
            "POST",
            &format!("/sessions/{id}/messages/0/edit"),
            Some(json!({ "content": "second" })),
        )
        .await;
    let branch = edited["id"].as_str().unwrap().to_string();
    assert!(branch.starts_with("private_") && branch != id, "{edited}");
    s.turns(&branch, 2).await;
    assert_disk_is_empty(&store).await;

    // Without a page, but not for long enough.
    assert_eq!(s.manager.reap_private(NEVER).await, 0);
    let now = PrivateLimits {
        detached: Duration::ZERO,
        ..NEVER
    };
    // An open page keeps the whole conversation.
    let page = s
        .send("GET", &format!("/sessions/{branch}/events"), None)
        .await;
    assert_eq!(page.status(), StatusCode::OK);
    assert_eq!(s.manager.reap_private(now).await, 0);
    s.get(&format!("/sessions/{id}")).await;

    // But not one nobody uses any more: the page is told.
    let idle = PrivateLimits {
        inactive: Duration::ZERO,
        ..NEVER
    };
    assert_eq!(s.manager.reap_private(idle).await, 1);
    let mut stream = page.bytes_stream();
    let mut seen = String::new();
    while !seen.contains("deleted") {
        let chunk = tokio::time::timeout(Duration::from_secs(5), stream.next())
            .await
            .expect("no `deleted` event")
            .expect("stream ended early")
            .unwrap();
        seen.push_str(&String::from_utf8_lossy(&chunk));
    }
    for gone in [&id, &branch] {
        for path in ["", "/events"] {
            assert_eq!(
                s.code("GET", &format!("/sessions/{gone}{path}"), None)
                    .await,
                StatusCode::NOT_FOUND
            );
        }
    }

    // A page that closed: erased even while the model still writes.
    let id = s
        .create_with(private(json!({ "message": "slow slow story" })))
        .await;
    assert_eq!(s.manager.reap_private(now).await, 1);
    assert_eq!(
        s.code("GET", &format!("/sessions/{id}"), None).await,
        StatusCode::NOT_FOUND
    );
    s.stop().await;
}

#[tokio::test]
async fn private_chats_refuse_what_would_outlive_them() {
    let (store, s) = start().await;
    for more in [
        json!({ "acp_agent_id": "some-agent" }),
        json!({ "isolation": "worktree" }),
    ] {
        assert_eq!(
            s.code("POST", "/sessions", Some(private(more.clone())))
                .await,
            StatusCode::BAD_REQUEST,
            "{more}"
        );
    }
    let id = s.create_with(private(json!({ "message": "hello" }))).await;
    s.turns(&id, 2).await;
    let at = format!("/sessions/{id}");
    for (method, path, body) in [
        ("POST", format!("{at}/fork"), json!({})),
        ("PATCH", at.clone(), json!({ "title": "named" })),
        ("PATCH", at.clone(), json!({ "pinned": true })),
        ("PATCH", at.clone(), json!({ "archived": true })),
    ] {
        assert_eq!(
            s.code(method, &path, Some(body.clone())).await,
            StatusCode::CONFLICT,
            "{method} {path} {body}"
        );
    }

    // An ordinary chat cannot quote it.
    let other = s.create("hi").await;
    s.turns(&other, 2).await;
    let quoted = s
        .post(
            &format!("/sessions/{other}/input"),
            json!({ "type": "steer", "text": "see", "mentioned_files": [format!("session:{id}")] }),
        )
        .await;
    assert!(quoted.status().is_client_error(), "{}", quoted.status());
    s.ok("DELETE", &format!("/sessions/{other}"), None).await;
    assert_disk_is_empty(&store).await;
    s.stop().await;
}

#[tokio::test]
async fn private_files_go_with_the_chat() {
    let dir = workspace().join("private-files");
    let _ = std::fs::remove_dir_all(&dir);
    let store = Arc::new(
        SqliteSessionStore::in_memory()
            .await
            .unwrap()
            .with_attachments_dir(dir.join("files")),
    );
    let s = Server::start(store.clone(), &workspace()).await;
    let form = reqwest::multipart::Form::new().part(
        "file",
        reqwest::multipart::Part::bytes(b"top secret".to_vec()).file_name("a.txt"),
    );
    let up: Value = reqwest::Client::new()
        .post(format!("{}/attachments?ephemeral=true", s.base))
        .multipart(form)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let file = up["attachments"][0]["id"].as_str().unwrap().to_string();
    assert!(file.starts_with("att_private_"), "{file}");
    let id = s
        .create_with(private(
            json!({ "message": "look", "attachment_ids": [file] }),
        ))
        .await;
    s.turns(&id, 2).await;
    let r = s.send("GET", &format!("/attachments/{file}"), None).await;
    assert_eq!(r.headers()["cache-control"], "no-store");
    assert_eq!(r.text().await.unwrap(), "top secret");
    assert_disk_is_empty(&store).await;

    // An ordinary chat cannot take it.
    let taken = s
        .post(
            "/sessions",
            json!({ "provider_id": "mock", "message": "look", "attachment_ids": [file] }),
        )
        .await;
    assert!(taken.status().is_client_error());

    s.ok("DELETE", &format!("/sessions/{id}"), None).await;
    assert_eq!(
        s.code("GET", &format!("/attachments/{file}"), None).await,
        StatusCode::NOT_FOUND
    );
    let private_dir = s.manager.registry().private.files_dir().to_path_buf();
    assert!(private_dir.exists());
    s.stop().await;
    assert!(!private_dir.exists(), "{private_dir:?} is still there");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn an_external_agent_in_a_private_chat_saves_nothing_to_the_library() {
    use oort_server::external_agent::BridgeGrant;
    use oort_storage::acp::{ExternalSessionControl, SessionControlTargetScope};

    let (store, s) = start().await;
    let id = s.create_with(private(json!({}))).await;
    let token = s.manager.acp().mint_bridge_token(BridgeGrant::from_options(
        id,
        None,
        0,
        ExternalSessionControl::Off,
        SessionControlTargetScope::SameProject,
    ));
    let call = async |name: &str, arguments: Value| -> Value {
        reqwest::Client::new()
            .post(format!("{}/acp/mcp", s.base))
            .bearer_auth(&token)
            .json(&json!({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": name, "arguments": arguments }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap()
    };
    let canvas = json!({ "id": "c", "title": "Secret", "kind": "markdown", "content": "# Hi" });
    let shown = call("render_canvas", canvas).await;
    assert_eq!(shown["result"]["isError"], false, "{shown}");
    let saved = call(
        "save_library_item",
        json!({ "title": "Secret", "content": "x" }),
    )
    .await;
    assert_ne!(saved["result"]["isError"], false, "{saved}");
    assert_disk_is_empty(&store).await;
    s.stop().await;
}
