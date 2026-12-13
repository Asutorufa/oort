//! `/new` from an IM chat (#98) on an external agent instead of a provider.

use std::sync::Arc;

use oort_storage::SqliteSessionStore;
use serde_json::json;

use super::*;

#[tokio::test]
async fn new_from_a_chat_starts_the_policys_agent() {
    let ws = temp_dir("codex-chat-new");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    oort_server::channels::start(&s.manager);
    let agent_id = add_codex_agent(&s, "Codex chat", false).await;
    let body = json!({
        "kind": "loopback", "name": "Loopback", "mode": "bidirectional",
        "chat_policy": { "allowed_senders": ["u1"], "group_policy": "open",
                         "default_approval": "ask_remote", "default_agent_id": agent_id,
                         "default_provider_id": "mock", "default_model": "ignored" },
    });
    let ch = s.ok("POST", "/channels", Some(body)).await;
    assert_eq!(ch["chat_policy"]["default_agent_id"], agent_id.as_str());
    let cid = ch["id"].as_str().unwrap();
    let msg = json!({ "type": "message", "sender_id": "u1", "chat_id": "room",
                      "text": "/new hello agent" });
    let out = s
        .ok("POST", &format!("/channels/{cid}/inbound"), Some(msg))
        .await;
    assert_eq!(out["accepted"], true, "{out}");
    let id = out["session_id"].as_str().unwrap();
    let d = s.wait_for(id, |d| status(d) == "idle").await;
    assert!(d["acp"].is_object(), "an external agent's session: {d}");
    assert_eq!(d["approval_policy"], "auto_readonly");
}
