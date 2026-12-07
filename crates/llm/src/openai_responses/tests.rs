use super::*;
use crate::client::collect_stream;
use mockito::Server;

#[tokio::test]
async fn test_responses_chat_and_function_call() {
    let mut server = Server::new_async().await;
    let mock = server
        .mock("POST", "/responses")
        .match_header("authorization", "Bearer sk-resp")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(
            r#"{
                    "id": "resp_1",
                    "model": "gpt-4.1",
                    "status": "completed",
                    "output": [
                        {
                            "type": "reasoning",
                            "summary": [{"type": "summary_text", "text": "Checking tool"}]
                        },
                        {
                            "type": "message",
                            "content": [{"type": "output_text", "text": "Let me look that up."}]
                        },
                        {
                            "type": "function_call",
                            "call_id": "call_99",
                            "name": "lookup",
                            "arguments": "{\"key\":\"oort\"}"
                        }
                    ],
                    "usage": {
                        "input_tokens": 14,
                        "output_tokens": 22,
                        "total_tokens": 36,
                        "output_tokens_details": { "reasoning_tokens": 6 }
                    }
                }"#,
        )
        .create_async()
        .await;

    let client = OpenAIResponsesClient::new("sk-resp", "gpt-4.1").with_base_url(server.url());
    let resp = client
        .chat(ChatRequest::new(vec![Message::user("lookup oort")]))
        .await
        .unwrap();
    mock.assert_async().await;

    assert_eq!(resp.id.as_deref(), Some("resp_1"));
    assert_eq!(resp.thinking.as_deref(), Some("Checking tool"));
    assert_eq!(resp.content, "Let me look that up.");
    assert_eq!(resp.tool_calls.len(), 1);
    assert_eq!(resp.tool_calls[0].id, "call_99");
    assert_eq!(resp.tool_calls[0].arguments, json!({"key": "oort"}));
    assert_eq!(resp.stop_reason, Some(StopReason::ToolUse));
    assert_eq!(resp.usage.as_ref().unwrap().reasoning_tokens, Some(6));
}

#[tokio::test]
async fn test_responses_stream_with_tool_call_and_usage() {
    let mut server = Server::new_async().await;
    let body = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_s1\",\"model\":\"gpt-4.1\"}}\n\n",
        "event: response.reasoning_summary_text.delta\n",
        "data: {\"type\":\"response.reasoning_summary_text.delta\",\"delta\":\"Thinking...\"}\n\n",
        "event: response.output_text.delta\n",
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"Hello \"}\n\n",
        "event: response.output_text.delta\n",
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"world\"}\n\n",
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"output_index\":1,\"item\":{\"type\":\"function_call\",\"call_id\":\"call_fn1\",\"name\":\"calc\"}}\n\n",
        "event: response.function_call_arguments.delta\n",
        "data: {\"type\":\"response.function_call_arguments.delta\",\"output_index\":1,\"delta\":\"{\\\"a\\\":1\"}\n\n",
        "event: response.function_call_arguments.delta\n",
        "data: {\"type\":\"response.function_call_arguments.delta\",\"output_index\":1,\"delta\":\",\\\"b\\\":2}\"}\n\n",
        "event: response.output_item.done\n",
        "data: {\"type\":\"response.output_item.done\",\"output_index\":1,\"item\":{\"type\":\"function_call\"}}\n\n",
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"usage\":{\"input_tokens\":10,\"output_tokens\":20,\"total_tokens\":30}}}\n\n"
    );

    let mock = server
        .mock("POST", "/responses")
        .match_header("accept", "text/event-stream")
        .with_status(200)
        .with_header("content-type", "text/event-stream")
        .with_body(body)
        .create_async()
        .await;

    let client = OpenAIResponsesClient::new("sk-resp", "gpt-4.1").with_base_url(server.url());
    let stream = client
        .chat_stream(ChatRequest::new(vec![Message::user("1+2?")]))
        .await
        .unwrap();
    let resp = collect_stream(stream).await.unwrap();
    mock.assert_async().await;

    assert_eq!(resp.id.as_deref(), Some("resp_s1"));
    assert_eq!(resp.thinking.as_deref(), Some("Thinking..."));
    assert_eq!(resp.content, "Hello world");
    assert_eq!(resp.tool_calls.len(), 1);
    assert_eq!(resp.tool_calls[0].id, "call_fn1");
    assert_eq!(resp.tool_calls[0].name, "calc");
    assert_eq!(resp.tool_calls[0].arguments, json!({"a": 1, "b": 2}));
    assert_eq!(resp.stop_reason, Some(StopReason::ToolUse));
    assert_eq!(resp.usage.unwrap().total_tokens, Some(30));
}

#[tokio::test]
async fn test_responses_stream_error_event() {
    let mut server = Server::new_async().await;
    let body = "event: response.failed\ndata: {\"type\":\"response.failed\",\"response\":{\"error\":{\"message\":\"Rate limit exceeded\"}}}\n\n";
    let mock = server
        .mock("POST", "/responses")
        .with_status(200)
        .with_header("content-type", "text/event-stream")
        .with_body(body)
        .create_async()
        .await;

    let client = OpenAIResponsesClient::new("sk-resp", "gpt-4.1").with_base_url(server.url());
    let stream = client
        .chat_stream(ChatRequest::new(vec![Message::user("hi")]))
        .await
        .unwrap();
    let err = collect_stream(stream).await.unwrap_err();
    mock.assert_async().await;
    assert!(err.to_string().contains("Rate limit exceeded"));
}
