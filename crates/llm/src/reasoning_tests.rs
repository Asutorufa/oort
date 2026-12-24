//! Thinking-level mapping per provider, and the sampling parameters each one refuses alongside it.

use serde_json::{Value, json};

use crate::{
    AnthropicClient, ChatRequest, GeminiClient, LlmClient, Message, OpenAIClient,
    OpenAIResponsesClient, ReasoningEffort, ThinkingConfig, Vendor, collect_stream,
};

fn req(thinking: Option<ThinkingConfig>) -> ChatRequest {
    let mut r = ChatRequest::new(vec![Message::user("hi")]).with_temperature(0.3);
    r.top_p = Some(0.5);
    r.top_k = Some(20);
    r.thinking = thinking;
    r
}

fn body<T: serde::Serialize>(b: T) -> Value {
    serde_json::to_value(b).unwrap()
}

#[test]
fn anthropic_maps_effort_to_a_budget_and_drops_sampling_params() {
    let c = AnthropicClient::new("k", "claude-opus-4-5");
    let b = body(
        c.build_request_body(
            &req(Some(ThinkingConfig::with_effort(ReasoningEffort::Medium))),
            false,
        )
        .unwrap(),
    );
    assert_eq!(
        b["thinking"],
        json!({ "type": "enabled", "budget_tokens": 10240 })
    );
    assert!(
        b.get("temperature").is_none() && b.get("top_k").is_none() && b.get("top_p").is_none(),
        "{b}"
    );
    assert!(b["max_tokens"].as_u64().unwrap() > 10240);

    // A max_tokens at or below the budget is raised above it.
    let mut r = req(Some(ThinkingConfig::with_effort(ReasoningEffort::High)));
    r.max_tokens = Some(2000);
    let b = body(c.build_request_body(&r, false).unwrap());
    assert!(b["max_tokens"].as_u64().unwrap() > 24576);

    // Off / unset keep the sampling parameters.
    let b = body(
        c.build_request_body(&req(Some(ThinkingConfig::default())), false)
            .unwrap(),
    );
    assert_eq!(b["thinking"], json!({ "type": "disabled" }));
    assert!((b["temperature"].as_f64().unwrap() - 0.3).abs() < 1e-6);
    let b = body(c.build_request_body(&req(None), false).unwrap());
    assert!(b.get("thinking").is_none() && b.get("temperature").is_some());
}

#[test]
fn openai_sends_reasoning_effort_without_temperature() {
    let c = OpenAIClient::new("k", "o-model");
    let b = body(
        c.build_request_body(
            &req(Some(ThinkingConfig::with_effort(ReasoningEffort::Low))),
            false,
        )
        .unwrap(),
    );
    assert_eq!(b["reasoning_effort"], "low");
    assert!(
        b.get("temperature").is_none() && b.get("top_p").is_none(),
        "{b}"
    );
    let b = body(
        c.build_request_body(&req(Some(ThinkingConfig::default())), false)
            .unwrap(),
    );
    assert!(b.get("reasoning_effort").is_none() && b.get("temperature").is_some());

    let c = OpenAIResponsesClient::new("k", "gpt-x");
    let b = body(
        c.build_request_body(
            &req(Some(ThinkingConfig::with_effort(ReasoningEffort::High))),
            false,
        )
        .unwrap(),
    );
    assert_eq!(b["reasoning"]["effort"], "high");
    assert!(b.get("temperature").is_none(), "{b}");
}

#[test]
fn deepseek_responses_turns_thinking_off_explicitly() {
    let build = |vendor, thinking| {
        let c = OpenAIResponsesClient::new("k", "m").with_vendor(vendor);
        body(c.build_request_body(&req(thinking), false).unwrap())
    };
    let off = Some(ThinkingConfig::disabled());
    let b = build(Vendor::Deepseek, off.clone());
    assert_eq!(b["reasoning"], json!({ "effort": "none" }));
    assert!(b.get("temperature").is_some(), "{b}");
    assert!(build(Vendor::Deepseek, None).get("reasoning").is_none());
    assert!(build(Vendor::Openai, off).get("reasoning").is_none());
}

#[tokio::test]
async fn an_incomplete_responses_stream_names_its_reason() {
    let mut server = mockito::Server::new_async().await;
    server
        .mock("POST", "/responses")
        .with_header("content-type", "text/event-stream")
        .with_body("data: {\"type\":\"response.incomplete\",\"response\":{\"error\":null,\"incomplete_details\":{\"reason\":\"max_output_tokens\"}}}\n\n")
        .create_async()
        .await;
    let c = OpenAIResponsesClient::new("k", "m").with_base_url(server.url());
    let error = collect_stream(c.chat_stream(req(None)).await.unwrap())
        .await
        .unwrap_err();
    assert!(error.to_string().contains("max_output_tokens"), "{error}");
}

