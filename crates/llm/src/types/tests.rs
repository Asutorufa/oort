use serde_json::json;

use super::*;

#[test]
fn test_request_split_system_messages() {
    let req = ChatRequest::new(vec![
        Message::system("Rule 1"),
        Message::user("Hello"),
        Message::system("Rule 2"),
        Message::assistant("Hi"),
    ])
    .with_system("Base system");

    let (sys, msgs) = req.split_system_messages();
    assert_eq!(sys.as_deref(), Some("Base system\n\nRule 1\n\nRule 2"));
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[0].role, Role::User);
    assert_eq!(msgs[1].role, Role::Assistant);
}

#[test]
fn test_stream_collector_assembles_full_response() {
    let mut collector = StreamCollector::new();
    collector.push(&StreamEvent::MessageStart {
        id: Some("msg_1".to_string()),
        model: Some("test-model".to_string()),
    });
    collector.push(&StreamEvent::ThinkingDelta("Step 1. ".to_string()));
    collector.push(&StreamEvent::ThinkingDelta("Step 2.".to_string()));
    collector.push(&StreamEvent::ThinkingSignatureDelta("sig_abc".to_string()));
    collector.push(&StreamEvent::TextDelta("Calling tool".to_string()));
    collector.push(&StreamEvent::ToolCallStart {
        index: 0,
        id: "call_1".to_string(),
        name: "get_weather".to_string(),
    });
    collector.push(&StreamEvent::ToolCallDelta {
        index: 0,
        arguments_delta: "{\"city\":".to_string(),
    });
    collector.push(&StreamEvent::ToolCallDelta {
        index: 0,
        arguments_delta: "\"Tokyo\"}".to_string(),
    });
    collector.push(&StreamEvent::ToolCallEnd { index: 0 });
    collector.push(&StreamEvent::Usage(Usage {
        input_tokens: 10,
        output_tokens: 20,
        total_tokens: Some(30),
        ..Default::default()
    }));
    collector.push(&StreamEvent::Done {
        stop_reason: Some(StopReason::ToolUse),
    });

    let resp = collector.finish().unwrap();
    assert_eq!(resp.id.as_deref(), Some("msg_1"));
    assert_eq!(resp.model.as_deref(), Some("test-model"));
    assert_eq!(resp.thinking.as_deref(), Some("Step 1. Step 2."));
    assert_eq!(resp.thinking_signature.as_deref(), Some("sig_abc"));
    assert_eq!(resp.content, "Calling tool");
    assert_eq!(resp.tool_calls.len(), 1);
    assert_eq!(resp.tool_calls[0].id, "call_1");
    assert_eq!(resp.tool_calls[0].name, "get_weather");
    assert_eq!(resp.tool_calls[0].arguments, json!({"city": "Tokyo"}));
    assert_eq!(resp.stop_reason, Some(StopReason::ToolUse));
    assert_eq!(resp.usage.as_ref().unwrap().total_tokens, Some(30));

    let assistant_msg = resp.into_assistant_message();
    assert_eq!(assistant_msg.role, Role::Assistant);
    assert_eq!(assistant_msg.content.len(), 3);
}

#[test]
fn test_parse_tool_arguments_empty_defaults_to_empty_object() {
    assert_eq!(parse_tool_arguments("").unwrap(), json!({}));
    assert_eq!(parse_tool_arguments("   ").unwrap(), json!({}));
    assert!(parse_tool_arguments("{invalid").is_err());
}
