//! Vendor presets, server tools, headers, mixed-API routing and AI Gateway (no network beyond a
//! local mock server).

use std::collections::BTreeMap;

use mockito::{Server, ServerGuard};
use serde_json::json;

use crate::vendor::ZAI_CN_BASE_URL;
use crate::{
    AnthropicClient, ChatRequest, ClientIdentity, Error, FileSearchToolConfig, LlmClient, Message,
    OpenAIClient, OpenAIResponsesClient, PromptCacheConfig, ProviderOptions, ReasoningEffort,
    RemoteMcpToolConfig, RetrievalToolConfig, ServerToolConfig, ServiceTier, ThinkingConfig, Usage,
    Vendor, WebSearchToolConfig, XSearchToolConfig, collect_stream,
};

pub(super) const CHAT_OK: &str = r#"{"id":"c","model":"m","choices":[{"message":{"role":"assistant","content":"hi"},"finish_reason":"stop"}]}"#;
pub(super) const RESPONSES_OK: &str = r#"{"id":"r","status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"hi"}]}]}"#;
pub(super) const MESSAGES_OK: &str = r#"{"id":"a","content":[{"type":"text","text":"hi"}],"stop_reason":"end_turn","usage":{"input_tokens":10,"output_tokens":2,"cache_read_input_tokens":90}}"#;

pub(super) fn ask() -> ChatRequest {
    ChatRequest::new(vec![Message::user("hello")])
}

pub(super) fn web_search() -> ServerToolConfig {
    ServerToolConfig {
        web_search: Some(WebSearchToolConfig {
            enabled: true,
            ..Default::default()
        }),
        ..Default::default()
    }
}

pub(super) fn chat(vendor: Vendor, model: &str) -> OpenAIClient {
    OpenAIClient::new("k", model).with_vendor(vendor)
}

pub(super) fn anthropic(vendor: Vendor, model: &str) -> AnthropicClient {
    AnthropicClient::new("k", model).with_vendor(vendor)
}

pub(super) async fn ok_mock(server: &mut ServerGuard, path: &str, body: &str) -> mockito::Mock {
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

    // It has a switch, but no levels.
    let b = body("glm-5", ThinkingConfig::with_effort(ReasoningEffort::High));
    assert_eq!(b["thinking"], json!({ "type": "enabled" }));
    assert!(b.get("reasoning_effort").is_none());

    let mut t = ThinkingConfig::with_effort(ReasoningEffort::Medium);
    t.preserve_history = Some(true);
    let b = body("glm-5.3", t);
    assert_eq!(
        b["thinking"],
        json!({ "type": "enabled", "clear_thinking": false })
    );
    assert_eq!(b["reasoning_effort"], "high");
    let b = body(
        "glm-5.3",
        ThinkingConfig::with_effort(ReasoningEffort::XHigh),
    );
    assert_eq!(b["reasoning_effort"], "max");

    // The Anthropic-compatible Coding Plan endpoint has the same guard.
    let b = anthropic(Vendor::Zai, "glm-5.3")
        .build_request_json(&ask().with_thinking(ThinkingConfig::disabled()), false)
        .unwrap();
    assert_eq!(b["thinking"]["type"], "enabled");
}

pub(super) fn xai() -> OpenAIResponsesClient {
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
        .with_model("MiniMax-M4")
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
        "MiniMax-M4",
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

mod more_vendors;
