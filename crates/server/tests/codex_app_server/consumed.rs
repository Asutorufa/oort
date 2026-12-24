//! What a completed turn took is not sent again, also when it left no answer (`/compact`).

use super::*;

async fn consumed(s: &Server, id: &str) -> Option<i64> {
    s.manager.acp_binding(id).await.acp_consumed_seq
}

/// Sends `text`, waits until the turn is over and returns its events.
async fn turn(s: &Server, id: &str, text: &str) -> Vec<Value> {
    let sse = reqwest::get(format!("{}/sessions/{id}/events", s.base))
        .await
        .unwrap();
    s.steer(id, text).await;
    let events = read_sse(sse, |evs| {
        evs.iter().any(|e| e["event"]["event"] == "completed")
    })
    .await;
    s.wait_for(id, |d| status(d) == "idle").await;
    events
}

fn compactions(events: &[Value]) -> usize {
    events
        .iter()
        .filter(|e| e["event"]["event"] == "compaction_started")
        .count()
}

async fn start_chat(s: &Server, agent_id: &str, ws: &std::path::Path) -> String {
    let id = s
        .create(json!({
            "acp_agent_id": agent_id,
            "message": "hello",
            "workspace_root": ws.display().to_string(),
            "approval_policy": "auto_all",
        }))
        .await;
    s.wait_for(&id, |d| {
        status(d) == "idle" && assistant_text(d) == "echo:hello"
    })
    .await;
    id
}

#[tokio::test]
async fn compact_runs_once_also_after_a_restart_and_in_a_fork() {
    let ws = temp_dir("codex-compact-once");
    let url = format!("sqlite://{}", ws.join("db/oort.db").display());
    let store = Arc::new(SqliteSessionStore::connect(&url).await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent_id = add_codex_agent(&s, "Codex Compact", false).await;
    let id = start_chat(&s, &agent_id, &ws).await;
    assert_eq!(consumed(&s, &id).await, Some(1));

    assert_eq!(compactions(&turn(&s, &id, "/compact").await), 1);
    assert_eq!(consumed(&s, &id).await, Some(2));
    let events = turn(&s, &id, "first").await;
    assert_eq!(compactions(&events), 0, "{events:?}");
    let d = s.get(&format!("/sessions/{id}")).await;
    assert_eq!(assistant_text(&d), "echo:helloecho:first");

    assert_eq!(compactions(&turn(&s, &id, "/compact").await), 1);

    // A fork has the same messages, taken by the same agent session.
    let fork = s
        .ok("POST", &format!("/sessions/{id}/fork"), Some(json!({})))
        .await;
    let fork_id = fork["id"].as_str().unwrap();
    assert_eq!(consumed(&s, fork_id).await, consumed(&s, &id).await);
    let events = turn(&s, fork_id, "forked").await;
    assert_eq!(compactions(&events), 0, "{events:?}");
    let d = s.get(&format!("/sessions/{fork_id}")).await;
    assert!(assistant_text(&d).ends_with("echo:forked"), "{d}");
    s.stop().await;

    let store = Arc::new(SqliteSessionStore::connect(&url).await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    // The database alone tells the next server what was taken: a retry has nothing to send, and
    // the next message goes out alone.
    let sse = reqwest::get(format!("{}/sessions/{id}/events", s.base))
        .await
        .unwrap();
    s.ok("POST", &format!("/sessions/{id}/retry"), None).await;
    let events = read_sse(sse, |evs| {
        evs.iter().any(|e| e["event"]["event"] == "completed")
    })
    .await;
    assert_eq!(compactions(&events), 0, "{events:?}");
    let d = s.wait_for(&id, |d| status(d) == "idle").await;
    assert_eq!(d["message_count"], 6, "{d}");
    let events = turn(&s, &id, "second").await;
    assert_eq!(compactions(&events), 0, "{events:?}");
    let d = s.get(&format!("/sessions/{id}")).await;
    assert_eq!(assistant_text(&d), "echo:helloecho:firstecho:second");
    s.stop().await;
}

/// A turn that failed or was interrupted took nothing for certain: its messages are sent again,
/// and the ones that come with a repeated `/compact` are still answered.
#[tokio::test]
async fn failed_and_interrupted_turns_take_nothing() {
    let ws = temp_dir("codex-compact-fails");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent_id = add_codex_agent(&s, "Codex Compact Fails", false).await;
    let failing = ws.join("compact-fails");
    let mut agent = s.get(&format!("/acp/agents/{agent_id}")).await;
    agent["transport"]["env"] =
        json!({ "OORT_CODEX_MOCK_FAIL_COMPACT": failing.display().to_string() });
    s.ok("PATCH", &format!("/acp/agents/{agent_id}"), Some(agent))
        .await;
    let id = start_chat(&s, &agent_id, &ws).await;

    std::fs::write(&failing, "").unwrap();
    s.steer(&id, "/compact").await;
    s.wait_for(&id, |d| !d["last_error"].is_null()).await;
    assert_eq!(consumed(&s, &id).await, Some(1));
    std::fs::remove_file(&failing).unwrap();
    let events = turn(&s, &id, "after the error").await;
    assert_eq!(compactions(&events), 1, "{events:?}");
    let d = s.get(&format!("/sessions/{id}")).await;
    assert_eq!(assistant_text(&d), "echo:helloecho:after the error");
    let taken = consumed(&s, &id).await;
    assert_eq!(taken, Some(4));

    let sse = reqwest::get(format!("{}/sessions/{id}/events", s.base))
        .await
        .unwrap();
    s.steer(&id, "slow").await;
    read_sse(sse, |evs| {
        evs.iter().any(|e| e.to_string().contains("working..."))
    })
    .await;
    s.send("POST", &format!("/sessions/{id}/cancel"), None)
        .await;
    s.wait_for(&id, |d| status(d) == "idle").await;
    assert_eq!(consumed(&s, &id).await, taken);
    s.stop().await;
}
