use super::*;
use crate::SqliteSessionStore;
use oort_agent::{NewSession, SessionStore, StoreError};

fn schedule() -> ScheduleInput {
    ScheduleInput {
        name: "Brief".into(),
        enabled: true,
        cron_expr: "30 8 * * 1-5".into(),
        timezone: "Asia/Tokyo".into(),
        prompt: "Summarize the news".into(),
        preset_id: None,
        provider_id: None,
        model: None,
        driver: None,
        project_id: Some("p1".into()),
        workspace_root: None,
        session_mode: "new_session".into(),
        target_session_id: None,
        tool_policy: "read_only".into(),
        max_turns: 10,
        max_budget_usd: Some(0.5),
        next_run_at: Some("2026-01-05T23:30:00.000Z".into()),
        notify_policy: "only_on_change".into(),
    }
}

fn trigger() -> TriggerInput {
    TriggerInput {
        name: "CI".into(),
        enabled: true,
        source: "generic".into(),
        plugin_id: None,
        plugin_trigger_id: None,
        kind: "webhook".into(),
        auth_kind: "bearer".into(),
        auth_header: None,
        auth_prefix: None,
        secret_ref: Some("env:CI_TOKEN".into()),
        filter_expr: None,
        entity_key_expr: None,
        dedup_key_expr: None,
        prompt_template: "Look into {{payload.title}}".into(),
        query: Some("a".into()),
        interval_secs: None,
        project_id: None,
        project_routing: "fixed".into(),
        routing_project_ids: None,
        routing_instructions: None,
        session_mode: "worktree".into(),
        reuse_session_for_entity: true,
        preset_id: None,
        driver: None,
        provider_id: None,
        model: None,
        tool_policy: "approval_rules".into(),
        max_turns: 50,
        max_budget_usd: None,
        max_concurrent: 2,
        cooldown_secs: 0,
        auto_run: true,
    }
}

