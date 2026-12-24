use super::*;

#[cfg(test)]
mod gemini_tests {
    use super::*;
    use crate::client::collect_stream;
    use mockito::Server;

    #[tokio::test]
    async fn test_gemini_chat_thinking_and_function_call() {
        let mut server = Server::new_async().await;
        let mock = server
            .mock("POST", "/models/gemini-2.5-flash:generateContent")
            .match_header("x-goog-api-key", "gem-key")
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body(
                r#"{
                    "responseId": "gem_1",
                    "modelVersion": "gemini-2.5-flash",
                    "candidates": [{
                        "content": {
                            "role": "model",
                            "parts": [
                                {"text": "Thinking about weather", "thought": true, "thoughtSignature": "tsig_1"},
                                {"text": "Checking now."},
                                {"functionCall": {"name": "get_weather", "args": {"city": "Seoul"}}}
                            ]
                        },
                        "finishReason": "STOP"
                    }],
                    "usageMetadata": {
                        "promptTokenCount": 30,
                        "candidatesTokenCount": 12,
                        "totalTokenCount": 42,
                        "thoughtsTokenCount": 5,
                        "cachedContentTokenCount": 20
                    }
                }"#,
            )
            .create_async()
            .await;

        let client = GeminiClient::new("gem-key", "gemini-2.5-flash").with_base_url(server.url());
        let req = ChatRequest::new(vec![Message::user("Weather in Seoul?")])
            .with_system("You are helpful.")
            .with_tools(vec![ToolDefinition::new(
                "get_weather",
                "Get weather",
                json!({"type": "object", "properties": {"city": {"type": "string"}}}),
            )])
            .with_thinking(crate::ThinkingConfig::with_effort(
                crate::ReasoningEffort::Low,
            ));

        let resp = client.chat(req).await.unwrap();
        mock.assert_async().await;

        assert_eq!(resp.id.as_deref(), Some("gem_1"));
        assert_eq!(resp.thinking.as_deref(), Some("Thinking about weather"));
        assert_eq!(resp.thinking_signature.as_deref(), Some("tsig_1"));
        assert_eq!(resp.content, "Checking now.");
        assert_eq!(resp.tool_calls.len(), 1);
        assert_eq!(resp.tool_calls[0].id, "call_0");
        assert_eq!(resp.tool_calls[0].name, "get_weather");
        assert_eq!(resp.tool_calls[0].arguments, json!({"city": "Seoul"}));
        assert_eq!(resp.stop_reason, Some(StopReason::ToolUse));

        let usage = resp.usage.unwrap();
        assert_eq!(usage.input_tokens, 30);
        assert_eq!(usage.output_tokens, 12);
        assert_eq!(usage.reasoning_tokens, Some(5));
        assert_eq!(usage.cache_read_tokens, Some(20));
    }

    #[tokio::test]
    async fn test_gemini_stream_and_vertex_ai_models() {
        let mut server = Server::new_async().await;
        let sse_body = concat!(
            "data: {\"responseId\":\"gem_s1\",\"modelVersion\":\"gemini-2.5-pro\",\"candidates\":[{\"content\":{\"role\":\"model\",\"parts\":[{\"text\":\"Step 1\",\"thought\":true}]}}]}\n\n",
            "data: {\"candidates\":[{\"content\":{\"role\":\"model\",\"parts\":[{\"text\":\"Hello \"}]}}]}\n\n",
            "data: {\"candidates\":[{\"content\":{\"role\":\"model\",\"parts\":[{\"text\":\"Gemini!\"}]},\"finishReason\":\"STOP\"}],\"usageMetadata\":{\"promptTokenCount\":10,\"candidatesTokenCount\":8,\"totalTokenCount\":18,\"cachedContentTokenCount\":6}}\n\n"
        );

        let stream_mock = server
            .mock(
                "POST",
                "/projects/p1/locations/us-central1/publishers/google/models/gemini-2.5-pro:streamGenerateContent?alt=sse",
            )
            .match_header("authorization", "Bearer v-tok")
            .with_status(200)
            .with_header("content-type", "text/event-stream")
            .with_body(sse_body)
            .create_async()
            .await;

        let models_mock = server
            .mock(
                "GET",
                "/projects/p1/locations/us-central1/publishers/google/models?pageSize=1000",
            )
            .match_header("authorization", "Bearer v-tok")
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body(
                r#"{"publisherModels":[{"name":"publishers/google/models/gemini-2.5-pro","baseModelId":"gemini-2.5-pro","supportedActions":["generateContent"]},{"name":"publishers/google/models/text-embedding-005","supportedActions":["embedContent"]}]}"#,
            )
            .create_async()
            .await;

        let client = GeminiClient::new_vertex_ai("p1", "us-central1", "gemini-2.5-pro", "v-tok")
            .with_base_url(server.url());

        let stream = client
            .chat_stream(ChatRequest::new(vec![Message::user("Hi")]))
            .await
            .unwrap();
        let resp = collect_stream(stream).await.unwrap();
        stream_mock.assert_async().await;

        assert_eq!(resp.id.as_deref(), Some("gem_s1"));
        assert_eq!(resp.thinking.as_deref(), Some("Step 1"));
        assert_eq!(resp.content, "Hello Gemini!");
        assert_eq!(resp.stop_reason, Some(StopReason::EndTurn));
        assert_eq!(resp.usage.unwrap().cache_read_tokens, Some(6));

        let models = client.list_models().await.unwrap();
        models_mock.assert_async().await;
        assert_eq!(models, vec!["gemini-2.5-pro"]);
    }

    #[tokio::test]
    async fn test_gemini_stream_error_and_empty_model_config() {
        let mut server = Server::new_async().await;
        let body = "data: {\"error\":{\"code\":429,\"message\":\"Resource exhausted\",\"status\":\"RESOURCE_EXHAUSTED\"}}\n\n";
        let mock = server
            .mock(
                "POST",
                "/models/gemini-2.5-flash:streamGenerateContent?alt=sse",
            )
            .with_status(200)
            .with_header("content-type", "text/event-stream")
            .with_body(body)
            .create_async()
            .await;

        let client = GeminiClient::new("gem-key", "gemini-2.5-flash").with_base_url(server.url());
        let stream = client
            .chat_stream(ChatRequest::new(vec![Message::user("hi")]))
            .await
            .unwrap();
        let err = collect_stream(stream).await.unwrap_err();
        mock.assert_async().await;
        assert!(
            err.to_string()
                .contains("RESOURCE_EXHAUSTED: Resource exhausted")
        );

        let empty_model = GeminiClient::new("gem-key", "");
        let cfg_err = empty_model
            .chat(ChatRequest::new(vec![Message::user("hi")]))
            .await
            .unwrap_err();
        assert!(matches!(cfg_err, Error::InvalidConfig(_)));
    }
}

