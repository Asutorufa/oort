//! Schedules (#53) and triggers (#280) whose sessions run on an external agent instead of a provider.

use std::sync::Arc;
use std::time::Duration;

use oort_storage::SqliteSessionStore;
use serde_json::json;

use super::*;

#[tokio::test]
async fn a_schedule_with_a_driver_runs_on_that_agent() {
    let ws = temp_dir("codex-schedule");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent_id = add_codex_agent(&s, "Codex nightly", false).await;
    let body = json!({ "name": "Nightly", "cron_expr": "0 3 * * *", "timezone": "UTC",
                       "prompt": "hello", "driver": agent_id, "provider_id": "mock",
                       "model": "ignored", "workspace_root": ws.display().to_string() });
    let sch = s.ok("POST", "/schedules", Some(body)).await;
    // The agent replaces the provider and model.
    assert_eq!(sch["driver"], agent_id.as_str());
    assert!(
        sch["provider_id"].is_null() && sch["model"].is_null(),
        "{sch}"
    );
    let sid = sch["id"].as_str().unwrap();
    s.ok("POST", &format!("/schedules/{sid}/run"), None).await;
    let mut session = None;
    for _ in 0..500 {
        let runs = s.get(&format!("/schedules/{sid}/runs")).await;
        if let Some(run) = runs.as_array().and_then(|r| r.first())
            && run["status"] != "running"
        {
            assert_eq!(run["status"], "ok", "{run}");
            session = run["session_id"].as_str().map(str::to_string);
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let d = s
        .get(&format!("/sessions/{}", session.expect("the run finished")))
        .await;
    assert!(d["acp"].is_object(), "an external agent's session: {d}");

    // An agent that does not exist is refused.
    let bad = json!({ "name": "Bad", "cron_expr": "0 3 * * *", "prompt": "x", "driver": "nope" });
    assert_eq!(s.send("POST", "/schedules", Some(bad)).await.status(), 404);
}

#[tokio::test]
async fn a_stored_event_reaches_the_agent_with_the_first_message() {
    let ws = temp_dir("codex-stored-event");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent_id = add_codex_agent(&s, "Codex triage", false).await;
    let body = json!({ "id": "inbox", "secret_ref": "s3cret", "prompt_template": "Triage it",
                       "entity_key_expr": "$.key", "session_mode": "new_session",
                       "project_routing": "auto", "driver": agent_id, "auto_run": false });
    s.ok("POST", "/triggers", Some(body)).await;
    let send = async |title: &str| {
        let r = reqwest::Client::new()
            .post(format!("{}/webhooks/inbox", s.base))
            .bearer_auth("s3cret")
            .json(&json!({ "key": "K-1", "title": title }))
            .send()
            .await
            .unwrap();
        let id = r.json::<Value>().await.unwrap()["delivery_id"].clone();
        for _ in 0..500 {
            let rows = s.get("/triggers/inbox/deliveries").await;
            if rows[0]["id"] == id && !rows[0]["finished_at"].is_null() {
                assert_eq!(rows[0]["run_status"], "created", "{rows}");
                return rows[0]["session_id"].as_str().unwrap().to_string();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("not stored");
    };
    let idle = |n: usize| move |d: &Value| status(d) == "idle" && raw_len(d) == n;

    let sid = send("first payload").await;
    let d = s.get(&format!("/sessions/{sid}")).await;
    assert!(idle(1)(&d) && d["acp"].is_object(), "{d}");
    s.steer(&sid, "go ahead").await;
    let d = s.wait_for(&sid, idle(3)).await;
    let answer = text_of(&d["raw"][2]);
    assert!(answer.contains("first payload"), "{answer}");
    assert!(answer.contains("go ahead"), "{answer}");

    // Also after an answer, while the session's loop waits for input.
    assert_eq!(send("second payload").await, sid);
    let d = s.get(&format!("/sessions/{sid}")).await;
    assert!(idle(4)(&d), "{d}");
    s.steer(&sid, "once more").await;
    let d = s.wait_for(&sid, idle(6)).await;
    let answer = text_of(&d["raw"][5]);
    assert!(answer.contains("second payload"), "{answer}");
    assert!(answer.contains("once more"), "{answer}");
}
