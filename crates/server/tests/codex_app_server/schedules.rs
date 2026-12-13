//! Schedules (#53) whose sessions run on an external agent instead of a provider.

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
