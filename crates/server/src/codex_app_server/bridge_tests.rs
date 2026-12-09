use super::*;
use crate::external_agent::events::ExternalToolStatus;
use oort_codex_app_server::protocol::ThreadItem;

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
    assert!(matches_thread(&warn(Some("thr_a")), "thr_a"));
    assert!(!matches_thread(&warn(Some("thr_b")), "thr_a"));
    assert!(matches_thread(&warn(None), "thr_a"));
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
