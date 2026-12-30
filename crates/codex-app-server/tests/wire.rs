use std::time::Duration;

use oort_codex_app_server::protocol::{
    CodexNotification, CodexServerRequest, ModelListParams, ThreadForkParams, ThreadGoalSetParams,
    ThreadStartParams, TurnInterruptParams, TurnStartParams, TurnSteerParams, UserInput,
};
use oort_codex_app_server::{CodexEvent, ProcessSpec, connect};
use serde_json::json;

fn mock_spec() -> ProcessSpec {
    ProcessSpec {
        command: env!("CARGO_BIN_EXE_oort-codex-app-server-mock").into(),
        args: vec![],
        inherit_env: true,
        ..Default::default()
    }
}

#[tokio::test]
async fn handshake_models_overload_retry_and_unknown_events() {
    let mut conn = connect(&mock_spec().into(), Duration::from_secs(5))
        .await
        .expect("connect");
    assert_eq!(
        conn.init.user_agent.as_deref(),
        Some("codex-app-server-mock/0.1.0")
    );

    let models = conn
        .client
        .list_models(ModelListParams::default())
        .await
        .expect("list_models");
    assert_eq!(models.data.len(), 2);
    assert_eq!(models.data[0].effective_id(), "gpt-5.3-codex");

    let started = conn
        .client
        .thread_start(ThreadStartParams {
            cwd: Some("/tmp".into()),
            ..Default::default()
        })
        .await
        .expect("thread_start");
    let tid = started.thread.id;

    // Trigger `-32001` overload on first attempt + unknown notification + unknown item.
    conn.client
        .turn_start(TurnStartParams {
            thread_id: tid.clone(),
            input: vec![UserInput::Text {
                text: "overload unknown_notif".into(),
            }],
            cwd: None,
            approval_policy: None,
            sandbox_policy: None,
            model: None,
            effort: None,
            summary: None,
            collaboration_mode: None,
            output_schema: None,
        })
        .await
        .expect("turn_start should recover from -32001");

    let mut saw_unknown_notif = false;
    let mut saw_unknown_item = false;
    let mut saw_text = String::new();
    let mut completed = false;
    while let Ok(Some(ev)) = tokio::time::timeout(Duration::from_secs(3), conn.events.recv()).await
    {
        if let CodexEvent::Notification(n) = ev {
            match n {
                CodexNotification::Unknown { method, .. }
                    if method == "future/experimentalProgress" =>
                {
                    saw_unknown_notif = true;
                }
                CodexNotification::ItemStarted {
                    item: oort_codex_app_server::protocol::ThreadItem::Unknown(_),
                    ..
                } => {
                    saw_unknown_item = true;
                }
                CodexNotification::AgentMessageDelta { delta, .. } => saw_text.push_str(&delta),
                CodexNotification::TurnCompleted { turn, .. } => {
                    assert_eq!(turn.status, "completed");
                    completed = true;
                    break;
                }
                _ => {}
            }
        }
    }
    assert!(saw_unknown_notif);
    assert!(saw_unknown_item);
    assert!(completed);
    assert!(saw_text.contains("overload"));

    conn.client.shutdown().await;
}

