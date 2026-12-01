//! Vendor presets, server tools, headers, mixed-API routing and AI Gateway (no network beyond a
//! local mock server).

use std::collections::BTreeMap;

use futures_util::StreamExt;
use mockito::{Matcher, Server, ServerGuard};
use serde_json::{Value, json};

use crate::vendor::{
    OPENCODE_GO_BASE_URL, OPENCODE_ZEN_BASE_URL, ZAI_CN_BASE_URL, azure_deployment_base_url,
    azure_v1_base_url, workers_ai_base_url,
};
use crate::{
    AiGatewayConfig, AiGatewayMode, AnthropicClient, AuthStyle, ChatRequest, ClientIdentity,
    CloudflareAiGatewayClient, ContentPart, Error, FileSearchToolConfig, GeminiClient,
    KimiFormulaClient, LlmClient, Message, OpenAIClient, OpenAIResponsesClient, PromptCacheConfig,
    ProviderOptions, ReasoningEffort, RemoteMcpToolConfig, RetrievalToolConfig, RoutedClient,
    ServerToolConfig, ServiceTier, StreamEvent, ThinkingConfig, ToolCall, Usage, Vendor,
    WebSearchToolConfig, WireProtocol, XSearchToolConfig, collect_stream,
};

const CHAT_OK: &str = r#"{"id":"c","model":"m","choices":[{"message":{"role":"assistant","content":"hi"},"finish_reason":"stop"}]}"#;
const RESPONSES_OK: &str = r#"{"id":"r","status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"hi"}]}]}"#;
const MESSAGES_OK: &str = r#"{"id":"a","content":[{"type":"text","text":"hi"}],"stop_reason":"end_turn","usage":{"input_tokens":10,"output_tokens":2,"cache_read_input_tokens":90}}"#;

fn ask() -> ChatRequest {
    ChatRequest::new(vec![Message::user("hello")])
}

