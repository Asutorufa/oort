use super::*;
use crate::codex_app_server::bridge_items::translate_auto_approval_review;
use crate::codex_app_server::bridge_requests::synthesize_questions_schema;
use crate::codex_app_server::bridge_stream::thread_of;
use crate::external_agent::events::{ExternalToolContent, ExternalToolStatus};
use oort_codex_app_server::protocol::{AutoApprovalReview, ThreadItem};
use serde_json::Value;

fn breakdown(input: u64, cached: u64, output: u64, reasoning: u64) -> TokenUsageBreakdown {
    TokenUsageBreakdown {
        total_tokens: input + output,
        input_tokens: input,
        cached_input_tokens: cached,
        output_tokens: output,
        reasoning_output_tokens: reasoning,
    }
}

fn payload(total: TokenUsageBreakdown, last: TokenUsageBreakdown) -> ThreadTokenUsagePayload {
    serde_json::from_value(json!({
        "total": total,
        "last": last,
        "modelContextWindow": 1000,
    }))
    .unwrap()
}

#[test]
fn warnings_for_other_threads_are_skipped() {
    let warn = |tid: Option<&str>| CodexNotification::Warning {
        message: "w".into(),
        thread_id: tid.map(Into::into),
        raw: Value::Null,
    };
    assert_eq!(thread_of(&warn(Some("thr_b"))), Some("thr_b"));
    let mut r = Router::new("thr_a".into(), Arc::default());
    assert!(r.notification(warn(Some("thr_b"))).is_empty());
    // The agent's own (or a thread-less) warning is shown (#183).
    let shown = r.notification(warn(None));
    assert!(
        matches!(&shown[..], [ExternalUpdate::Notice(crate::external_agent::events::ExternalNotice::Warning(m))] if m == "w"),
        "{shown:?}"
    );
}

#[test]
fn turn_usage_sums_every_request_of_the_turn() {
    let mut s = TurnSync::default();
    // A resumed thread: 500 input tokens came before this connection.
    let first = payload(breakdown(600, 0, 50, 0), breakdown(100, 0, 50, 0));
    let second = payload(breakdown(800, 100, 80, 10), breakdown(200, 100, 30, 10));
    turn_usage(&mut s, &first);
    let turn = turn_usage(&mut s, &second).unwrap().tokens;
    // input 300 incl. 100 cached; output 80 incl. 10 reasoning.
    assert_eq!(
        (turn.input, turn.cached_input, turn.output, turn.thinking),
        (200, 100, 70, 10)
    );
    // The context gauge follows the latest request, not the thread total.
    assert_eq!(translate_usage(&second).raw_json["used"], 230);

    // Next turn starts from the last seen total.
    s.turn_baseline = s.last_total.clone();
    let third = payload(breakdown(900, 0, 90, 0), breakdown(100, 0, 10, 0));
    let turn = turn_usage(&mut s, &third).unwrap().tokens;
    assert_eq!((turn.input, turn.output), (100, 10));
}

#[test]
fn translates_subagent_activity_dynamic_tool_and_image_gen() {
    let act = ThreadItem::from_value(json!({
        "type": "subAgentActivity",
        "id": "act_1",
        "agentPath": "reviewer",
        "agentThreadId": "thr_sub",
        "kind": "completed",
        "model": "gpt-5.4"
    }));
    let Some(ExternalUpdate::ToolCallUpdate(u)) = translate_item(act, true) else {
        panic!("expected ToolCallUpdate for subAgentActivity");
    };
    assert_eq!(u.name.as_deref(), Some("codex_subagent:activity"));
    assert_eq!(u.status, Some(ExternalToolStatus::Completed));

    let dyn_tool = ThreadItem::from_value(json!({
        "type": "dynamicToolCall",
        "id": "dyn_1",
        "namespace": "oort",
        "tool": "lookup",
        "status": "completed",
        "arguments": {"q": "rust"},
        "contentItems": [{"type": "inputText", "text": "ok"}]
    }));
    let Some(ExternalUpdate::ToolCallUpdate(u)) = translate_item(dyn_tool, true) else {
        panic!("expected ToolCallUpdate for dynamicToolCall");
    };
    assert_eq!(u.name.as_deref(), Some("oort:lookup"));
    assert_eq!(u.status, Some(ExternalToolStatus::Completed));

    let img = ThreadItem::from_value(json!({
        "type": "imageGeneration",
        "id": "img_1",
        "status": "completed",
        "revisedPrompt": "A red apple",
        "savedPath": "/tmp/apple.png"
    }));
    let Some(ExternalUpdate::ToolCallUpdate(u)) = translate_item(img, true) else {
        panic!("expected ToolCallUpdate for imageGeneration");
    };
    assert_eq!(u.name.as_deref(), Some("image_generation"));
    assert_eq!(
        u.locations
            .as_ref()
            .and_then(|l| l.first())
            .and_then(|l| l.path.to_str()),
        Some("/tmp/apple.png")
    );
}

