//! Attached files that are not sent to the agent (#270).

use serde_json::{Value, json};

use super::*;

/// An archive is described to the agent, never embedded, and Oort's MCP server copies it into
/// the workspace of its own session only (#270).
#[tokio::test]
async fn archives_reach_the_workspace_through_the_bridge() {
    let ws = temp_dir("acp-archive");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store.clone(), &ws, vec![]).await;
    let bridged = add_agent(&s, json!({})).await;
    let plain = add_agent_with(&s, json!({}), json!({})).await;
    // Valid UTF-8, but the signature and the NULs make it an archive.
    let content = "PK\u{3}\u{4}\0\0archive";

    let file = upload_text(&s, "trace.zip", content).await;
    let (_, d) = ask(&s, &plain, &ws, "list blocks", vec![file]).await;
    let text = assistant_text(&d);
    assert!(text.contains("[blocks: text,text]"), "{text}");
    assert!(!text.contains("save_attachment"), "{text}");

    let file = upload_text(&s, "trace.zip", content).await;
    let (id, d) = ask(&s, &bridged, &ws, "list blocks", vec![file.clone()]).await;
    let text = assistant_text(&d);
    assert!(text.contains(&format!("attachment_id={file}")), "{text}");
    assert!(
        text.contains("save_attachment tool of the `oort`"),
        "{text}"
    );
    assert_eq!(d["can_open_files"], true);

    let call =
        async |session: &str, path: &str| -> Value {
            let token = s.manager.acp().bridge_token(session);
            reqwest::Client::new()
            .post(format!("{}/acp/mcp/{token}", s.base))
            .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
                "name": "save_attachment", "arguments": { "attachment_id": file, "path": path }
            }}))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap()
        };
    let saved = call(&id, "in/trace.zip").await;
    assert_eq!(saved["result"]["isError"], false, "{saved}");
    assert_eq!(
        std::fs::read(ws.join("in/trace.zip")).unwrap(),
        content.as_bytes()
    );
    let (other, _) = ask(&s, &bridged, &ws, "hello", vec![]).await;
    let refused = call(&other, "stolen.zip").await;
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    assert!(!ws.join("stolen.zip").exists());
    // A session that is not there has no workspace, so no such tool.
    assert!(call("no-session", "x.zip").await["error"].is_object());
    s.stop().await;
}