async fn session(s: &SqliteSessionStore) -> String {
    let state = oort_agent::AgentState::with_tools(
        "sys",
        vec![],
        &oort_agent::FrozenToolset::freeze(&oort_agent::LocalToolExecutor::new()).unwrap(),
    );
    s.create_session(
        NewSession {
            id: None,
            title: "t".into(),
            title_source: Default::default(),
            provider: "mock".into(),
            model: "m".into(),
            config: serde_json::json!({}),
            approval_policy: Default::default(),
            lineage: Default::default(),
            reasoning_effort: Default::default(),
            enabled_server_tools: None,
            session_mode: Default::default(),
        },
        &state,
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn schedule_runs_set_the_schedule_status() {
    let s = SqliteSessionStore::in_memory().await.unwrap();
    let sch = s.create_schedule(&schedule()).await.unwrap();
    let run = s.begin_schedule_run(&sch.id, None).await.unwrap();
    assert_eq!(run.status, "running");
    let skipped = s
        .begin_schedule_run(&sch.id, Some("overlap"))
        .await
        .unwrap();
    assert_eq!(skipped.status, "skipped");
    s.finish_schedule_run(&run.id, "ok", Some(0.04), None)
        .await
        .unwrap();
    // A run ends once.
    assert!(
        s.finish_schedule_run(&run.id, "error", None, Some("late"))
            .await
            .is_err()
    );
    let sch = s.get_schedule(&sch.id).await.unwrap();
    assert_eq!(sch.last_status.as_deref(), Some("ok"));
    assert!(sch.last_run_at.is_some());

    s.begin_schedule_run(&sch.id, None).await.unwrap();
    assert_eq!(s.cancel_stale_schedule_runs().await.unwrap(), 1);
    let runs = s.list_schedule_runs(&sch.id, "", 10).await.unwrap();
    assert_eq!(runs.len(), 3);
    assert_eq!(runs[0].status, "cancelled");

    s.delete_schedule(&sch.id).await.unwrap();
    assert!(
        s.list_schedule_runs(&sch.id, "", 10)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn notify_policy_round_trips_defaults_and_is_checked() {
    let s = SqliteSessionStore::in_memory().await.unwrap();
    let sch = s.create_schedule(&schedule()).await.unwrap();
    assert_eq!(sch.notify_policy, "only_on_change");
    let mut input = schedule();
    input.notify_policy = "silent".into();
    let sch = s.update_schedule(&sch.id, &input).await.unwrap();
    assert_eq!(sch.notify_policy, "silent");
    // A schedule written before the column existed reads as `always`.
    sqlx::query(
        "INSERT INTO schedules (id, name, enabled, cron_expr, timezone, prompt, session_mode, \
         tool_policy, max_turns, created_at, updated_at) \
         VALUES ('old', 'Old', 1, '0 9 * * *', 'UTC', 'p', 'new_session', 'read_only', 10, 'x', 'x')",
    )
    .execute(s.pool())
    .await
    .unwrap();
    assert_eq!(s.get_schedule("old").await.unwrap().notify_policy, "always");
    input.notify_policy = "loud".into();
    assert!(s.create_schedule(&input).await.is_err());
}

#[tokio::test]
async fn one_delivery_per_dedup_key_unless_it_failed() {
    let s = SqliteSessionStore::in_memory().await.unwrap();
    s.create_trigger("ci", &trigger()).await.unwrap();
    assert!(matches!(
        s.create_trigger("ci", &trigger()).await,
        Err(StoreError::Conflict(_))
    ));
    let d = NewDelivery {
        trigger_id: "ci".into(),
        dedup_key: Some("run-1".into()),
        entity_key: Some("PR-1".into()),
        summary: None,
    };
    let first = s.claim_delivery(&d).await.unwrap();
    assert_eq!(first.status, "queued");
    for _ in 0..2 {
        assert_eq!(s.claim_delivery(&d).await.unwrap().status, "deduplicated");
    }
    s.set_delivery_status(&first.id, "error", None, Some("no such project"))
        .await
        .unwrap();
    let retry = s.claim_delivery(&d).await.unwrap();
    assert_eq!(retry.status, "queued");
    let no_key = NewDelivery {
        dedup_key: None,
        ..d.clone()
    };
    for _ in 0..2 {
        assert_eq!(s.claim_delivery(&no_key).await.unwrap().status, "queued");
    }

    assert_eq!(s.last_dispatch("ci", Some("PR-1")).await.unwrap(), None);
    s.set_delivery_status(&retry.id, "dispatched", Some("s1"), None)
        .await
        .unwrap();
    assert!(s.last_dispatch("ci", Some("PR-1")).await.unwrap().is_some());
    assert!(s.last_dispatch("ci", Some("PR-2")).await.unwrap().is_none());
    assert!(s.last_dispatch("ci", None).await.unwrap().is_some());

    assert_eq!(s.cancel_stale_deliveries().await.unwrap(), 3);
    let rows = s.list_deliveries("ci", 50).await.unwrap();
    let row = rows.iter().find(|r| r.id == retry.id).unwrap();
    assert_eq!(
        (row.status.as_str(), row.run_status.as_deref()),
        ("dispatched", Some("cancelled"))
    );
}

#[tokio::test]
async fn auto_run_round_trips_and_stored_events_survive_a_restart() {
    let s = SqliteSessionStore::in_memory().await.unwrap();
    // A trigger written before the column existed runs its events.
    sqlx::query(
        "INSERT INTO triggers (id, name, enabled, source, kind, auth_kind, prompt_template, \
         session_mode, tool_policy, max_turns, created_at, updated_at) \
         VALUES ('old', 'Old', 1, 'generic', 'webhook', 'bearer', 'p', 'worktree', \
         'approval_rules', 50, 'x', 'x')",
    )
    .execute(s.pool())
    .await
    .unwrap();
    assert!(s.get_trigger("old").await.unwrap().auto_run);
    let mut input = trigger();
    input.auto_run = false;
    assert!(!s.create_trigger("ci", &input).await.unwrap().auto_run);
    assert!(!s.get_trigger("ci").await.unwrap().auto_run);
    assert!(s.update_trigger("ci", &trigger()).await.unwrap().auto_run);
    assert!(!s.update_trigger("ci", &input).await.unwrap().auto_run);

    let d = NewDelivery {
        trigger_id: "ci".into(),
        ..Default::default()
    };
    let d = s.claim_delivery(&d).await.unwrap();
    s.set_delivery_status(&d.id, "dispatched", Some("s1"), None)
        .await
        .unwrap();
    s.finish_delivery(&d.id, "created", None).await.unwrap();
    assert_eq!(s.cancel_stale_deliveries().await.unwrap(), 0);
    let row = s.list_deliveries("ci", 1).await.unwrap().remove(0);
    assert_eq!(row.run_status.as_deref(), Some("created"));
    assert!(row.finished_at.is_some() && row.error_message.is_none());
}

#[tokio::test]
async fn a_changed_query_drops_the_poll_cursor() {
    let s = SqliteSessionStore::in_memory().await.unwrap();
    s.create_trigger("jira", &trigger()).await.unwrap();
    s.record_trigger_poll("jira", Some("c1"), None)
        .await
        .unwrap();
    s.record_trigger_poll("jira", None, Some("timeout"))
        .await
        .unwrap();
    let t = s.update_trigger("jira", &trigger()).await.unwrap();
    assert_eq!(t.cursor.as_deref(), Some("c1"));
    assert_eq!(t.last_error.as_deref(), Some("timeout"));
    let mut other = trigger();
    other.query = Some("b".into());
    let t = s.update_trigger("jira", &other).await.unwrap();
    assert_eq!(t.cursor, None);
}

#[tokio::test]
async fn sessions_turn_unread_when_a_run_ends() {
    let s = SqliteSessionStore::in_memory().await.unwrap();
    let id = session(&s).await;
    s.create_trigger("ci", &trigger()).await.unwrap();
    s.set_entity_session("ci", "PR-1", &id).await.unwrap();
    let start = AutomationStart {
        session_id: id.clone(),
        source: "schedule",
        source_id: "sch".into(),
        source_name: "Brief".into(),
        label: "08:30 JST".into(),
        run_id: "r1".into(),
        entity_key: None,
        tool_policy: "read_only".into(),
        max_turns: 10,
    };
    s.begin_session_automation(&start).await.unwrap();
    let a = s.session_automation(&id).await.unwrap().unwrap();
    assert!(!a.unread && a.status == "running");
    s.finish_session_automation(&id, "ok", 2, Some(0.04), None)
        .await
        .unwrap();
    s.set_session_write_back(&id, r#"{"target":"Jira"}"#)
        .await
        .unwrap();
    let a = s.session_automation(&id).await.unwrap().unwrap();
    assert!(a.unread && a.turns == 2);
    assert_eq!(
        serde_json::to_value(&a).unwrap()["write_back"]["target"],
        "Jira"
    );
    s.mark_session_read(&id).await.unwrap();
    assert!(!s.all_session_automation().await.unwrap()[&id].unread);

    s.begin_session_automation(&start).await.unwrap();
    assert_eq!(s.cancel_stale_session_automation().await.unwrap(), 1);
    assert!(!s.session_automation(&id).await.unwrap().unwrap().unread);

    // Deleting the session forgets its entity and its run.
    s.delete_session(&id).await.unwrap();
    assert_eq!(s.entity_session("ci", "PR-1").await.unwrap(), None);
    assert!(s.session_automation(&id).await.unwrap().is_none());
}
