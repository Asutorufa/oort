use super::*;
use crate::client::collect_stream;
use mockito::Server;

#[test]
fn test_urls_normalization() {
    let client = OpenAIClient::new("k", "gpt-4o");
    assert_eq!(
        client.chat_completions_url(),
        "https://api.openai.com/v1/chat/completions"
    );
    assert_eq!(
        openai_models_url("https://api.openai.com/v1/"),
        "https://api.openai.com/v1/models"
    );
    assert_eq!(
        openai_models_url("https://example.com/v1/chat/completions"),
        "https://example.com/v1/models"
    );
}

#[tokio::test]
async fn test_openai_chat_with_tools_and_thinking() {
    let mut server = Server::new_async().await;
    let mock = server
        .mock("POST", "/chat/completions")
        .match_header("authorization", "Bearer sk-test")
        .match_header("x-custom", "yes")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(
            r#"{
                    "id": "chatcmpl-1",
                    "model": "gpt-4o",
                    "choices": [{
                        "index": 0,
                        "message": {
                            "role": "assistant",
                            "content": null,
                            "reasoning_content": "Need weather data",
                            "tool_calls": [{
                                "id": "call_abc",
                                "type": "function",
                                "function": {
                                    "name": "get_weather",
                                    "arguments": "{\"city\":\"Tokyo\"}"
                                }
                            }]
                        },
                        "finish_reason": "tool_calls"
                    }],
                    "usage": {
                        "prompt_tokens": 25,
                        "completion_tokens": 15,
                        "total_tokens": 40,
                        "prompt_tokens_details": { "cached_tokens": 5 },
                        "completion_tokens_details": { "reasoning_tokens": 8 }
                    }
                }"#,
        )
        .create_async()
        .await;

    let client = OpenAIClient::new("sk-test", "gpt-4o")
        .with_base_url(server.url())
        .with_header("x-custom", "yes")
        .unwrap();

    let req = ChatRequest::new(vec![Message::user("Weather in Tokyo?")])
        .with_system("You are a weather assistant.")
        .with_tools(vec![ToolDefinition::new(
            "get_weather",
            "Get weather by city",
            json!({"type": "object", "properties": {"city": {"type": "string"}}}),
        )])
        .with_tool_choice(ToolChoice::Auto)
        .with_thinking(crate::ThinkingConfig::with_effort(
            crate::ReasoningEffort::Medium,
        ));

    let resp = client.chat(req).await.unwrap();
    mock.assert_async().await;

    assert_eq!(resp.id.as_deref(), Some("chatcmpl-1"));
    assert_eq!(resp.model.as_deref(), Some("gpt-4o"));
    assert_eq!(resp.content, "");
    assert_eq!(resp.thinking.as_deref(), Some("Need weather data"));
    assert_eq!(resp.stop_reason, Some(StopReason::ToolUse));
    assert_eq!(resp.tool_calls.len(), 1);
    assert_eq!(resp.tool_calls[0].id, "call_abc");
    assert_eq!(resp.tool_calls[0].name, "get_weather");
    assert_eq!(resp.tool_calls[0].arguments, json!({"city": "Tokyo"}));

    let usage = resp.usage.unwrap();
    assert_eq!(usage.input_tokens, 25);
    assert_eq!(usage.output_tokens, 15);
    assert_eq!(usage.total_tokens, Some(40));
    assert_eq!(usage.cache_read_tokens, Some(5));
    assert_eq!(usage.reasoning_tokens, Some(8));
}