#[test]
fn translates_auto_approval_review_lifecycle() {
    let action = json!({
        "type": "command",
        "source": "shell",
        "command": "git status",
        "cwd": "/tmp"
    });
    let started = translate_auto_approval_review(
        "rev_1".into(),
        Some("cmd_1".into()),
        None,
        AutoApprovalReview {
            status: "inProgress".into(),
            ..Default::default()
        },
        action.clone(),
        false,
    );
    let ExternalUpdate::ToolCall(u) = started else {
        panic!("expected ToolCall for started auto-approval review");
    };
    assert_eq!(u.id, "review:rev_1");
    assert_eq!(u.name.as_deref(), Some("auto_approval_review"));
    assert_eq!(u.title.as_deref(), Some("Auto-approval review: git status"));
    assert_eq!(u.status, Some(ExternalToolStatus::InProgress));

    let completed = translate_auto_approval_review(
        "rev_1".into(),
        Some("cmd_1".into()),
        Some("agent".into()),
        AutoApprovalReview {
            status: "approved".into(),
            risk_level: Some("low".into()),
            user_authorization: Some("high".into()),
            rationale: Some("Read-only git inspection".into()),
            ..Default::default()
        },
        action.clone(),
        true,
    );
    let ExternalUpdate::ToolCallUpdate(u) = completed else {
        panic!("expected ToolCallUpdate for completed auto-approval review");
    };
    assert_eq!(u.id, "review:rev_1");
    assert_eq!(u.status, Some(ExternalToolStatus::Completed));
    let Some(content) = u.content else {
        panic!("expected rendered review content");
    };
    let ExternalToolContent::Text(text) = &content[0] else {
        panic!("expected text content");
    };
    assert!(text.contains("approved · risk: low · authorization: high"));
    assert!(text.contains("Read-only git inspection"));

    let denied = translate_auto_approval_review(
        "rev_2".into(),
        Some("cmd_2".into()),
        Some("agent".into()),
        AutoApprovalReview {
            status: "denied".into(),
            risk_level: Some("high".into()),
            rationale: Some("Destructive command".into()),
            ..Default::default()
        },
        action,
        true,
    );
    let ExternalUpdate::ToolCallUpdate(u) = denied else {
        panic!("expected ToolCallUpdate for denied auto-approval review");
    };
    assert_eq!(u.status, Some(ExternalToolStatus::Failed));
}

#[tokio::test]
async fn command_output_delta_streams_via_terminal_meta() {
    let (in_tx, in_rx) = mpsc::channel(8);
    let sync = Arc::new(Mutex::new(TurnSync::default()));
    let (mut out_rx, _notes) = bridge_codex_events(in_rx, "thr_1".into(), sync, None, None);

    in_tx
        .send(CodexEvent::Notification(
            CodexNotification::CommandExecutionOutputDelta {
                thread_id: Some("thr_1".into()),
                turn_id: Some("turn_1".into()),
                item_id: "cmd_1".into(),
                delta: "line 1\n".into(),
            },
        ))
        .await
        .unwrap();
    drop(in_tx);

    let Some(ExternalEvent::Update(ExternalUpdate::ToolCallUpdate(u))) = out_rx.recv().await else {
        panic!("expected ToolCallUpdate for command output delta");
    };
    assert_eq!(u.id, "cmd_1");
    assert!(u.content.is_none());
    let delta = u
        .meta
        .as_ref()
        .and_then(|m| m.get("terminal_output_delta"))
        .and_then(|v| v.get("data"))
        .and_then(Value::as_str);
    assert_eq!(delta, Some("line 1\n"));
}

#[test]
fn synthesizes_request_user_input_schema_with_descriptions_other_and_secret() {
    let schema = synthesize_questions_schema(&[
        json!({
            "id": "db",
            "header": "Database",
            "question": "Which database should we target?",
            "isOther": true,
            "options": [
                { "label": "SQLite", "description": "Zero-config local file" },
                { "label": "Postgres", "description": "Production multi-writer" }
            ]
        }),
        json!({
            "id": "token",
            "header": "API Token",
            "question": "Paste your API token",
            "isSecret": true
        }),
    ]);

    assert_eq!(schema["required"], json!(["db", "token"]));
    let db = &schema["properties"]["db"];
    assert_eq!(db["title"], "Database");
    assert_eq!(db["description"], "Which database should we target?");
    assert_eq!(db["x-allow-other"], true);
    assert_eq!(db["oneOf"][0]["const"], "SQLite");
    assert_eq!(db["oneOf"][0]["description"], "Zero-config local file");
    assert_eq!(db["oneOf"][1]["const"], "Postgres");

    let token = &schema["properties"]["token"];
    assert_eq!(token["title"], "API Token");
    assert_eq!(token["description"], "Paste your API token");
    assert_eq!(token["format"], "password");
}

