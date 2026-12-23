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

#[tokio::test]
async fn a_chat_chooses_its_agent_and_the_agents_model() {
    let ws = temp_dir("codex-chat-pick");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    oort_server::channels::start(&s.manager);
    let agent_id = add_codex_agent(&s, "Codex chat", false).await;
    add_codex_agent(&s, "Other", false).await;
    let preset = json!({ "name": "Writer", "provider_id": "mock", "model": "mock" });
    s.ok("POST", "/presets", Some(preset)).await;
    let body = json!({ "kind": "loopback", "name": "Loopback", "mode": "bidirectional",
        "chat_policy": { "allowed_senders": ["u1"] } });
    let ch = s.ok("POST", "/channels", Some(body)).await;
    let path = format!("/channels/{}/inbound", ch["id"].as_str().unwrap());
    let send = async |text: &str| {
        let msg = json!({ "type": "message", "sender_id": "u1", "chat_id": "c",
            "is_direct": true, "text": text });
        s.ok("POST", &path, Some(msg)).await
    };
    let ask = async |text: &str| {
        let out = send(text).await;
        out["replies"][0].as_str().unwrap_or_default().to_string()
    };

    let list = ask("/agent").await;
    assert!(list.contains("use no external agent"), "{list}");
    let line = list.lines().find(|l| l.contains("Codex chat")).unwrap();
    // A preset and an agent take each other's place.
    ask("/preset writer").await;
    assert!(ask("/agent").await.contains("use the preset Writer"));
    let n = line.split_once('.').unwrap().0;
    let out = ask(&format!("/agent {n}")).await;
    assert!(
        out.starts_with("New sessions here use Codex chat."),
        "{out}"
    );
    assert!(ask("/agent").await.contains("Codex chat ← current"));
    let presets = ask("/preset").await;
    assert!(presets.contains("external agent Codex chat"), "{presets}");
    assert!(!presets.contains("← current"), "{presets}");
    assert!(ask("/preset default").await.contains("/agent default"));

    let out = send("/new hello agent").await;
    let id = out["session_id"].as_str().unwrap();
    let d = s.wait_for(id, |d| status(d) == "idle").await;
    assert_eq!(d["acp"]["agent_id"], agent_id.as_str(), "{d}");

    // Its models are the agent's.
    let list = ask("/model").await;
    assert!(list.contains("(Codex chat)\n1. "), "{list}");
    let other = list
        .lines()
        .find(|l| l.as_bytes()[0].is_ascii_digit() && !l.contains("← current"))
        .unwrap_or_else(|| panic!("one model only: {list}"));
    let (n, name) = other.split_once(". ").unwrap();
    assert_eq!(
        ask(&format!("/model {n}")).await,
        format!("Model set to {name}.")
    );
    let now = ask("/model").await;
    assert!(now.contains(&format!("{name} ← current")), "{now}");
    assert!(ask("/model no-such").await.contains("Nothing is called"));

    assert!(ask("/agent default").await.contains("use the default"));
    assert!(ask("/agent").await.contains("use no external agent"));
}
