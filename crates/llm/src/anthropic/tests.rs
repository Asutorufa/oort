use super::*;
use crate::client::collect_stream;
use mockito::Server;

#[tokio::test]
async fn test_anthropic_chat_thinking_and_tool_use() {
    let mut server = Server::new_async().await;
    let mock = server
            .mock("POST", "/v1/messages")
            .match_header("x-api-key", "sk-ant")
            .match_header("anthropic-version", "2023-06-01")
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body(
                r#"{
                    "id": "msg_1",
                    "type": "message",
                    "role": "assistant",
                    "model": "claude-sonnet-4-20250514",
                    "content": [
                        {"type": "thinking", "thinking": "Let me check", "signature": "sig_xyz"},
                        {"type": "text", "text": "Calling weather tool."},
                        {"type": "tool_use", "id": "toolu_1", "name": "weather", "input": {"city": "Paris"}}
                    ],
                    "stop_reason": "tool_use",
                    "usage": {
                        "input_tokens": 100,
                        "output_tokens": 50,
                        "cache_read_input_tokens": 80,
                        "cache_creation_input_tokens": 20
                    }
                }"#,
            )
            .create_async()
            .await;

    let client =
        AnthropicClient::new("sk-ant", "claude-sonnet-4-20250514").with_base_url(server.url());
    let req = ChatRequest::new(vec![Message::user("Weather in Paris?")])
        .with_system("Be concise")
        .with_thinking(crate::ThinkingConfig::with_budget(2048))
        .with_prompt_cache(PromptCacheConfig::enabled());

    let resp = client.chat(req).await.unwrap();
    mock.assert_async().await;

    assert_eq!(resp.id.as_deref(), Some("msg_1"));
    assert_eq!(resp.thinking.as_deref(), Some("Let me check"));
    assert_eq!(resp.thinking_signature.as_deref(), Some("sig_xyz"));
    assert_eq!(resp.content, "Calling weather tool.");
    assert_eq!(resp.tool_calls.len(), 1);
    assert_eq!(resp.tool_calls[0].id, "toolu_1");
    assert_eq!(resp.tool_calls[0].arguments, json!({"city": "Paris"}));
    assert_eq!(resp.stop_reason, Some(StopReason::ToolUse));

    let usage = resp.usage.unwrap();
    assert_eq!(usage.input_tokens, 100);
    assert_eq!(usage.output_tokens, 50);
    assert_eq!(usage.cache_read_tokens, Some(80));
    assert_eq!(usage.cache_creation_tokens, Some(20));
}

#[tokio::test]
async fn test_anthropic_stream_thinking_signature_text_and_tool_use() {
    let mut server = Server::new_async().await;
    let body = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_s1\",\"model\":\"claude-sonnet-4-20250514\",\"usage\":{\"input_tokens\":120,\"output_tokens\":0,\"cache_read_input_tokens\":100}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"Plan\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"signature_delta\",\"signature\":\"sig_part1\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"Running...\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":2,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_9\",\"name\":\"run_cmd\",\"input\":{}}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":2,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"cmd\\\":\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":2,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"\\\"ls\\\"}\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":2}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":45}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n"
    );

    let mock = server
        .mock("POST", "/v1/messages")
        .match_header("accept", "text/event-stream")
        .with_status(200)
        .with_header("content-type", "text/event-stream")
        .with_body(body)
        .create_async()
        .await;

    let client =
        AnthropicClient::new("sk-ant", "claude-sonnet-4-20250514").with_base_url(server.url());
    let stream = client
        .chat_stream(ChatRequest::new(vec![Message::user("list files")]))
        .await
        .unwrap();
    let resp = collect_stream(stream).await.unwrap();
    mock.assert_async().await;

    assert_eq!(resp.id.as_deref(), Some("msg_s1"));
    assert_eq!(resp.thinking.as_deref(), Some("Plan"));
    assert_eq!(resp.thinking_signature.as_deref(), Some("sig_part1"));
    assert_eq!(resp.content, "Running...");
    assert_eq!(resp.tool_calls.len(), 1);
    assert_eq!(resp.tool_calls[0].id, "toolu_9");
    assert_eq!(resp.tool_calls[0].name, "run_cmd");
    assert_eq!(resp.tool_calls[0].arguments, json!({"cmd": "ls"}));
    assert_eq!(resp.stop_reason, Some(StopReason::ToolUse));
    let usage = resp.usage.unwrap();
    assert_eq!(usage.input_tokens, 120);
    assert_eq!(usage.output_tokens, 45);
    assert_eq!(usage.cache_read_tokens, Some(100));
}

#[tokio::test]
async fn test_anthropic_list_models_pagination() {
    let mut server = Server::new_async().await;
    let page1 = server
        .mock("GET", "/v1/models?limit=1000")
        .match_header("x-api-key", "sk-ant")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(r#"{"data":[{"id":"claude-1"}],"has_more":true,"last_id":"claude-1"}"#)
        .create_async()
        .await;
    let page2 = server
        .mock("GET", "/v1/models?limit=1000&after_id=claude-1")
        .match_header("x-api-key", "sk-ant")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(r#"{"data":[{"id":"claude-2"}],"has_more":false,"last_id":"claude-2"}"#)
        .create_async()
        .await;

    let client = AnthropicClient::new("sk-ant", "claude-1").with_base_url(server.url());
    let models = client.list_models().await.unwrap();
    page1.assert_async().await;
    page2.assert_async().await;
    assert_eq!(models, vec!["claude-1", "claude-2"]);
}

#[tokio::test]
async fn test_anthropic_stream_error_event() {
    let mut server = Server::new_async().await;
    let body = "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"Overloaded\"}}\n\n";
    let mock = server
        .mock("POST", "/v1/messages")
        .with_status(200)
        .with_header("content-type", "text/event-stream")
        .with_body(body)
        .create_async()
        .await;

    let client =
        AnthropicClient::new("sk-ant", "claude-sonnet-4-20250514").with_base_url(server.url());
    let stream = client
        .chat_stream(ChatRequest::new(vec![Message::user("hi")]))
        .await
        .unwrap();
    let err = collect_stream(stream).await.unwrap_err();
    mock.assert_async().await;
    assert!(err.to_string().contains("overloaded_error: Overloaded"));
}