#[tokio::test]
async fn goal_lifecycle_approvals_steer_interrupt_and_fork() {
    let mut conn = connect(&mock_spec().into(), Duration::from_secs(5))
        .await
        .expect("connect");
    let tid = conn
        .client
        .thread_start(ThreadStartParams::default())
        .await
        .expect("thread_start")
        .thread
        .id;

    // Native Goal lifecycle: set -> pause -> clear
    let g1 = conn
        .client
        .thread_goal_set(ThreadGoalSetParams {
            thread_id: tid.clone(),
            objective: Some("Ship Codex driver".into()),
            status: Some("active".into()),
            token_budget: Some(50_000),
        })
        .await
        .expect("goal set")
        .goal
        .expect("goal returned");
    assert_eq!(g1.objective, "Ship Codex driver");
    assert_eq!(g1.status, "active");

    let g2 = conn
        .client
        .thread_goal_set(ThreadGoalSetParams {
            thread_id: tid.clone(),
            objective: None,
            status: Some("paused".into()),
            token_budget: None,
        })
        .await
        .expect("goal pause")
        .goal
        .expect("goal returned");
    assert_eq!(g2.objective, "Ship Codex driver");
    assert_eq!(g2.status, "paused");

    conn.client
        .thread_goal_clear(&tid)
        .await
        .expect("goal clear");
    let g3 = conn
        .client
        .thread_goal_get(&tid)
        .await
        .expect("goal get")
        .goal;
    assert!(g3.is_none());

    // Approval request round-trip
    conn.client
        .turn_start(TurnStartParams {
            thread_id: tid.clone(),
            input: vec![UserInput::Text { text: "cmd".into() }],
            cwd: None,
            approval_policy: None,
            sandbox_policy: None,
            model: None,
            effort: None,
            summary: None,
            collaboration_mode: None,
            output_schema: None,
        })
        .await
        .expect("cmd turn");
    let mut approved = false;
    let mut text = String::new();
    while let Ok(Some(ev)) = tokio::time::timeout(Duration::from_secs(3), conn.events.recv()).await
    {
        match ev {
            CodexEvent::ServerRequest(h) => {
                if matches!(
                    h.request,
                    CodexServerRequest::CommandExecutionApproval { .. }
                ) {
                    approved = true;
                    h.respond(json!({ "decision": "accept" }));
                }
            }
            CodexEvent::Notification(CodexNotification::AgentMessageDelta { delta, .. }) => {
                text.push_str(&delta);
            }
            CodexEvent::Notification(CodexNotification::TurnCompleted { .. }) => break,
            _ => {}
        }
    }
    assert!(approved);
    assert_eq!(text, "cmd:accept");

    // Mid-turn steer
    let turn = conn
        .client
        .turn_start(TurnStartParams {
            thread_id: tid.clone(),
            input: vec![UserInput::Text {
                text: "slow".into(),
            }],
            cwd: None,
            approval_policy: None,
            sandbox_policy: None,
            model: None,
            effort: None,
            summary: None,
            collaboration_mode: None,
            output_schema: None,
        })
        .await
        .expect("slow turn")
        .turn;
    conn.client
        .turn_steer(TurnSteerParams {
            thread_id: tid.clone(),
            input: vec![UserInput::Text {
                text: "change course".into(),
            }],
            expected_turn_id: turn.id.clone(),
        })
        .await
        .expect("turn_steer");
    let mut steered_text = String::new();
    while let Ok(Some(ev)) = tokio::time::timeout(Duration::from_secs(3), conn.events.recv()).await
    {
        if let CodexEvent::Notification(n) = ev {
            match n {
                CodexNotification::AgentMessageDelta { delta, .. } => steered_text.push_str(&delta),
                CodexNotification::TurnCompleted { .. } => break,
                _ => {}
            }
        }
    }
    assert!(steered_text.contains("steered:change course"));

    // Mid-turn interrupt
    let turn2 = conn
        .client
        .turn_start(TurnStartParams {
            thread_id: tid.clone(),
            input: vec![UserInput::Text {
                text: "slow".into(),
            }],
            cwd: None,
            approval_policy: None,
            sandbox_policy: None,
            model: None,
            effort: None,
            summary: None,
            collaboration_mode: None,
            output_schema: None,
        })
        .await
        .expect("slow turn 2")
        .turn;
    conn.client
        .turn_interrupt(TurnInterruptParams {
            thread_id: tid.clone(),
            turn_id: turn2.id,
        })
        .await
        .expect("turn_interrupt");
    let mut interrupted = false;
    while let Ok(Some(ev)) = tokio::time::timeout(Duration::from_secs(3), conn.events.recv()).await
    {
        if let CodexEvent::Notification(CodexNotification::TurnCompleted { turn, .. }) = ev {
            interrupted = turn.status == "interrupted";
            break;
        }
    }
    assert!(interrupted);

    // Fork thread
    let forked = conn
        .client
        .thread_fork(ThreadForkParams {
            thread_id: tid.clone(),
            last_turn_id: None,
            ephemeral: None,
            exclude_turns: None,
        })
        .await
        .expect("thread_fork");
    assert_ne!(forked.thread.id, tid);
    assert_eq!(forked.thread.forked_from_id.as_deref(), Some(tid.as_str()));

    conn.client.shutdown().await;
}
