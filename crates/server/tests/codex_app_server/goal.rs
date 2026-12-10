//! Goals Codex pursues by itself (#183, #185).

use std::sync::Arc;

use oort_storage::SqliteSessionStore;
use serde_json::{Value, json};

use super::*;

#[tokio::test]
async fn native_goal_control_lifecycle_and_acp_view() {
    let ws = temp_dir("codex-goal");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent_id = add_codex_agent(&s, "Codex Goal", false).await;

    let id = s
        .create(json!({
            "acp_agent_id": agent_id,
            "message": "hello",
            "workspace_root": ws.display().to_string(),
            "approval_policy": "auto_all",
        }))
        .await;
    let _ = s.wait_for(&id, |d| status(d) == "idle").await;

    // Set goal
    let d = s
        .ok(
            "POST",
            &format!("/sessions/{id}/acp/goal"),
            Some(json!({ "action": "set", "objective": "Ship Phase 3" })),
        )
        .await;
    assert_eq!(d["acp"]["goal"]["objective"], "Ship Phase 3");
    assert_eq!(d["acp"]["goal"]["status"], "active");
    assert_eq!(d["acp"]["goal_capability"]["version"], 1);

    // Pause goal
    let d = s
        .ok(
            "POST",
            &format!("/sessions/{id}/acp/goal"),
            Some(json!({ "action": "pause" })),
        )
        .await;
    assert_eq!(d["acp"]["goal"]["status"], "paused");

    // Resume goal
    let d = s
        .ok(
            "POST",
            &format!("/sessions/{id}/acp/goal"),
            Some(json!({ "action": "resume" })),
        )
        .await;
    assert_eq!(d["acp"]["goal"]["status"], "active");

    // Clear goal
    let d = s
        .ok(
            "POST",
            &format!("/sessions/{id}/acp/goal"),
            Some(json!({ "action": "clear" })),
        )
        .await;
    assert!(d["acp"].get("goal").is_none() || d["acp"]["goal"].is_null());
}

/// A goal Codex pursues over several turns of its own (#183) is one running turn in Oort: no
/// "completed" in between (the session never goes idle, so nothing notifies), not even across a
/// pause longer than the quiet heuristic, and each turn's text stays a message of its own.
#[tokio::test]
async fn a_multi_turn_goal_stays_running_until_the_goal_ends() {
    let ws = temp_dir("codex-goal-run");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent_id = add_codex_agent(&s, "Codex Goal Run", false).await;
    let id = s
        .create(json!({
            "acp_agent_id": agent_id,
            "message": "goal_run",
            "workspace_root": ws.display().to_string(),
            "approval_policy": "auto_all",
        }))
        .await;

    let mut ran = false;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let d = loop {
        let d = s.get(&format!("/sessions/{id}")).await;
        let text = assistant_text(&d);
        match status(&d) {
            "running" => ran = true,
            "idle" if ran => {
                assert!(
                    text.contains("Goal step 2."),
                    "idle before the goal ended: {text}"
                );
                break d;
            }
            _ => {}
        }
        assert!(
            std::time::Instant::now() < deadline,
            "goal never finished: {d}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    };
    let texts: Vec<String> = d["raw"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "assistant")
        .flat_map(|m| m["content"].as_array().unwrap().clone())
        .filter_map(|p| p["text"].as_str().map(str::to_string))
        .collect();
    assert_eq!(
        texts,
        ["echo:goal_run", "Goal step 1.", "Goal step 2."],
        "{d}"
    );
    s.stop().await;
}

/// Resuming a paused goal with `/goal resume` (#185): Codex starts the goal's turn at once, before
/// its goal update and its answer. The Oort turn stays in that turn — no "completed" right after
/// "Goal resumed.", none across a pause longer than the quiet heuristic — until it ends, and
/// Codex's `"complete"` goal status reads as completed.
#[tokio::test]
async fn a_resumed_goal_stays_running_through_its_turn() {
    let ws = temp_dir("codex-goal-resume");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent_id = add_codex_agent(&s, "Codex Goal Resume", false).await;
    let id = s
        .create(json!({
            "acp_agent_id": agent_id,
            "message": "hello",
            "workspace_root": ws.display().to_string(),
            "approval_policy": "auto_all",
        }))
        .await;
    s.wait_for(&id, |d| status(d) == "idle").await;
    for body in [
        json!({ "action": "set", "objective": "resume_run" }),
        json!({ "action": "pause" }),
    ] {
        s.ok("POST", &format!("/sessions/{id}/acp/goal"), Some(body))
            .await;
    }

    let events = reqwest::get(format!("{}/sessions/{id}/events", s.base))
        .await
        .unwrap();
    s.steer(&id, "/goal resume").await;
    // The first "completed" (what notifies the user) comes only once the goal's turn ended.
    let is_completed = |e: &Value| e.to_string().contains(r#""event":"completed""#);
    let ev = read_sse(events, |ev| ev.iter().any(is_completed)).await;
    let completed = ev
        .iter()
        .position(is_completed)
        .unwrap_or_else(|| panic!("no completed event: {ev:?}"));
    let said = ev[..completed]
        .iter()
        .any(|e| e.to_string().contains("Goal step 1."));
    assert!(
        said,
        "completed before the resumed goal's turn ended: {ev:?}"
    );
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("Goal step 1.")
        })
        .await;
    assert!(assistant_text(&d).contains("Goal resumed."), "{d}");
    // The goal's status arrives with (or just after) the end of its turn.
    let d = s
        .wait_for(&id, |d| d["acp"]["goal"]["status"] == "completed")
        .await;
    assert_eq!(status(&d), "idle", "{d}");
    s.stop().await;
}
