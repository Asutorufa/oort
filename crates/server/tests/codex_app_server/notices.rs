//! What Codex says beside its answers: notices, retries and requests it resolves by itself.

use super::*;

/// Codex's notices reach the chat (#183) and stay in it: warnings, a model reroute and a failed hook
/// as `notice` events that are stored, a retry as the waiting status; an approval Codex resolved by itself
/// (`serverRequest/resolved`) takes its card away.
#[tokio::test]
async fn notices_retries_and_resolved_requests_reach_the_chat() {
    let ws = temp_dir("codex-notices");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent_id = add_codex_agent(&s, "Codex Notices", false).await;
    let id = s
        .create(json!({
            "acp_agent_id": agent_id,
            "message": "hello",
            "workspace_root": ws.display().to_string(),
            "approval_policy": "always_ask",
        }))
        .await;
    let _ = s.wait_for(&id, |d| status(d) == "idle").await;
    let sse = reqwest::get(format!("{}/sessions/{id}/events", s.base))
        .await
        .unwrap();

    s.steer(&id, "notices").await;
    let d = s.wait_for(&id, |d| status(d) == "needs_approval").await;
    assert_eq!(d["pending_approvals"].as_array().unwrap().len(), 1, "{d}");
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("notices:done")
        })
        .await;
    assert!(d["pending_approvals"].as_array().unwrap().is_empty(), "{d}");

    let events = read_sse(sse, |evs| {
        evs.iter().any(|e| e["event"]["event"] == "completed")
    })
    .await;
    let told: Vec<Value> = events
        .iter()
        .filter(|e| e["event"]["event"] == "notice")
        .map(|e| {
            let mut notice = e["event"].clone();
            notice.as_object_mut().unwrap().remove("event");
            notice
        })
        .collect();
    let shown: Vec<(&str, &str)> = told
        .iter()
        .map(|n| (n["level"].as_str().unwrap(), n["message"].as_str().unwrap()))
        .collect();
    assert_eq!(
        shown,
        [
            ("warning", "Heads up from Codex"),
            (
                "info",
                "Codex switched from gpt-a to gpt-b (highRiskCyberActivity)"
            ),
            ("warning", "The `preToolUse` hook failed: exit status 1"),
        ],
        "{events:?}"
    );
    // They come after the message that was asked for, in the snapshot and the export alike.
    let asked = d["raw"]
        .as_array()
        .unwrap()
        .iter()
        .rfind(|m| m["role"] == "user")
        .unwrap();
    for n in &told {
        assert_eq!(
            (&n["kind"], &n["after_seq"]),
            (&json!("notice"), &asked["seq"])
        );
    }
    assert_eq!(d["notices"], json!(told));
    let export = s.get(&format!("/sessions/{id}/export")).await;
    assert_eq!(export["notices"], json!(told));
    // The history does not have them.
    assert!(!d["raw"].to_string().contains("Heads up"), "{d}");

    // A fork takes them along as its own.
    let fork = s
        .ok("POST", &format!("/sessions/{id}/fork"), Some(json!({})))
        .await;
    let copies = fork["notices"].as_array().unwrap();
    assert_eq!(copies.len(), 3, "{fork}");
    for (copy, n) in copies.iter().zip(&told) {
        assert_ne!(copy["id"], n["id"]);
        assert_eq!(
            (&copy["after_seq"], &copy["message"]),
            (&n["after_seq"], &n["message"])
        );
    }
    s.ok("DELETE", &format!("/sessions/{id}"), None).await;
    let fork = fork["id"].as_str().unwrap();
    let left = s.get(&format!("/sessions/{fork}")).await;
    assert_eq!(left["notices"].as_array().unwrap().len(), 3);

    let waiting: Vec<&Value> = events
        .iter()
        .filter(|e| e["event"]["event"] == "waiting")
        .map(|e| &e["event"]["info"])
        .collect();
    assert_eq!(waiting[0]["kind"], "retrying", "{waiting:?}");
    assert_eq!(waiting[0]["target"], "Reconnecting... 1/5", "{waiting:?}");
    s.stop().await;
}

/// A question Codex resolves by itself as its turn ends leaves no card behind, wherever the
/// resolution lands (in the turn, after its `prompt` returned, or in the drain).
#[tokio::test]
async fn a_request_resolved_as_the_turn_ends_leaves_no_card() {
    let ws = temp_dir("codex-late-resolve");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent_id = add_codex_agent(&s, "Codex Late Resolve", false).await;
    let id = s
        .create(json!({
            "acp_agent_id": agent_id,
            "message": "hello",
            "workspace_root": ws.display().to_string(),
            "approval_policy": "always_ask",
        }))
        .await;
    let _ = s.wait_for(&id, |d| status(d) == "idle").await;
    for _ in 0..5 {
        let before = assistant_text(&s.get(&format!("/sessions/{id}")).await)
            .matches("late_resolve:done")
            .count();
        s.steer(&id, "late_resolve").await;
        let d = wait_long(&s, &id, |d| {
            assistant_text(d).matches("late_resolve:done").count() > before
                && status(d) != "running"
        })
        .await;
        // Settled: nothing is left waiting for an answer.
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        let d2 = s.get(&format!("/sessions/{id}")).await;
        assert_eq!(status(&d2), "idle", "{d}\n{d2}");
        assert!(
            d2["pending_approvals"].as_array().unwrap().is_empty(),
            "{d2}"
        );
    }
    s.stop().await;
}