#[test]
fn gemini_uses_budgets_for_2x_and_levels_for_later_models() {
    let cfg = |model: &str, t: ThinkingConfig| {
        body(
            GeminiClient::new("k", model)
                .build_request_body(&req(Some(t)))
                .unwrap()
                .1,
        )["generationConfig"]["thinkingConfig"]
            .clone()
    };
    let e = |x| ThinkingConfig::with_effort(x);
    assert_eq!(
        cfg("gemini-2.5-flash", e(ReasoningEffort::Medium))["thinkingBudget"],
        8192
    );
    assert!(
        cfg("gemini-2.5-flash", e(ReasoningEffort::Medium))
            .get("thinkingLevel")
            .is_none()
    );
    assert_eq!(
        cfg("gemini-2.5-flash", ThinkingConfig::default())["thinkingBudget"],
        0
    );
    // 2.5 Pro cannot disable thinking: lowest budget instead.
    assert_eq!(
        cfg("gemini-2.5-pro", ThinkingConfig::default())["thinkingBudget"],
        128
    );
    assert_eq!(
        cfg("gemini-3.1-pro-preview", e(ReasoningEffort::High))["thinkingLevel"],
        "HIGH"
    );
    assert!(
        cfg("gemini-3.1-pro-preview", e(ReasoningEffort::High))
            .get("thinkingBudget")
            .is_none()
    );
    // Not listed: what was asked for, and the least there may be for "off".
    assert_eq!(
        cfg("gemini-9-flash", e(ReasoningEffort::XHigh))["thinkingLevel"],
        "XHIGH"
    );
    assert_eq!(
        cfg("gemini-9-flash", ThinkingConfig::default())["thinkingLevel"],
        "MINIMAL"
    );
    for (model, top, off) in [
        ("gemini-4-neon", "XHIGH", "LOW"),
        ("models/gemini-4-hydrogen", "XHIGH", "LOW"),
        ("gemini-helium", "XHIGH", "MINIMAL"),
        ("gemini-4-carbon", "HIGH", "LOW"),
        ("gemini-3.8-flash", "HIGH", "LOW"),
        ("gemini-3.7-flash", "HIGH", "LOW"),
        ("gemini-3.6-flash", "HIGH", "MINIMAL"),
        ("gemini-3.1-pro-preview", "HIGH", "LOW"),
    ] {
        let level = |t| cfg(model, t)["thinkingLevel"].clone();
        assert_eq!(level(e(ReasoningEffort::High)), "HIGH", "{model}");
        assert_eq!(level(e(ReasoningEffort::XHigh)), top, "{model}");
        assert_eq!(level(e(ReasoningEffort::Max)), top, "{model}");
        assert_eq!(level(ThinkingConfig::default()), off, "{model}");
    }
}

#[test]
fn newer_claude_models_get_an_effort_level_instead_of_a_budget() {
    let build = |model: &str, thinking| {
        let mut r = req(Some(thinking));
        r.top_p = Some(0.99);
        let c = AnthropicClient::new("k", model);
        body(c.build_request_body(&r, false).unwrap())
    };
    let level = ThinkingConfig::with_effort;
    let b = build("claude-opus-5-6", level(ReasoningEffort::XHigh));
    assert_eq!(
        b["thinking"],
        json!({ "type": "adaptive", "display": "summarized" })
    );
    assert_eq!(b["output_config"], json!({ "effort": "xhigh" }));
    assert!(b["max_tokens"].as_u64().unwrap() > 32_768);
    for gone in ["temperature", "top_p", "top_k"] {
        assert!(b.get(gone).is_none(), "{b}");
    }
    let b = build("claude-opus-4-6", level(ReasoningEffort::Max));
    assert_eq!(b["output_config"], json!({ "effort": "max" }));
    let b = build("claude-opus-4-6", level(ReasoningEffort::XHigh));
    assert_eq!(b["output_config"], json!({ "effort": "high" }));

    // Off: the least there is for those that always think.
    let b = build("claude-opus-5-6", ThinkingConfig::default());
    assert_eq!(b["thinking"]["type"], "adaptive");
    assert_eq!(b["output_config"], json!({ "effort": "low" }));
    let b = build("claude-haiku-5-5", ThinkingConfig::default());
    assert_eq!(b["thinking"], json!({ "type": "disabled" }));
    assert!(b.get("output_config").is_none());
}

#[test]
fn openai_models_get_the_nearest_level_they_have() {
    let effort = |model: &str, thinking: ThinkingConfig| {
        let c = OpenAIResponsesClient::new("k", model);
        let b = body(c.build_request_body(&req(Some(thinking)), false).unwrap());
        let level = b["reasoning"]["effort"].clone();
        // Sampling parameters are only taken by a model that does not think.
        assert_eq!(
            b.get("temperature").is_some(),
            level.is_null() || level == "none",
            "{b}"
        );
        level
    };
    let level = ThinkingConfig::with_effort;
    assert_eq!(effort("gpt-6.2-sol", level(ReasoningEffort::Max)), "max");
    assert_eq!(effort("gpt-5.4", level(ReasoningEffort::Max)), "xhigh");
    assert_eq!(effort("gpt-5.5-pro", level(ReasoningEffort::Low)), "medium");
    assert_eq!(effort("gpt-5.4", ThinkingConfig::disabled()), "none");
    // Always think: the least they have.
    assert_eq!(effort("gpt-6.2-sol", ThinkingConfig::disabled()), "low");
    assert_eq!(effort("gpt-5.5-pro", ThinkingConfig::disabled()), "medium");
    // Does not think, whatever was asked for.
    assert!(effort("gpt-4o", level(ReasoningEffort::High)).is_null());
}