#[cfg(test)]
mod signature_tests {
    //! Gemini 3 thought signatures on function calls: recorded per call, sent back on the same
    //! part, and a placeholder for history that has none.
    use super::*;
    use crate::{ContentPart, Message, Role};

    fn response(parts: Value) -> GeminiGenerateContentResponse {
        serde_json::from_value(json!({ "candidates": [{ "content": { "role": "model", "parts": parts }, "finishReason": "STOP" }] }))
            .unwrap()
    }

    #[test]
    fn signatures_on_function_calls_stay_with_their_call() {
        let r = parse_gemini_response(response(json!([
            { "text": "Let me check", "thought": true, "thoughtSignature": "t-sig" },
            { "functionCall": { "name": "render_widget", "args": {} }, "thoughtSignature": "fc-sig" },
            { "functionCall": { "name": "read_file", "args": { "path": "a" } } },
        ])))
        .unwrap();
        assert_eq!(r.tool_calls[0].signature.as_deref(), Some("fc-sig"));
        assert_eq!(r.tool_calls[1].signature, None);
        // Not concatenated with the call's signature.
        assert_eq!(r.thinking_signature.as_deref(), Some("t-sig"));
    }

    fn history(sig: Option<&str>) -> ChatRequest {
        let call =
            ToolCall::new("c1", "render_widget", json!({})).with_signature(sig.map(str::to_string));
        let call2 = ToolCall::new("c2", "read_file", json!({}));
        ChatRequest::new(vec![
            Message::user("hi"),
            Message {
                role: Role::Assistant,
                content: vec![
                    ContentPart::text("ok"),
                    ContentPart::ToolCall(call),
                    ContentPart::ToolCall(call2),
                ],
            },
        ])
    }

    fn call_sigs(model: &str, req: &ChatRequest) -> Vec<Option<String>> {
        let (_, body) = GeminiClient::new("k", model)
            .build_request_body(req)
            .unwrap();
        let v = serde_json::to_value(body).unwrap();
        v["contents"][1]["parts"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p.get("functionCall").is_some())
            .map(|p| {
                p.get("thoughtSignature")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .collect()
    }

    #[test]
    fn the_signature_goes_back_on_its_function_call() {
        assert_eq!(
            call_sigs("gemini-3-pro-preview", &history(Some("fc-sig"))),
            vec![Some("fc-sig".into()), None]
        );
    }

    #[test]
    fn history_without_signatures_gets_the_placeholder_on_gemini_3_only() {
        assert_eq!(
            call_sigs("gemini-3-flash", &history(None)),
            vec![Some(SKIP_SIGNATURE.into()), None]
        );
        assert_eq!(
            call_sigs("gemma-4-31b", &history(None)),
            vec![Some(SKIP_SIGNATURE.into()), None]
        );
        assert_eq!(
            call_sigs("gemini-2.5-flash", &history(None)),
            vec![None, None]
        );
    }
}