#[test]
fn a_spawn_card_does_not_repeat_its_prompt_as_the_result() {
    let item = |status: Value| -> ThreadItem {
        serde_json::from_value(json!({
            "type": "collabAgentToolCall", "id": "c1", "tool": "spawnAgent",
            "status": "completed", "senderThreadId": "thr_root",
            "receiverThreadIds": ["thr_sub"], "newThreadId": "thr_sub",
            "prompt": "Find the license", "agentStatus": status,
        }))
        .unwrap()
    };
    let text = |i: ThreadItem| match translate_item(i, true) {
        Some(ExternalUpdate::ToolCallUpdate(u)) | Some(ExternalUpdate::ToolCall(u)) => {
            assert_eq!(u.raw_input.as_ref().unwrap()["prompt"], "Find the license");
            match u.content.as_deref() {
                Some([ExternalToolContent::Text(t)]) => t.clone(),
                other => panic!("{other:?}"),
            }
        }
        other => panic!("{other:?}"),
    };
    // Spawned, nothing answered yet: its state only.
    assert_eq!(
        text(item(json!({ "thr_sub": { "status": "running" } }))),
        "thr_sub: running"
    );
    assert_eq!(text(item(Value::Null)), "started thr_sub");
    // An answer is the result.
    assert_eq!(
        text(item(
            json!({ "thr_sub": { "status": "completed", "message": "MIT" } })
        )),
        "[thr_sub · completed]\nMIT"
    );
}

#[test]
fn only_turns_codex_began_by_itself_reach_the_runner() {
    let turn = |method: &str, id: &str, status: &str| {
        CodexNotification::parse(
            method.into(),
            json!({ "threadId": "thr_a", "turn": { "id": id, "status": status } }),
        )
    };
    let sync: Arc<Mutex<TurnSync>> = Arc::default();
    let mut r = Router::new("thr_a".into(), Arc::clone(&sync));

    // A prompted turn: `turn/completed` resolves its `prompt`, nothing reaches the runner.
    let (done_tx, mut done_rx) = tokio::sync::oneshot::channel();
    sync.lock().unwrap().turn_done = Some(done_tx);
    assert!(
        r.notification(turn("turn/started", "t1", "inProgress"))
            .is_empty()
    );
    assert!(
        r.notification(turn("turn/completed", "t1", "completed"))
            .is_empty()
    );
    assert_eq!(
        done_rx.try_recv().unwrap().stop_reason,
        ExternalStopReason::EndTurn
    );

    // A goal's next turn (#183): its boundaries are forwarded, and it can be steered.
    let started = r.notification(turn("turn/started", "t2", "inProgress"));
    assert!(
        matches!(started[..], [ExternalUpdate::TurnStarted]),
        "{started:?}"
    );
    assert_eq!(sync.lock().unwrap().active_turn_id.as_deref(), Some("t2"));
    let ended = r.notification(turn("turn/completed", "t2", "interrupted"));
    match &ended[..] {
        [ExternalUpdate::TurnEnded(o)] => assert_eq!(o.stop_reason, ExternalStopReason::Cancelled),
        other => panic!("{other:?}"),
    }
    assert!(sync.lock().unwrap().active_turn_id.is_none());
}

#[test]
fn context_compaction_is_reported_once() {
    let n = |method: &str, params: Value| CodexNotification::parse(method.into(), params);
    let item = |method: &str| {
        n(
            method,
            json!({ "threadId": "thr_a", "turnId": "t1",
                    "item": { "type": "contextCompaction", "id": "cc_1" } }),
        )
    };
    let compacted = || {
        n(
            "thread/compacted",
            json!({ "threadId": "thr_a", "turnId": "t1" }),
        )
    };
    let mut r = Router::new("thr_a".into(), Arc::default());

    let started = r.notification(item("item/started"));
    assert!(
        matches!(started[..], [ExternalUpdate::CompactionStarted]),
        "{started:?}"
    );
    let done = r.notification(item("item/completed"));
    assert!(matches!(done[..], [ExternalUpdate::Compacted]), "{done:?}");
    // The same compaction told again by `thread/compacted`.
    assert!(r.notification(compacted()).is_empty());

    // A later one only told by `thread/compacted` still is.
    r.notification(item("item/started"));
    let done = r.notification(compacted());
    assert!(matches!(done[..], [ExternalUpdate::Compacted]), "{done:?}");
    assert!(r.notification(item("item/completed")).is_empty());
}

