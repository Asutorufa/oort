//! Handoff (#200) across protocols: Native → Codex in goal mode → back to Native.

use std::sync::Arc;

use oort_storage::SqliteSessionStore;
use serde_json::json;

use super::*;

#[tokio::test]
async fn a_native_task_runs_as_a_codex_goal_and_returns() {
    let tmp = temp_dir("codex-handoff");
    let ws = repo(&tmp);
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent = add_codex_agent(&s, "Codex", false).await;
    let a = s
        .create(json!({
            "provider_id": "mock",
            "builtin_groups": ["workspace"],
            "workspace_root": ws.display().to_string(),
            "message": "Ship the pool",
        }))
        .await;
    let before = s.wait_for(&a, |d| status(d) == "idle").await;

    let target = json!({
        "target_protocol": "codex_app_server",
        "target_agent_id": agent,
        "worktree_mode": "takeover",
        "mode": "fast",
    });
    let preview = s
        .ok(
            "POST",
            &format!("/sessions/{a}/handoff/preview"),
            Some(target.clone()),
        )
        .await;
    let mut body = target.clone();
    body["packet_text"] = preview["packet_markdown"].clone();
    body["start_goal"] = json!(true);
    body["approval_policy"] = json!("auto_all");
    // The protocol must be the agent's own.
    let mut wrong = body.clone();
    wrong["target_protocol"] = json!("acp");
    wrong["start_goal"] = json!(false);
    let r = s
        .send("POST", &format!("/sessions/{a}/handoff"), Some(wrong))
        .await;
    assert_eq!(r.status(), 400);

    let r = s
        .ok("POST", &format!("/sessions/{a}/handoff"), Some(body))
        .await;
    assert!(r.get("goal_error").is_none(), "{r}");
    let b = r["session"]["id"].as_str().unwrap().to_string();
    let d = wait_long(&s, &b, |d| {
        raw_len(d) >= 2 && d["acp"]["goal"]["objective"].is_string()
    })
    .await;
    assert!(
        d["acp"]["goal"]["objective"]
            .as_str()
            .unwrap()
            .starts_with("Ship the pool")
    );
    assert!(text_of(&d["raw"][0]).contains("target_backend=\"codex_app_server\""));
    assert_eq!(d["handoff"]["backend"], "codex_app_server");
    assert_eq!(d["handoff"]["parent"]["backend"], "native");
    assert_eq!(d["lineage"]["workspace_root"], ws.display().to_string());

    // The goal ends, then the result goes back and the process stops.
    s.ok(
        "POST",
        &format!("/sessions/{b}/acp/goal"),
        Some(json!({"action": "clear"})),
    )
    .await;
    wait_long(&s, &b, |d| status(d) == "idle").await;
    let preview = s
        .ok(
            "POST",
            &format!("/sessions/{b}/handoff/return/preview"),
            None,
        )
        .await;
    assert_eq!(preview["process_alive"], true);
    s.ok(
        "POST",
        &format!("/sessions/{b}/handoff/return"),
        Some(json!({
            "return_text": preview["return_markdown"],
            "delivery_mode": "send_now",
            "stop_child_process": true,
        })),
    )
    .await;
    let after = s
        .wait_for(&a, |d| {
            status(d) == "idle" && raw_len(d) == raw_len(&before) + 2
        })
        .await;
    assert!(text_of(&after["raw"][2]).contains("backend=\"codex_app_server\""));
    assert_eq!(after["system_prompt"], before["system_prompt"]);
    assert_eq!(after["tools"], before["tools"]);
    for i in 0..raw_len(&before) {
        assert_eq!(after["raw"][i]["content"], before["raw"][i]["content"]);
    }
    let d = s.get(&format!("/sessions/{b}")).await;
    assert_eq!(d["acp"]["connected"], false);
    assert_eq!(d["handoff"]["status"], "returned");
    s.stop().await;
}

/// Codex's own Plan mode is what Plan Mode (#201) switches for such a session.
#[tokio::test]
async fn plan_mode_is_codex_collaboration_mode() {
    let ws = temp_dir("codex-plan");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent = add_codex_agent(&s, "Codex", false).await;
    let id = s
        .create(json!({
            "acp_agent_id": agent,
            "message": "hello",
            "workspace_root": ws.display().to_string(),
        }))
        .await;
    s.wait_for(&id, |d| status(d) == "idle").await;
    for (mode, want) in [("plan", "plan"), ("act", "default")] {
        let d = s
            .ok(
                "PATCH",
                &format!("/sessions/{id}/mode"),
                Some(json!({ "mode": mode })),
            )
            .await;
        assert_eq!(d["session_mode"], mode);
        let options = d["acp"]["config_options"].as_array().unwrap();
        let option = options
            .iter()
            .find(|o| o["id"] == "collaboration_mode")
            .unwrap();
        assert_eq!(option["current_value"], want, "{option}");
    }
    s.stop().await;
}