#[tokio::test]
async fn test_openai_stream_text_thinking_and_tool_calls() {
    let mut server = Server::new_async().await;
    let sse_body = concat!(
        "data: {\"id\":\"chatcmpl-s1\",\"model\":\"o3-mini\",\"choices\":[{\"delta\":{\"reasoning_content\":\"Think \"}}]}\n\n",
        "data: {\"id\":\"chatcmpl-s1\",\"model\":\"o3-mini\",\"choices\":[{\"delta\":{\"reasoning_content\":\"more\"}}]}\n\n",
        "data: {\"id\":\"chatcmpl-s1\",\"model\":\"o3-mini\",\"choices\":[{\"delta\":{\"content\":\"Checking\"}}]}\n\n",
        "data: {\"id\":\"chatcmpl-s1\",\"model\":\"o3-mini\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"search\",\"arguments\":\"{\\\"q\\\":\"}}]}}]}\n\n",
        "data: {\"id\":\"chatcmpl-s1\",\"model\":\"o3-mini\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"rust\\\"}\"}}]}}]}\n\n",
        "data: {\"id\":\"chatcmpl-s1\",\"model\":\"o3-mini\",\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
        "data: {\"id\":\"chatcmpl-s1\",\"model\":\"o3-mini\",\"choices\":[],\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":18,\"total_tokens\":30}}\n\n",
        "data: [DONE]\n\n"
    );

    let mock = server
        .mock("POST", "/chat/completions")
        .match_header("accept", "text/event-stream")
        .with_status(200)
        .with_header("content-type", "text/event-stream")
        .with_body(sse_body)
        .create_async()
        .await;

    let client = OpenAIClient::new("sk-test", "o3-mini").with_base_url(server.url());
    let stream = client
        .chat_stream(ChatRequest::new(vec![Message::user("Search rust")]))
        .await
        .unwrap();
    let resp = collect_stream(stream).await.unwrap();
    mock.assert_async().await;

    assert_eq!(resp.id.as_deref(), Some("chatcmpl-s1"));
    assert_eq!(resp.thinking.as_deref(), Some("Think more"));
    assert_eq!(resp.content, "Checking");
    assert_eq!(resp.tool_calls.len(), 1);
    assert_eq!(resp.tool_calls[0].id, "call_1");
    assert_eq!(resp.tool_calls[0].name, "search");
    assert_eq!(resp.tool_calls[0].arguments, json!({"q": "rust"}));
    assert_eq!(resp.stop_reason, Some(StopReason::ToolUse));
    assert_eq!(resp.usage.unwrap().total_tokens, Some(30));
}