fn web_search() -> ServerToolConfig {
    ServerToolConfig {
        web_search: Some(WebSearchToolConfig {
            enabled: true,
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn chat(vendor: Vendor, model: &str) -> OpenAIClient {
    OpenAIClient::new("k", model).with_vendor(vendor)
}

fn anthropic(vendor: Vendor, model: &str) -> AnthropicClient {
    AnthropicClient::new("k", model).with_vendor(vendor)
}

async fn ok_mock(server: &mut ServerGuard, path: &str, body: &str) -> mockito::Mock {
    server
        .mock("POST", path)
        .with_header("content-type", "application/json")
        .with_body(body)
        .create_async()
        .await
}

#[test]
fn new_vendors_round_trip_and_accept_aliases() {
    for (vendor, name, aliases) in [
        (Vendor::Zai, "zai", &["glm", "zhipu"][..]),
        (Vendor::Xai, "xai", &["grok"][..]),
        (Vendor::Minimax, "minimax", &[][..]),
        (Vendor::Kimi, "kimi", &["moonshot"][..]),
        (Vendor::OpencodeZen, "opencode_zen", &["opencode-zen"][..]),
        (Vendor::OpencodeGo, "opencode_go", &["opencode-go"][..]),
        (
            Vendor::CommandCode,
            "command_code",
            &["command-code", "commandcode"][..],
        ),
        (
            Vendor::Azure,
            "azure",
            &["azure_openai", "azure-openai"][..],
        ),
        (
            Vendor::CloudflareWorkersAi,
            "cloudflare_workers_ai",
            &["cloudflare-workers-ai", "workers-ai"][..],
        ),
    ] {
        assert_eq!(vendor.as_str(), name);
        assert_eq!(Vendor::parse(name), Some(vendor));
        for alias in aliases {
            assert_eq!(Vendor::parse(alias), Some(vendor), "{alias}");
        }
        assert_eq!(serde_json::to_value(vendor).unwrap(), json!(name));
        assert_eq!(
            serde_json::from_value::<Vendor>(json!(name)).unwrap(),
            vendor
        );
    }
}

#[test]
fn extended_types_stay_backward_compatible() {
    let old = r#"{"web_search":{"enabled":true},"url_context":false,"code_execution":false}"#;
    let parsed: ServerToolConfig = serde_json::from_str(old).unwrap();
    assert_eq!(parsed, web_search());
    let back = serde_json::to_value(&parsed).unwrap();
    for key in ["x_search", "remote_mcp", "retrieval", "tool_search"] {
        assert!(back.get(key).is_none(), "{key}");
    }
    assert_eq!(
        serde_json::to_value(ReasoningEffort::XHigh).unwrap(),
        json!("xhigh")
    );
    assert_eq!(
        serde_json::to_value(ThinkingConfig::enabled()).unwrap(),
        json!({ "enabled": true })
    );
    assert!(
        serde_json::to_value(Usage::default())
            .unwrap()
            .get("server_side_tool_usage")
            .is_none()
    );
    assert!(
        !ServerToolConfig {
            tool_search: true,
            ..Default::default()
        }
        .is_empty()
    );
}

#[test]
fn zai_server_tools() {
    let request = ask().with_server_tools(ServerToolConfig {
        web_search: Some(WebSearchToolConfig {
            enabled: true,
            max_uses: Some(10),
            allowed_domains: vec!["rust-lang.org".into(), "docs.rs".into()],
            recency: Some("oneWeek".into()),
            search_prompt: Some("summarize".into()),
            ..Default::default()
        }),
        retrieval: Some(RetrievalToolConfig {
            knowledge_id: "kb1".into(),
            prompt_template: None,
        }),
        ..Default::default()
    });
    let body = chat(Vendor::Zai, "glm-5")
        .build_request_json(&request, false)
        .unwrap();
    assert_eq!(
        body["tools"],
        json!([
            { "type": "web_search", "web_search": {
                "enable": true, "search_engine": "search-prime", "search_result": true,
                "count": 10, "search_domain_filter": "rust-lang.org",
                "search_recency_filter": "oneWeek", "search_prompt": "summarize"
            }},
            { "type": "retrieval", "retrieval": { "knowledge_id": "kb1" } }
        ])
    );

    // China (bigmodel.cn) defaults to `search_std` unless explicitly overridden.
    let cn_body = chat(Vendor::Zai, "glm-5.3-flash")
        .with_base_url(ZAI_CN_BASE_URL)
        .build_request_json(&ask().with_server_tools(web_search()), false)
        .unwrap();
    assert_eq!(
        cn_body["tools"],
        json!([{
            "type": "web_search",
            "web_search": {
                "enable": true,
                "search_engine": "search_std",
                "search_result": true
            }
        }])
    );

    let custom_engine = ServerToolConfig {
        web_search: Some(WebSearchToolConfig {
            enabled: true,
            search_engine: Some("search_pro_quark".into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let cn_custom = chat(Vendor::Zai, "glm-5.3-flash")
        .with_base_url(ZAI_CN_BASE_URL)
        .build_request_json(&ask().with_server_tools(custom_engine), false)
        .unwrap();
    assert_eq!(
        cn_custom["tools"][0]["web_search"]["search_engine"],
        "search_pro_quark"
    );

    // GLM Responses API sends `{ "type": "web_search" }`.
    let resp_body = OpenAIResponsesClient::new("k", "glm-5.3")
        .with_vendor(Vendor::Zai)
        .build_request_json(&ask().with_server_tools(web_search()), false)
        .unwrap();
    assert_eq!(resp_body["tools"], json!([{ "type": "web_search" }]));

    // GLM `/api/v1` Responses endpoints map `/models` lookups to `/api/paas/v4/models`.
    assert_eq!(
        crate::openai::openai_models_url_for_vendor("https://open.bigmodel.cn/api/v1", Vendor::Zai),
        "https://open.bigmodel.cn/api/paas/v4/models"
    );
    assert_eq!(
        crate::openai::openai_models_url_for_vendor("https://api.z.ai/api/v1", Vendor::Zai),
        "https://api.z.ai/api/paas/v4/models"
    );
    assert_eq!(
        crate::openai::openai_models_url_for_vendor(
            "https://proxy.example.com/api/v1",
            Vendor::Zai
        ),
        "https://proxy.example.com/api/v1/models"
    );
}

#[tokio::test]
async fn zai_web_search_citations_parsed_in_chat_and_stream() {
    let mut server = Server::new_async().await;
    let body = json!({
        "id": "z1",
        "model": "glm-5.3-flash",
        "choices": [{
            "message": { "role": "assistant", "content": "ok" },
            "finish_reason": "stop"
        }],
        "web_search": [{
            "title": "BigModel Docs",
            "link": "https://docs.bigmodel.cn/api-reference",
            "content": "Official API reference",
            "refer": "ref_1"
        }]
    })
    .to_string();
    let _m = server
        .mock("POST", "/chat/completions")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(body)
        .create_async()
        .await;

    let client = chat(Vendor::Zai, "glm-5.3-flash").with_base_url(server.url());
    let resp = client
        .chat(ask().with_server_tools(web_search()))
        .await
        .unwrap();
    assert_eq!(resp.citations.len(), 1);
    assert_eq!(
        resp.citations[0].url,
        "https://docs.bigmodel.cn/api-reference"
    );
    assert_eq!(resp.citations[0].title, "BigModel Docs");
    assert_eq!(
        resp.citations[0].snippet.as_deref(),
        Some("Official API reference")
    );

    let sse = concat!(
        "data: {\"id\":\"z2\",\"model\":\"glm-5.3-flash\",\"choices\":[{\"delta\":{\"content\":\"hi\"}}],\"web_search\":[{\"title\":\"News\",\"link\":\"https://example.com/news\",\"content\":\"snippet\"}]}\n\n",
        "data: {\"id\":\"z2\",\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n"
    );
    let _m2 = server
        .mock("POST", "/chat/completions")
        .with_status(200)
        .with_header("content-type", "text/event-stream")
        .with_body(sse)
        .create_async()
        .await;
    let stream = client
        .chat_stream(ask().with_server_tools(web_search()))
        .await
        .unwrap();
    let collected = collect_stream(stream).await.unwrap();
    assert_eq!(collected.citations.len(), 1);
    assert_eq!(collected.citations[0].url, "https://example.com/news");
    assert_eq!(collected.citations[0].title, "News");
    assert_eq!(collected.citations[0].snippet.as_deref(), Some("snippet"));
}

#[tokio::test]
async fn zai_responses_web_search_action_sources_fallback_citations() {
    let mut server = Server::new_async().await;
    let body = json!({
        "id": "r1",
        "model": "glm-5.3-flash",
        "status": "completed",
        "output": [
            {
                "type": "web_search_call",
                "id": "ws_1",
                "status": "completed",
                "action": {
                    "type": "search",
                    "query": "news",
                    "sources": [
                        { "type": "url", "url": "https://www.reuters.com/world/a" },
                        { "type": "url", "url": "https://www.france24.com/en/b" }
                    ]
                }
            },
            {
                "type": "message",
                "content": [{ "type": "output_text", "text": "summary", "annotations": [] }]
            }
        ]
    })
    .to_string();
    let _m = server
        .mock("POST", "/responses")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(body)
        .create_async()
        .await;

    let client = OpenAIResponsesClient::new("k", "glm-5.3-flash")
        .with_vendor(Vendor::Zai)
        .with_base_url(server.url());
    let resp = client
        .chat(ask().with_server_tools(web_search()))
        .await
        .unwrap();
    assert_eq!(resp.citations.len(), 2);
    assert_eq!(resp.citations[0].url, "https://www.reuters.com/world/a");
    assert_eq!(resp.citations[0].domain.as_deref(), Some("reuters.com"));
    assert_eq!(resp.citations[1].url, "https://www.france24.com/en/b");

    let sse = concat!(
        "event: response.output_item.done\n",
        "data: {\"type\":\"response.output_item.done\",\"item\":{\"type\":\"web_search_call\",\"id\":\"ws_2\",\"status\":\"completed\",\"action\":{\"type\":\"search\",\"sources\":[{\"type\":\"url\",\"url\":\"https://www.bbc.com/news/1\"}]}}}\n\n",
        "event: response.output_text.delta\n",
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"hi\"}\n\n",
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"r2\"}}\n\n"
    );
    let _m2 = server
        .mock("POST", "/responses")
        .with_status(200)
        .with_header("content-type", "text/event-stream")
        .with_body(sse)
        .create_async()
        .await;
    let stream = client
        .chat_stream(ask().with_server_tools(web_search()))
        .await
        .unwrap();
    let collected = collect_stream(stream).await.unwrap();
    assert_eq!(collected.citations.len(), 1);
    assert_eq!(collected.citations[0].url, "https://www.bbc.com/news/1");
    assert_eq!(collected.citations[0].domain.as_deref(), Some("bbc.com"));
}

#[test]
fn zai_thinking() {
    let body = |model: &str, thinking: ThinkingConfig| {
        chat(Vendor::Zai, model)
            .build_request_json(&ask().with_thinking(thinking), false)
            .unwrap()
    };
    // GLM-5.3 cannot be told not to think.
    for model in ["glm-5.3", "glm-5.3-flash", "GLM-5.3-Flash"] {
        let b = body(model, ThinkingConfig::disabled());
        assert_eq!(b["thinking"], json!({ "type": "enabled" }), "{model}");
        assert_eq!(b["reasoning_effort"], "low");
    }
    let b = body("glm-5", ThinkingConfig::disabled());
    assert_eq!(b["thinking"], json!({ "type": "disabled" }));
    assert!(b.get("reasoning_effort").is_none());

    let mut t = ThinkingConfig::with_effort(ReasoningEffort::Medium);
    t.preserve_history = Some(true);
    let b = body("glm-5", t);
    assert_eq!(
        b["thinking"],
        json!({ "type": "enabled", "clear_thinking": false })
    );
    assert_eq!(b["reasoning_effort"], "high");
    let b = body("glm-5", ThinkingConfig::with_effort(ReasoningEffort::XHigh));
    assert_eq!(b["reasoning_effort"], "max");

    // The Anthropic-compatible Coding Plan endpoint has the same guard.
    let b = anthropic(Vendor::Zai, "glm-5.3")
        .build_request_json(&ask().with_thinking(ThinkingConfig::disabled()), false)
        .unwrap();
    assert_eq!(b["thinking"]["type"], "enabled");
}

fn xai() -> OpenAIResponsesClient {
    OpenAIResponsesClient::new("k", "grok-4").with_vendor(Vendor::Xai)
}

fn x_search(allowed: &[&str], excluded: &[&str]) -> ServerToolConfig {
    ServerToolConfig {
        x_search: Some(XSearchToolConfig {
            enabled: true,
            allowed_x_handles: allowed.iter().map(|s| s.to_string()).collect(),
            excluded_x_handles: excluded.iter().map(|s| s.to_string()).collect(),
            from_date: Some("2026-01-01".into()),
            to_date: None,
        }),
        ..Default::default()
    }
}

#[test]
fn xai_server_tools() {
    let mut tools = x_search(&["@elonmusk", "xai"], &[]);
    tools.web_search = Some(WebSearchToolConfig {
        enabled: true,
        allowed_domains: vec!["x.ai".into()],
        blocked_domains: vec!["example.com".into()],
        enable_image_understanding: Some(true),
        ..Default::default()
    });
    tools.code_execution = true;
    tools.file_search = Some(FileSearchToolConfig {
        enabled: true,
        vector_store_ids: vec!["v1".into()],
        max_num_results: Some(3),
    });
    tools.remote_mcp = vec![RemoteMcpToolConfig {
        server_url: "https://mcp.example.com".into(),
        server_label: "docs".into(),
        allowed_tools: vec!["search".into()],
        authorization: Some("Bearer t".into()),
        headers: BTreeMap::from([("x-a".into(), "1".into())]),
        require_approval: Some("never".into()),
    }];
    assert!(!format!("{:?}", tools.remote_mcp).contains("Bearer t"));
    let body = xai()
        .build_request_json(&ask().with_server_tools(tools), false)
        .unwrap();
    assert_eq!(
        body["tools"],
        json!([
            { "type": "web_search", "allowed_domains": ["x.ai"],
              "excluded_domains": ["example.com"], "enable_image_understanding": true },
            { "type": "x_search", "allowed_x_handles": ["elonmusk", "xai"],
              "from_date": "2026-01-01" },
            { "type": "code_execution" },
            { "type": "file_search", "vector_store_ids": ["v1"], "max_num_results": 3 },
            { "type": "mcp", "server_url": "https://mcp.example.com", "server_label": "docs",
              "allowed_tools": ["search"], "authorization": "Bearer t",
              "headers": { "x-a": "1" } }
        ])
    );
}

#[test]
fn xai_x_search_limits() {
    let many: Vec<String> = (0..21).map(|i| format!("u{i}")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    for tools in [
        x_search(&["a"], &["b"]),
        x_search(&many, &[]),
        x_search(&[], &many),
    ] {
        let err = xai()
            .build_request_json(&ask().with_server_tools(tools), false)
            .unwrap_err();
        assert!(matches!(err, Error::InvalidConfig(_)), "{err}");
    }
}

#[tokio::test]
async fn xai_conversation_header_and_tool_usage() {
    let mut server = Server::new_async().await;
    let body = r#"{"id":"r","status":"completed","output":[],"usage":{"input_tokens":1,"output_tokens":2,"server_side_tool_usage_details":{"web_search_calls":2}}}"#;
    let by_key = server
        .mock("POST", "/responses")
        .match_header("x-grok-conv-id", "cache-key")
        .with_body(body)
        .create_async()
        .await;
    let by_session = server
        .mock("POST", "/responses")
        .match_header("x-grok-conv-id", "session-1")
        .with_body(body)
        .create_async()
        .await;
    let client = xai().with_base_url(server.url());
    let request = ask().with_prompt_cache(PromptCacheConfig::enabled().with_key("cache-key"));
    let response = client.chat(request.clone()).await.unwrap();
    assert_eq!(
        response.usage.unwrap().server_side_tool_usage,
        Some(json!({ "web_search_calls": 2 }))
    );
    client
        .chat(request.with_client_identity(ClientIdentity {
            session_id: Some("session-1".into()),
            ..Default::default()
        }))
        .await
        .unwrap();
    by_key.assert_async().await;
    by_session.assert_async().await;
}

#[test]
fn minimax_anthropic() {
    let client = anthropic(Vendor::Minimax, "MiniMax-M3").with_options(ProviderOptions {
        service_tier: Some(ServiceTier::Priority),
        ..Default::default()
    });
    let mut tools = web_search();
    tools.code_execution = true;
    tools.remote_mcp = vec![RemoteMcpToolConfig::default()];
    let request = ask()
        .with_server_tools(tools)
        .with_thinking(ThinkingConfig::with_effort(ReasoningEffort::XHigh))
        .with_top_p(1.7);
    let body = client.build_request_json(&request, false).unwrap();
    assert_eq!(
        body["tools"],
        json!([{ "type": "web_search_20250305", "name": "web_search" }])
    );
    assert!(body.get("mcp_servers").is_none());
    assert_eq!(body["thinking"], json!({ "type": "adaptive" }));
    assert_eq!(body["output_config"], json!({ "effort": "xhigh" }));
    assert_eq!(body["top_p"], 1.0);
    assert_eq!(body["service_tier"], "priority");

    let body = client
        .build_request_json(&ask().with_thinking(ThinkingConfig::disabled()), false)
        .unwrap();
    assert_eq!(body["thinking"], json!({ "type": "disabled" }));

    let flash = client
        .build_request_json(
            &ask()
                .with_model("MiniMax-M3.1-Flash")
                .with_thinking(ThinkingConfig::disabled()),
            false,
        )
        .unwrap();
    assert_eq!(flash["thinking"], json!({ "type": "adaptive" }));
    assert_eq!(flash["output_config"], json!({ "effort": "low" }));
    assert!(flash.get("service_tier").is_none());
}

#[test]
fn minimax_openai() {
    let body = |model: &str, request: ChatRequest| {
        chat(Vendor::Minimax, model)
            .build_request_json(&request, false)
            .unwrap()
    };
    let b = body(
        "MiniMax-M3",
        ask()
            .with_thinking(ThinkingConfig::with_effort(ReasoningEffort::Max))
            .with_top_p(0.0),
    );
    assert_eq!(b["reasoning_effort"], "max");
    assert_eq!(b["reasoning_split"], true);
    assert!(b.get("top_p").is_none());

    let mut off = ThinkingConfig::disabled();
    off.split_reasoning = Some(false);
    let b = body("MiniMax-M3", ask().with_thinking(off.clone()));
    assert_eq!(b["reasoning_effort"], "none");
    assert_eq!(b["reasoning_split"], false);

    let b = body("minimax-m3.1-flash", ask().with_thinking(off));
    assert_eq!(b["reasoning_effort"], "low");
    assert_eq!(b["reasoning_split"], true);
    assert!(b.get("thinking").is_none());
}

#[tokio::test]
async fn minimax_split_reasoning_is_read_and_replayed() {
    let mut server = Server::new_async().await;
    // The second chunk repeats the first one's text, as MiniMax may.
    let sse = concat!(
        "data: {\"id\":\"c\",\"choices\":[{\"delta\":{\"reasoning_details\":[{\"text\":\"think\"}]}}]}\n\n",
        "data: {\"id\":\"c\",\"choices\":[{\"delta\":{\"reasoning_details\":[{\"text\":\"thinking\"}]}}]}\n\n",
        "data: [DONE]\n\n",
    );
    ok_mock(&mut server, "/chat/completions", sse).await;
    let client = chat(Vendor::Minimax, "MiniMax-M3").with_base_url(server.url());
    let response = collect_stream(client.chat_stream(ask()).await.unwrap())
        .await
        .unwrap();
    assert_eq!(response.thinking.as_deref(), Some("thinking"));

    let history = ChatRequest::new(vec![response.into_assistant_message()]);
    let body = client.build_request_json(&history, false).unwrap();
    assert_eq!(
        body["messages"][0]["reasoning_details"][0]["text"],
        "thinking"
    );
}

#[test]
fn kimi_thinking_history_and_builtin_search() {
    let mut thinking = ThinkingConfig::enabled();
    thinking.preserve_history = Some(true);
    let history = ChatRequest::new(vec![
        Message::user("search"),
        Message::assistant_parts(vec![
            // Present but empty: the field must still be sent.
            ContentPart::thinking("", None),
            ContentPart::ToolCall(ToolCall::new("t1", "$web_search", json!({ "q": 1 }))),
        ]),
        Message::tool_result("t1", Some("$web_search"), r#"{"q":1}"#, false),
        Message::user("again"),
    ])
    .with_thinking(thinking)
    .with_server_tools(web_search());

    let plain = chat(Vendor::Kimi, "kimi-k3")
        .build_request_json(&history, false)
        .unwrap();
    assert!(plain.get("tools").is_none(), "builtin search is opt-in");

    let client = chat(Vendor::Kimi, "kimi-k3").with_options(ProviderOptions {
        kimi_builtin_web_search: true,
        ..Default::default()
    });
    let body = client.build_request_json(&history, false).unwrap();
    assert_eq!(
        body["thinking"],
        json!({ "type": "enabled", "keep": "all" })
    );
    assert_eq!(
        body["tools"],
        json!([{ "type": "builtin_function", "function": { "name": "$web_search" } }])
    );
    assert_eq!(body["messages"][1]["reasoning_content"], "");
    assert_eq!(
        body["messages"][1]["tool_calls"][0]["type"],
        "builtin_function"
    );
    assert_eq!(body["messages"][2]["name"], "$web_search");
}

#[tokio::test]
async fn kimi_formula_tools_and_fibers() {
    let mut server = Server::new_async().await;
    server
        .mock("GET", "/formulas/moonshot/web-search:latest/tools")
        .match_header("authorization", "Bearer k")
        .with_body(r#"{"object":"list","tools":[{"type":"function","function":{"name":"web_search","description":"d","parameters":{"type":"object"}}}]}"#)
        .create_async()
        .await;
    let fiber = server
        .mock("POST", "/formulas/moonshot/web-search:latest/fibers")
        .match_body(Matcher::Json(
            json!({ "name": "web_search", "arguments": "{\"query\":\"rust\"}" }),
        ))
        .with_body(r#"{"id":"fiber-1","status":"succeeded","context":{"encrypted_output":"----ENC----+/="}}"#)
        .create_async()
        .await;
    server
        .mock("POST", "/formulas/moonshot/fetch:latest/fibers")
        .with_body(r#"{"status":"succeeded","context":{"output":"page"}}"#)
        .create_async()
        .await;
    server
        .mock("POST", "/formulas/moonshot/rethink:latest/fibers")
        .with_body(r#"{"status":"failed","context":{"error":"boom"}}"#)
        .create_async()
        .await;

    let client = KimiFormulaClient::new("k").with_base_url(server.url());
    let tools = client
        .fetch_formula_tools("moonshot/web-search:latest")
        .await
        .unwrap();
    assert_eq!(tools[0].name, "web_search");
    assert_eq!(tools[0].parameters, json!({ "type": "object" }));

    let result = client
        .execute_formula_fiber(
            "moonshot/web-search:latest",
            "web_search",
            json!({ "query": "rust" }),
        )
        .await
        .unwrap();
    fiber.assert_async().await;
    assert!(result.encrypted);
    assert_eq!(result.output, "----ENC----+/=");

    let plain = client
        .execute_formula_fiber("moonshot/fetch:latest", "fetch", json!("{}"))
        .await
        .unwrap();
    assert_eq!((plain.output.as_str(), plain.encrypted), ("page", false));

    let failed = client
        .execute_formula_fiber("moonshot/rethink:latest", "rethink", json!({}))
        .await
        .unwrap_err();
    assert!(failed.to_string().contains("failed"), "{failed}");
    assert!(client.fetch_formula_tools("../files").await.is_err());
}

#[tokio::test]
async fn opencode_urls_and_identity_headers() {
    for (vendor, base) in [
        (Vendor::OpencodeZen, OPENCODE_ZEN_BASE_URL),
        (Vendor::OpencodeGo, OPENCODE_GO_BASE_URL),
    ] {
        assert_eq!(
            vendor.default_base_url(WireProtocol::OpenaiChat),
            Some(base)
        );
    }
    assert_eq!(OPENCODE_ZEN_BASE_URL, "https://opencode.ai/zen/v1");
    assert_eq!(OPENCODE_GO_BASE_URL, "https://opencode.ai/zen/go/v1");

    let mut server = Server::new_async().await;
    let mock = server
        .mock("POST", "/zen/go/v1/chat/completions")
        .match_header("authorization", "Bearer k")
        .match_header("x-opencode-session", "s")
        .match_header("x-opencode-project", "p")
        .match_header("x-opencode-client", "oort")
        .match_header("x-opencode-request", "r")
        .with_body(CHAT_OK)
        .create_async()
        .await;
    chat(Vendor::OpencodeGo, "glm-5")
        .with_base_url(format!("{}/zen/go/v1", server.url()))
        .with_identity(ClientIdentity {
            app_name: Some("oort".into()),
            session_id: Some("s".into()),
            project_id: Some("p".into()),
            request_id: Some("r".into()),
            ..Default::default()
        })
        .chat(ask())
        .await
        .unwrap();
    mock.assert_async().await;
}

#[tokio::test]
async fn opencode_dispatches_by_model_name() {
    let mut server = Server::new_async().await;
    let list = server
        .mock("GET", "/models")
        .with_body(r#"{"data":[{"id":"claude-sonnet"},{"id":"gpt-5"},{"id":"glm-5"}]}"#)
        .expect(1)
        .create_async()
        .await;
    let messages = server
        .mock("POST", "/v1/messages")
        .match_header("authorization", "Bearer k")
        .match_header("x-api-key", Matcher::Missing)
        .with_body(MESSAGES_OK)
        .create_async()
        .await;
    let responses = ok_mock(&mut server, "/responses", RESPONSES_OK).await;
    let completions = ok_mock(&mut server, "/chat/completions", CHAT_OK).await;

    let client =
        RoutedClient::new(Vendor::OpencodeZen, "k", "claude-sonnet").with_base_url(server.url());
    let claude = client.chat(ask()).await.unwrap();
    // Usage is reported the OpenAI way: cached tokens count as input.
    assert_eq!(claude.usage.unwrap().input_tokens, 100);
    client.chat(ask().with_model("gpt-5")).await.unwrap();
    client.chat(ask().with_model("glm-5")).await.unwrap();
    for mock in [list, messages, responses, completions] {
        mock.assert_async().await;
    }
}

#[tokio::test]
async fn command_code_routes_by_supported_endpoints() {
    let mut server = Server::new_async().await;
    server
        .mock("GET", "/models")
        .with_body(
            r#"{"data":[
                {"id":"zai/GLM-5.3-Flash","owned_by":"zai","supported_endpoints":["/messages"]},
                {"id":"claude-x","supported_endpoints":["/chat/completions","/messages"]},
                {"id":"typesafe/jev","supported_endpoints":["/systemone"]}
            ]}"#,
        )
        .create_async()
        .await;
    let messages = server
        .mock("POST", "/v1/messages")
        .match_header("authorization", "Bearer k")
        .match_header("x-cmd-zdr", "1")
        .with_body(MESSAGES_OK)
        .create_async()
        .await;
    let client = RoutedClient::new(Vendor::CommandCode, "k", "zai/GLM-5.3-Flash")
        .with_base_url(server.url())
        .with_options(ProviderOptions {
            zdr: true,
            ..Default::default()
        });

    let models = client.list_model_info().await.unwrap();
    assert_eq!(
        models[0].supported_endpoints,
        vec![WireProtocol::AnthropicMessages]
    );
    assert_eq!(models[0].owned_by.as_deref(), Some("zai"));
    assert_eq!(
        client.protocol_for("zai/GLM-5.3-Flash").unwrap(),
        WireProtocol::AnthropicMessages
    );
    assert_eq!(
        client.protocol_for("claude-x").unwrap(),
        WireProtocol::AnthropicMessages
    );
    assert!(matches!(
        client.protocol_for("typesafe/jev"),
        Err(Error::InvalidConfig(_))
    ));
    client.chat(ask()).await.unwrap();
    messages.assert_async().await;
}

#[test]
fn command_code_refuses_forbidden_server_tools() {
    let mcp = ServerToolConfig {
        remote_mcp: vec![RemoteMcpToolConfig::default()],
        ..Default::default()
    };
    let zdr = ProviderOptions {
        zdr: true,
        ..Default::default()
    };
    let refused = |result: Result<Value, Error>| {
        assert!(matches!(result, Err(Error::InvalidConfig(_))));
    };
    let base = chat(Vendor::CommandCode, "m");
    refused(base.build_request_json(&ask().with_server_tools(mcp.clone()), false));
    let strict = base.with_options(zdr.clone());
    refused(strict.build_request_json(&ask().with_server_tools(web_search()), false));
    refused(
        OpenAIResponsesClient::new("k", "m")
            .with_vendor(Vendor::CommandCode)
            .with_options(zdr.clone())
            .build_request_json(&ask().with_server_tools(web_search()), false),
    );
    refused(
        anthropic(Vendor::CommandCode, "m")
            .with_options(zdr)
            .build_request_json(&ask().with_server_tools(web_search()), false),
    );
    // Client tools and an empty server tool config are fine.
    assert!(
        strict
            .build_request_json(&ask().with_server_tools(Default::default()), false)
            .is_ok()
    );
}

#[tokio::test]
async fn command_code_zdr_rejection_is_explained() {
    let mut server = Server::new_async().await;
    let mock = server
        .mock("POST", "/chat/completions")
        .with_status(422)
        .with_body(r#"{"error":{"code":"cmd_zdr_no_providers","message":"none"}}"#)
        .expect(1)
        .create_async()
        .await;
    let err = chat(Vendor::CommandCode, "m")
        .with_base_url(server.url())
        .chat(ask())
        .await
        .unwrap_err();
    mock.assert_async().await;
    assert_eq!(err.status_code(), Some(422));
    assert!(err.to_string().contains("Zero Data Retention"), "{err}");
}

#[tokio::test]
async fn azure_urls_and_auth() {
    assert_eq!(
        azure_v1_base_url("res"),
        "https://res.openai.azure.com/openai/v1"
    );
    assert_eq!(
        azure_deployment_base_url("res", "dep"),
        "https://res.openai.azure.com/openai/deployments/dep"
    );
    let mut server = Server::new_async().await;
    let v1 = server
        .mock("POST", "/openai/v1/responses")
        .match_header("api-key", "k")
        .match_header("authorization", Matcher::Missing)
        .match_query(Matcher::Exact(String::new()))
        .with_body(RESPONSES_OK)
        .create_async()
        .await;
    let preview = server
        .mock("POST", "/openai/v1/responses")
        .match_header("authorization", "Bearer entra")
        .match_header("api-key", Matcher::Missing)
        .match_query(Matcher::UrlEncoded("api-version".into(), "preview".into()))
        .with_body(RESPONSES_OK)
        .create_async()
        .await;
    let legacy = server
        .mock("POST", "/openai/deployments/dep/chat/completions")
        .match_header("api-key", "k")
        .match_query(Matcher::UrlEncoded(
            "api-version".into(),
            "2024-10-21".into(),
        ))
        .with_body(CHAT_OK)
        .create_async()
        .await;
    let models = server
        .mock("GET", "/openai/models")
        .match_query(Matcher::UrlEncoded(
            "api-version".into(),
            "2024-10-21".into(),
        ))
        .with_body(r#"{"data":[{"id":"gpt-5"}]}"#)
        .create_async()
        .await;

    let responses = |key: &str| {
        OpenAIResponsesClient::new(key, "gpt-5")
            .with_vendor(Vendor::Azure)
            .with_base_url(format!("{}/openai/v1", server.url()))
    };
    responses("k").chat(ask()).await.unwrap();
    responses("entra")
        .with_options(ProviderOptions {
            auth: AuthStyle::Bearer,
            api_version: Some("preview".into()),
            ..Default::default()
        })
        .chat(ask())
        .await
        .unwrap();
    // The version may also be written into the base URL.
    let deployment = chat(Vendor::Azure, "dep").with_base_url(format!(
        "{}/openai/deployments/dep?api-version=2024-10-21",
        server.url()
    ));
    deployment.chat(ask()).await.unwrap();
    assert_eq!(deployment.list_models().await.unwrap(), vec!["gpt-5"]);
    for mock in [v1, preview, legacy, models] {
        mock.assert_async().await;
    }
}

#[test]
fn azure_tools_and_compaction() {
    let client = OpenAIResponsesClient::new("k", "gpt-5")
        .with_vendor(Vendor::Azure)
        .with_options(ProviderOptions {
            compact_threshold: Some(100_000),
            web_search_preview: true,
            ..Default::default()
        });
    let mut tools = web_search();
    tools.code_execution = true;
    tools.tool_search = true;
    tools.remote_mcp = vec![RemoteMcpToolConfig {
        server_url: "u".into(),
        server_label: "l".into(),
        require_approval: Some("never".into()),
        ..Default::default()
    }];
    let body = client
        .build_request_json(&ask().with_server_tools(tools), false)
        .unwrap();
    let kinds: Vec<&str> = body["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["type"].as_str().unwrap())
        .collect();
    assert_eq!(
        kinds,
        [
            "web_search_preview",
            "code_interpreter",
            "mcp",
            "tool_search"
        ]
    );
    assert_eq!(body["tools"][2]["require_approval"], "never");
    assert_eq!(
        body["context_management"],
        json!([{ "type": "compaction", "compact_threshold": 100000 }])
    );
}

#[tokio::test]
async fn workers_ai_url_and_extra_parameters() {
    assert_eq!(
        workers_ai_base_url("acc"),
        "https://api.cloudflare.com/client/v4/accounts/acc/ai/v1"
    );
    let mut server = Server::new_async().await;
    let mock = server
        .mock("POST", "/client/v4/accounts/acc/ai/v1/chat/completions")
        .match_header("authorization", "Bearer k")
        .match_body(Matcher::PartialJson(json!({
            "model": "@cf/meta/llama-4-scout-17b-16e-instruct",
            "lora": "adapter", "raw": true, "repetition_penalty": 1.5, "seed": 7
        })))
        .with_body(CHAT_OK)
        .create_async()
        .await;
    let client = chat(
        Vendor::CloudflareWorkersAi,
        "@cf/meta/llama-4-scout-17b-16e-instruct",
    )
    .with_base_url(format!("{}/client/v4/accounts/acc/ai/v1", server.url()))
    .with_extra_body(Some(
        json!({ "lora": "adapter", "raw": true, "repetition_penalty": 1.5 }),
    ));
    let request = ask()
        .with_server_tools(web_search())
        .with_extra_body(json!({ "seed": 7 }));
    assert!(
        client
            .build_request_json(&request, false)
            .unwrap()
            .get("tools")
            .is_none()
    );
    client.chat(request).await.unwrap();
    mock.assert_async().await;

    let listed = crate::models::parse_model_list(
        &json!({ "result": [{ "id": "uuid", "name": "@cf/meta/x" }] }),
    );
    assert_eq!(listed[0].id, "@cf/meta/x");
}

fn gateway(server: &ServerGuard) -> AiGatewayConfig {
    AiGatewayConfig {
        endpoint: Some(server.url()),
        gateway_token: Some("gw-token".into()),
        metadata: BTreeMap::from([("team".into(), json!("é"))]),
        cache_ttl: Some(60),
        skip_cache: true,
        cache_key: Some("ck".into()),
        collect_log: Some(false),
        custom_cost: Some(json!({ "per_token_in": 0.1 })),
        max_attempts: Some(3),
        retry_delay_ms: Some(100),
        backoff: Some("exponential".into()),
        request_timeout_ms: Some(5000),
        no_wholesale: true,
        ..AiGatewayConfig::new("acc", "gw")
    }
}

#[tokio::test]
async fn ai_gateway_wraps_a_client_with_byok() {
    let mut server = Server::new_async().await;
    let mock = server
        .mock("POST", "/v1/acc/gw/openai/chat/completions")
        .match_header("authorization", Matcher::Missing)
        .match_header("cf-aig-authorization", "Bearer gw-token")
        .match_header("cf-aig-metadata", "{\"team\":\"\\u00e9\",\"user\":\"u1\"}")
        .match_header("cf-aig-cache-ttl", "60")
        .match_header("cf-aig-skip-cache", "true")
        .match_header("cf-aig-cache-key", "ck")
        .match_header("cf-aig-collect-log", "false")
        .match_header("cf-aig-custom-cost", r#"{"per_token_in":0.1}"#)
        .match_header("cf-aig-max-attempts", "3")
        .match_header("cf-aig-retry-delay", "100")
        .match_header("cf-aig-backoff", "exponential")
        .match_header("cf-aig-request-timeout", "5000")
        .match_header("cf-aig-no-wholesale", "true")
        .with_header("cf-aig-cache-status", "HIT")
        .with_header("cf-aig-log-id", "log")
        .with_header("cf-aig-request-id", "req")
        .with_header("cf-aig-step", "0")
        .with_header("cf-aig-dlp", "none")
        .with_body(CHAT_OK)
        .create_async()
        .await;
    let client =
        CloudflareAiGatewayClient::new(OpenAIClient::new("", "gpt-5"), gateway(&server)).unwrap();
    assert!(client.last_response_meta().is_none());
    client
        .chat(ask().with_client_identity(ClientIdentity {
            metadata: BTreeMap::from([("user".into(), json!("u1"))]),
            ..Default::default()
        }))
        .await
        .unwrap();
    mock.assert_async().await;
    let meta = client.last_response_meta().unwrap();
    assert_eq!(meta.cache_status.as_deref(), Some("HIT"));
    assert_eq!(meta.log_id.as_deref(), Some("log"));
    assert_eq!(meta.request_id.as_deref(), Some("req"));
    assert_eq!(meta.step.as_deref(), Some("0"));
    assert_eq!(meta.dlp.as_deref(), Some("none"));
}

#[tokio::test]
async fn ai_gateway_native_paths_and_compat() {
    let mut server = Server::new_async().await;
    let messages = server
        .mock("POST", "/v1/acc/gw/anthropic/v1/messages")
        .match_header("x-api-key", Matcher::Missing)
        .with_body(MESSAGES_OK)
        .create_async()
        .await;
    let grok = ok_mock(&mut server, "/v1/acc/gw/grok/v1/responses", RESPONSES_OK).await;
    let azure = server
        .mock("POST", "/v1/acc/gw/azure-openai/res/dep/chat/completions")
        .match_query(Matcher::UrlEncoded("api-version".into(), "v".into()))
        .with_body(CHAT_OK)
        .create_async()
        .await;
    let compat = server
        .mock("POST", "/v1/acc/gw/compat/chat/completions")
        .match_body(Matcher::PartialJson(json!({ "model": "deepseek/chat" })))
        .with_body(CHAT_OK)
        .create_async()
        .await;
    let config = AiGatewayConfig {
        endpoint: Some(server.url()),
        ..AiGatewayConfig::new("acc", "gw")
    };

    CloudflareAiGatewayClient::new(AnthropicClient::new("", "claude"), config.clone())
        .unwrap()
        .chat(ask())
        .await
        .unwrap();
    CloudflareAiGatewayClient::new(xai(), config.clone())
        .unwrap()
        .chat(ask())
        .await
        .unwrap();
    let mut deployment = chat(Vendor::Azure, "dep")
        .with_base_url(azure_deployment_base_url("res", "dep"))
        .with_options(ProviderOptions {
            api_version: Some("v".into()),
            ..Default::default()
        });
    deployment.set_model("dep");
    CloudflareAiGatewayClient::new(deployment, config.clone())
        .unwrap()
        .chat(ask())
        .await
        .unwrap();
    let unified = config.clone().with_mode(AiGatewayMode::Compat);
    CloudflareAiGatewayClient::new(chat(Vendor::Deepseek, "chat"), unified.clone())
        .unwrap()
        .chat(ask())
        .await
        .unwrap();
    for mock in [messages, grok, azure, compat] {
        mock.assert_async().await;
    }

    assert!(CloudflareAiGatewayClient::new(xai(), unified).is_err());
    assert!(
        CloudflareAiGatewayClient::new(chat(Vendor::Kimi, "m"), config.clone()).is_err(),
        "no default slug"
    );
    assert!(
        CloudflareAiGatewayClient::new(
            chat(Vendor::Kimi, "m"),
            config.clone().with_upstream_slug("custom-kimi")
        )
        .is_ok()
    );
    assert!(CloudflareAiGatewayClient::new(GeminiClient::new("", "g"), config).is_ok());
}

#[tokio::test]
async fn openrouter_identity_headers() {
    let mut server = Server::new_async().await;
    let mock = server
        .mock("POST", "/chat/completions")
        .match_header("x-title", "Oort")
        .match_header("http-referer", "https://example.com")
        .with_body(CHAT_OK)
        .create_async()
        .await;
    chat(Vendor::Openrouter, "m")
        .with_base_url(server.url())
        .with_identity(ClientIdentity {
            app_name: Some("Oort".into()),
            app_url: Some("https://example.com".into()),
            ..Default::default()
        })
        .chat(ask())
        .await
        .unwrap();
    mock.assert_async().await;
}

#[tokio::test]
async fn routed_stream_reports_inclusive_usage() {
    let mut server = Server::new_async().await;
    let sse = concat!(
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"a\",\"usage\":{\"input_tokens\":5,\"cache_read_input_tokens\":95}}}\n\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":3}}\n\n",
        "data: {\"type\":\"message_stop\"}\n\n",
    );
    ok_mock(&mut server, "/v1/messages", sse).await;
    let client = RoutedClient::new(Vendor::OpencodeZen, "k", "claude")
        .with_base_url(server.url())
        .with_protocol(WireProtocol::AnthropicMessages);
    let events: Vec<_> = client.chat_stream(ask()).await.unwrap().collect().await;
    let usage = events
        .into_iter()
        .filter_map(|e| match e.unwrap() {
            StreamEvent::Usage(u) => Some(u),
            _ => None,
        })
        .next_back()
        .unwrap();
    assert_eq!((usage.input_tokens, usage.output_tokens), (100, 3));
}