#[test]
fn mcp_startup_shows_as_waiting_and_a_failure_as_a_warning() {
    use crate::external_agent::events::ExternalNotice;
    let status = |s: &str| {
        CodexNotification::parse(
            "mcpServer/startupStatus/updated".into(),
            json!({ "name": "docs", "status": s, "error": "spawn ENOENT" }),
        )
    };
    let mut r = Router::new("thr_a".into(), Arc::default());
    let notice = |u: Vec<ExternalUpdate>| match &u[..] {
        [ExternalUpdate::Notice(n)] => n.clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(
        notice(r.notification(status("starting"))),
        ExternalNotice::McpStartup {
            name: "docs".into(),
            done: false
        }
    );
    assert_eq!(
        notice(r.notification(status("ready"))),
        ExternalNotice::McpStartup {
            name: "docs".into(),
            done: true
        }
    );
    assert_eq!(
        notice(r.notification(status("failed"))),
        ExternalNotice::Warning("MCP server `docs` failed to start: spawn ENOENT".into())
    );
    // A request is resolved on whichever thread asked it.
    let resolved = r.notification(CodexNotification::parse(
        "serverRequest/resolved".into(),
        json!({ "threadId": "thr_child", "requestId": 7 }),
    ));
    assert!(
        matches!(&resolved[..], [ExternalUpdate::RequestResolved(k)] if k == "7"),
        "{resolved:?}"
    );
}

/// Codex's `ThreadGoalStatus::Complete` is `"complete"` on the wire (#185).
#[test]
fn goal_status_complete_reads_as_completed() {
    for (wire, expected) in [
        ("complete", GoalStatus::Completed),
        ("completed", GoalStatus::Completed),
        ("active", GoalStatus::Active),
        ("paused", GoalStatus::Paused),
        ("budgetLimited", GoalStatus::Other),
    ] {
        let goal: oort_codex_app_server::protocol::ThreadGoal =
            serde_json::from_value(serde_json::json!({ "objective": "x", "status": wire }))
                .unwrap();
        assert_eq!(goal_snapshot_from_codex(&goal).status, expected, "{wire}");
    }
}

#[test]
fn translates_sleep_item_started_and_completed() {
    let started = ThreadItem::from_value(json!({
        "type": "sleep",
        "id": "call_sleep_1",
        "durationMs": 10000,
        "startedAtMs": 1796970793843_u64,
        "completedAtMs": null
    }));
    let Some(ExternalUpdate::ToolCall(u)) = translate_item(started, false) else {
        panic!("expected ToolCall for started sleep item");
    };
    assert_eq!(u.id, "call_sleep_1");
    assert_eq!(u.name.as_deref(), Some("sleep"));
    assert_eq!(u.title.as_deref(), Some("Sleep 10s"));
    assert_eq!(u.status, Some(ExternalToolStatus::InProgress));
    assert_eq!(u.raw_input, Some(json!({ "durationMs": 10000 })));
    assert_eq!(u.raw_output, None);

    let done = ThreadItem::from_value(json!({
        "type": "sleep",
        "id": "call_sleep_1",
        "durationMs": 1500,
        "startedAtMs": 1796970793843_u64,
        "completedAtMs": 1796970795343_u64
    }));
    let Some(ExternalUpdate::ToolCallUpdate(u)) = translate_item(done, true) else {
        panic!("expected ToolCallUpdate for completed sleep item");
    };
    assert_eq!(u.title.as_deref(), Some("Sleep 1.5s"));
    assert_eq!(u.status, Some(ExternalToolStatus::Completed));
    assert_eq!(
        u.raw_output,
        Some(json!({
            "durationMs": 1500,
            "startedAtMs": 1796970793843_u64,
            "completedAtMs": 1796970795343_u64
        }))
    );
}

#[test]
fn skills_changed_is_recognized_not_unknown() {
    let notif = CodexNotification::parse("skills/changed".into(), json!({}));
    assert!(matches!(notif, CodexNotification::SkillsChanged));
    let sync: Arc<Mutex<TurnSync>> = Arc::default();
    let mut r = Router::new("thr_a".into(), sync);
    assert!(r.notification(notif).is_empty());
}