#[tokio::test]
async fn test_openai_http_error_and_list_models() {
    let mut server = Server::new_async().await;
    let err_mock = server
        .mock("POST", "/chat/completions")
        .with_status(401)
        .with_header("content-type", "application/json")
        .with_body(r#"{"error":{"message":"Incorrect API key","type":"invalid_request_error"}}"#)
        .create_async()
        .await;

    let models_mock = server
        .mock("GET", "/models")
        .match_header("authorization", "Bearer sk-bad")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(r#"{"data":[{"id":"gpt-4o"},{"id":"o3-mini"}]}"#)
        .create_async()
        .await;

    let client = OpenAIClient::new("sk-bad", "gpt-4o").with_base_url(server.url());
    let err = client
        .chat(ChatRequest::new(vec![Message::user("hi")]))
        .await
        .unwrap_err();
    assert_eq!(err.status_code(), Some(401));
    assert!(err.to_string().contains("Incorrect API key"));
    err_mock.assert_async().await;

    let models = client.list_models().await.unwrap();
    assert_eq!(models, vec!["gpt-4o", "o3-mini"]);
    models_mock.assert_async().await;
}

#[test]
fn test_openai_multimodal_and_tool_result_encoding() {
    let client = OpenAIClient::new("k", "gpt-4o");
    let req = ChatRequest::new(vec![
        Message::user_parts(vec![
            ContentPart::text("Describe this image"),
            ContentPart::image_base64("image/png", "AAAA"),
        ]),
        Message::assistant_parts(vec![ContentPart::ToolCall(ToolCall::new(
            "call_1",
            "inspect",
            json!({"x": 1}),
        ))]),
        Message::tool_result("call_1", Some("inspect"), "ok", false),
    ]);

    let body = serde_json::to_value(client.build_request_body(&req, false).unwrap()).unwrap();
    assert_eq!(
        body["messages"][0]["content"][1]["image_url"]["url"],
        "data:image/png;base64,AAAA"
    );
    assert_eq!(
        body["messages"][1]["tool_calls"][0]["function"]["name"],
        "inspect"
    );
    assert_eq!(body["messages"][2]["role"], "tool");
    assert_eq!(body["messages"][2]["tool_call_id"], "call_1");
}

#[tokio::test]
async fn test_openai_legacy_completion_and_fim_suffix() {
    let mut server = Server::new_async().await;
    let mock = server
        .mock("POST", "/completions")
        .match_header("authorization", "Bearer sk-cmpl")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(
            r#"{
                    "id": "cmpl-1",
                    "object": "text_completion",
                    "model": "gpt-3.5-turbo-instruct",
                    "choices": [{
                        "text": "    println!(\"hello\");\n",
                        "index": 0,
                        "finish_reason": "stop"
                    }],
                    "usage": {
                        "prompt_tokens": 10,
                        "completion_tokens": 6,
                        "total_tokens": 16,
                        "prompt_tokens_details": { "cached_tokens": 4 }
                    }
                }"#,
        )
        .create_async()
        .await;

    let client = OpenAIClient::new("sk-cmpl", "gpt-3.5-turbo-instruct").with_base_url(server.url());
    let req = CompletionRequest::new("fn main() {\n")
        .with_suffix("}\n")
        .with_max_tokens(64)
        .with_temperature(0.0)
        .with_stop_sequences(vec!["}".to_string()])
        .with_seed(42);

    let resp = client.complete(req).await.unwrap();
    mock.assert_async().await;

    assert_eq!(resp.id.as_deref(), Some("cmpl-1"));
    assert_eq!(resp.model.as_deref(), Some("gpt-3.5-turbo-instruct"));
    assert_eq!(resp.content, "    println!(\"hello\");\n");
    assert_eq!(resp.stop_reason, Some(StopReason::EndTurn));
    let usage = resp.usage.unwrap();
    assert_eq!(usage.input_tokens, 10);
    assert_eq!(usage.output_tokens, 6);
    assert_eq!(usage.cache_read_tokens, Some(4));
}

#[tokio::test]
async fn test_openai_legacy_completion_stream_and_error() {
    let mut server = Server::new_async().await;
    let sse_body = concat!(
        "data: {\"id\":\"cmpl-s1\",\"model\":\"gpt-3.5-turbo-instruct\",\"choices\":[{\"text\":\"Hello\",\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"cmpl-s1\",\"model\":\"gpt-3.5-turbo-instruct\",\"choices\":[{\"text\":\" world!\",\"finish_reason\":\"length\"}]}\n\n",
        "data: {\"id\":\"cmpl-s1\",\"model\":\"gpt-3.5-turbo-instruct\",\"choices\":[],\"usage\":{\"prompt_tokens\":5,\"completion_tokens\":2,\"total_tokens\":7}}\n\n",
        "data: [DONE]\n\n"
    );

    let mock = server
        .mock("POST", "/completions")
        .match_header("accept", "text/event-stream")
        .with_status(200)
        .with_header("content-type", "text/event-stream")
        .with_body(sse_body)
        .create_async()
        .await;

    let client = OpenAIClient::new("sk-cmpl", "gpt-3.5-turbo-instruct").with_base_url(server.url());
    let stream = client
        .complete_stream(CompletionRequest::new("Say hello"))
        .await
        .unwrap();
    let resp = collect_stream(stream).await.unwrap();
    mock.assert_async().await;

    assert_eq!(resp.id.as_deref(), Some("cmpl-s1"));
    assert_eq!(resp.content, "Hello world!");
    assert_eq!(resp.stop_reason, Some(StopReason::MaxTokens));
    assert_eq!(resp.usage.unwrap().total_tokens, Some(7));

    // Verify URL normalization when base_url already has /chat/completions
    let chat_url_client =
        OpenAIClient::new("k", "m").with_base_url("https://example.com/v1/chat/completions");
    assert_eq!(
        chat_url_client.completions_url(),
        "https://example.com/v1/completions"
    );
    assert_eq!(
        openai_models_url("https://example.com/v1/completions"),
        "https://example.com/v1/models"
    );
}
