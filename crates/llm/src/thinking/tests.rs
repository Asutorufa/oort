use mockito::{Matcher, Mock, Server, ServerGuard};
use serde_json::json;

use super::*;
use crate::{
    AnthropicClient, ChatRequest, GeminiClient, LlmClient, Message, OpenAIClient,
    OpenAIResponsesClient,
};

fn support(levels: &[Level], none: bool, toggle: bool) -> Option<ThinkingSupport> {
    Some(ThinkingSupport {
        thinks: true,
        levels: levels.to_vec(),
        none,
        toggle,
    })
}

fn candidates(
    protocol: WireProtocol,
    vendor: Vendor,
    support: Option<ThinkingSupport>,
    config: &ThinkingConfig,
) -> Vec<Choice> {
    Offer::new(protocol, vendor, "m", support).candidates(config)
}

fn first(vendor: Vendor, support: Option<ThinkingSupport>, config: &ThinkingConfig) -> Choice {
    candidates(WireProtocol::OpenaiChat, vendor, support, config)[0]
}

#[test]
fn the_nearest_level_wins_and_ties_go_to_the_weaker_one() {
    use Level::*;
    let ask = |vendor, levels: &[Level], effort| {
        first(
            vendor,
            support(levels, false, false),
            &ThinkingConfig::with_effort(effort),
        )
    };
    let custom = Vendor::Custom;
    for (levels, effort, sent) in [
        (&[Low, Medium, High][..], ReasoningEffort::Max, High),
        (&[Low, Medium, High, Max], ReasoningEffort::XHigh, High),
        (&[Low, High, Max], ReasoningEffort::Medium, Low),
        (&[Medium, High, XHigh], ReasoningEffort::Low, Medium),
        (&[Minimal, High], ReasoningEffort::Low, Minimal),
    ] {
        assert_eq!(
            ask(custom, levels, effort),
            Choice::Level(sent),
            "{levels:?}"
        );
    }
    // Z.ai names what its levels stand for.
    let glm = &[Low, High, Max];
    assert_eq!(
        ask(Vendor::Zai, glm, ReasoningEffort::Medium),
        Choice::Level(High)
    );
    assert_eq!(
        ask(Vendor::Zai, glm, ReasoningEffort::XHigh),
        Choice::Level(Max)
    );
}

#[test]
fn off_is_said_the_way_the_model_takes_it() {
    use Level::*;
    let off = ThinkingConfig::disabled();
    let custom = Vendor::Custom;
    assert_eq!(
        first(custom, support(&[Low], true, true), &off),
        Choice::None
    );
    assert_eq!(
        first(custom, support(&[Low], false, true), &off),
        Choice::Off
    );
    assert_eq!(
        first(custom, support(&[Medium, High], false, false), &off),
        Choice::Level(Medium)
    );
    assert_eq!(
        first(custom, support(&[], false, false), &off),
        Choice::Omit
    );
    assert_eq!(first(custom, None, &off), Choice::Off);
    assert_eq!(
        first(Vendor::Openrouter, support(&[], false, true), &off),
        Choice::None
    );
    let gemini = candidates(WireProtocol::Gemini, Vendor::Gemini, None, &off);
    assert_eq!(gemini[..2], [Choice::Level(Minimal), Choice::Level(Low)]);
}

#[test]
fn a_model_that_does_not_think_is_not_asked_to() {
    let none = Some(ThinkingSupport::default());
    for config in [
        ThinkingConfig::disabled(),
        ThinkingConfig::with_effort(ReasoningEffort::High),
    ] {
        assert_eq!(first(Vendor::Custom, none.clone(), &config), Choice::Omit);
    }
}

/// `options (off, levels, switch)`, and what "max" and "off" become.
#[test]
fn a_user_is_offered_what_the_model_takes() {
    use ReasoningEffort::*;
    let asked = |vendor: Vendor, protocol, model: &str| {
        let options = ProviderOptions::default();
        let o = Endpoint {
            protocol,
            vendor,
            options: &options,
            base_url: "https://options.example",
            model,
        }
        .thinking_options();
        let sent = (o.sent(Some(Max)), o.sent(None));
        ((o.off, o.levels.clone(), o.switch), sent)
    };
    use ThinkingSent as Sent;
    let (claude, gemini) = (WireProtocol::AnthropicMessages, WireProtocol::Gemini);
    let budget = vec![Low, Medium, High];
    for (vendor, protocol, model, offered, sent) in [
        // Only a token budget, or levels that are sent as one.
        (
            Vendor::Anthropic,
            claude,
            "claude-haiku-4-5",
            (true, budget.clone(), false),
            (Sent::Level(High), Sent::Off),
        ),
        (
            Vendor::Gemini,
            gemini,
            "gemini-2.5-flash",
            (true, budget.clone(), false),
            (Sent::Level(High), Sent::Off),
        ),
        (
            Vendor::Gemini,
            gemini,
            "gemini-2.5-pro",
            (false, budget, false),
            (Sent::Level(High), Sent::Level(Low)),
        ),
        // Cannot be turned off.
        (
            Vendor::Gemini,
            gemini,
            "gemini-3.6-flash",
            (false, vec![Minimal, Low, Medium, High], false),
            (Sent::Level(High), Sent::Level(Minimal)),
        ),
        // Only a switch.
        (
            Vendor::Zai,
            WireProtocol::OpenaiChat,
            "glm-5",
            (true, vec![], true),
            (Sent::On, Sent::Off),
        ),
        (
            Vendor::Openai,
            WireProtocol::OpenaiResponses,
            "gpt-4o",
            (false, vec![], false),
            (Sent::Default, Sent::Default),
        ),
        // Not listed: all that the protocol can say.
        (
            Vendor::Gemini,
            gemini,
            "gemini-99",
            (false, vec![Minimal, Low, Medium, High, XHigh], false),
            (Sent::Level(XHigh), Sent::Level(Minimal)),
        ),
        (
            Vendor::Custom,
            WireProtocol::OpenaiChat,
            "my-model",
            (true, vec![Minimal, Low, Medium, High, XHigh, Max], false),
            (Sent::Level(Max), Sent::Off),
        ),
    ] {
        assert_eq!(asked(vendor, protocol, model), (offered, sent), "{model}");
    }
}

fn api_error(status: u16, body: Value) -> Error {
    Error::from_http_response(
        reqwest::StatusCode::from_u16(status).unwrap(),
        body.to_string(),
    )
}

#[test]
fn rejections_are_told_from_other_errors() {
    let message = |m: &str| json!({ "error": { "message": m, "type": "invalid_request_error" } });
    for (status, body, expected) in [
        (
            400,
            json!({ "error": { "message": "Unsupported value: 'max' is not supported with this model.",
                "param": "reasoning.effort", "code": "unsupported_value" } }),
            Rejection::Value,
        ),
        (
            400,
            message("\"thinking.type.disabled\" is not supported for this model."),
            Rejection::Value,
        ),
        (
            400,
            message("Thinking level MINIMAL is not supported for this model."),
            Rejection::Value,
        ),
        (
            400,
            message("Unrecognized request argument supplied: reasoning_effort"),
            Rejection::Parameter,
        ),
        // FastAPI: 422, and no message.
        (
            422,
            json!({ "detail": [{ "type": "literal_error", "loc": ["body", "reasoning_effort"],
                "msg": "Input should be 'low', 'medium' or 'high'", "input": "max" }] }),
            Rejection::Value,
        ),
    ] {
        assert_eq!(
            rejection(&api_error(status, body.clone())),
            Some(expected),
            "{body}"
        );
    }
    for (status, body) in [
        (
            400,
            message("`max_tokens` must be greater than `thinking.budget_tokens`."),
        ),
        (
            400,
            message("messages.1.content.0: Invalid `signature` in `thinking` block"),
        ),
        (
            400,
            message("prompt is too long: 210000 tokens > 200000 maximum"),
        ),
        (400, message("tools.0.input_schema: invalid JSON schema")),
        (
            400,
            message("Thinking may not be enabled when tool_choice forces tool use."),
        ),
        (
            429,
            message("reasoning effort max is not supported on your plan"),
        ),
        (500, message("reasoning_effort is not supported")),
        // The conversation, quoted by a validation error, is not about the request.
        (
            422,
            json!({ "detail": [{ "type": "missing", "loc": ["body", "messages", 0, "name"],
                "msg": "Field required", "input": "reasoning_effort is not supported" }] }),
        ),
    ] {
        assert_eq!(rejection(&api_error(status, body.clone())), None, "{body}");
    }
}

fn ask(effort: ReasoningEffort) -> ChatRequest {
    ChatRequest::new(vec![Message::user("hi")]).with_thinking(ThinkingConfig::with_effort(effort))
}

async fn on(server: &mut ServerGuard, path: &str, part: Value, answer: Result<&str, &str>) -> Mock {
    let (status, body) = match answer {
        Ok(body) => (200, body.to_string()),
        Err(message) => (400, json!({ "error": { "message": message } }).to_string()),
    };
    server
        .mock("POST", path)
        .match_body(Matcher::PartialJson(part))
        .with_status(status)
        .with_body(body)
        .expect(1)
        .create_async()
        .await
}

const CHAT: &str = r#"{"choices":[{"message":{"role":"assistant","content":"ok"}}]}"#;

#[tokio::test]
async fn an_unlisted_model_steps_down_and_remembers() {
    let mut server = Server::new_async().await;
    let path = "/chat/completions";
    let no = "reasoning_effort: this value is not supported";
    let max = on(
        &mut server,
        path,
        json!({ "reasoning_effort": "max" }),
        Err(no),
    )
    .await;
    let xhigh = on(
        &mut server,
        path,
        json!({ "reasoning_effort": "xhigh" }),
        Err(no),
    )
    .await;
    let high = on(
        &mut server,
        path,
        json!({ "reasoning_effort": "high" }),
        Ok(CHAT),
    )
    .await
    .expect(2);
    let new = || {
        OpenAIClient::new("k", "steps-down")
            .with_vendor(Vendor::Custom)
            .with_base_url(server.url())
    };
    // Before anything was refused.
    assert_eq!(new().thinking_options().levels.len(), 6);
    new().chat(ask(ReasoningEffort::Max)).await.unwrap();
    let left = new().thinking_options();
    assert_eq!(
        left.sent(Some(ReasoningEffort::Max)),
        ThinkingSent::Level(ReasoningEffort::High)
    );
    assert_eq!(left.levels.len(), 4);
    // Another client of the same endpoint and model goes straight to what works.
    new().chat(ask(ReasoningEffort::Max)).await.unwrap();
    for mock in [max, xhigh, high] {
        mock.assert_async().await;
    }
}

#[tokio::test]
async fn a_stream_first_tells_of_the_change() {
    let mut server = Server::new_async().await;
    let path = "/chat/completions";
    let max = json!({ "reasoning_effort": "max" });
    on(&mut server, path, max, Err("invalid reasoning_effort")).await;
    let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\ndata: [DONE]\n\n";
    let xhigh = json!({ "reasoning_effort": "xhigh" });
    on(&mut server, path, xhigh, Ok(sse)).await.expect(2);
    let client = OpenAIClient::new("k", "tells")
        .with_vendor(Vendor::Custom)
        .with_base_url(server.url());
    let mut first = client.chat_stream(ask(ReasoningEffort::Max)).await.unwrap();
    assert_eq!(
        first.next().await.unwrap().unwrap(),
        StreamEvent::ThinkingAdjusted {
            asked: "max".into(),
            sent: "xhigh".into()
        }
    );
    // Only once.
    let mut second = client.chat_stream(ask(ReasoningEffort::Max)).await.unwrap();
    let event = second.next().await.unwrap().unwrap();
    assert!(
        !matches!(event, StreamEvent::ThinkingAdjusted { .. }),
        "{event:?}"
    );
}

#[tokio::test]
async fn off_steps_up_to_the_least_thinking() {
    let mut server = Server::new_async().await;
    let path = "/v1/messages";
    let off = on(
        &mut server,
        path,
        json!({ "thinking": { "type": "disabled" } }),
        Err("\"thinking.type.disabled\" is not supported for this model."),
    )
    .await;
    let low = on(
        &mut server,
        path,
        json!({ "thinking": { "type": "adaptive" }, "output_config": { "effort": "low" } }),
        Ok(r#"{"content":[{"type":"text","text":"ok"}],"stop_reason":"end_turn"}"#),
    )
    .await;
    let client = AnthropicClient::new("k", "claude-saga-9").with_base_url(server.url());
    let mut request = ask(ReasoningEffort::Low);
    request.thinking = Some(ThinkingConfig::disabled());
    client.chat(request).await.unwrap();
    off.assert_async().await;
    low.assert_async().await;
}

#[tokio::test]
async fn gemini_steps_up_from_minimal() {
    let mut server = Server::new_async().await;
    let path = "/models/gemini-9-pro:generateContent";
    let level =
        |l: &str| json!({ "generationConfig": { "thinkingConfig": { "thinkingLevel": l } } });
    let minimal = on(
        &mut server,
        path,
        level("MINIMAL"),
        Err("Thinking level MINIMAL is not supported for this model."),
    )
    .await;
    let answer = r#"{"candidates":[{"content":{"role":"model","parts":[{"text":"ok"}]},"finishReason":"STOP"}]}"#;
    let low = on(&mut server, path, level("LOW"), Ok(answer)).await;
    let mut request = ask(ReasoningEffort::Low);
    request.thinking = Some(ThinkingConfig::disabled());
    GeminiClient::new("k", "gemini-9-pro")
        .with_base_url(server.url())
        .chat(request)
        .await
        .unwrap();
    minimal.assert_async().await;
    low.assert_async().await;
}

/// The parameter itself is refused: it is left out, not tried with every level.
#[tokio::test]
async fn a_server_without_the_parameter_is_asked_without_it() {
    let mut server = Server::new_async().await;
    let path = "/chat/completions";
    let with = on(
        &mut server,
        path,
        json!({ "reasoning_effort": "high" }),
        Err("Unrecognized request argument supplied: reasoning_effort"),
    )
    .await;
    let without = server
        .mock("POST", path)
        .match_request(|r| !r.utf8_lossy_body().unwrap().contains("reasoning_effort"))
        .with_body(CHAT)
        .expect(1)
        .create_async()
        .await;
    OpenAIClient::new("k", "no-parameter")
        .with_vendor(Vendor::Custom)
        .with_base_url(server.url())
        .chat(ask(ReasoningEffort::High))
        .await
        .unwrap();
    with.assert_async().await;
    without.assert_async().await;
}

#[tokio::test]
async fn other_errors_and_a_value_from_extra_body_are_not_retried() {
    let mut server = Server::new_async().await;
    let path = "/responses";
    let long = on(&mut server, path, json!({}), Err("context length exceeded")).await;
    let client = OpenAIResponsesClient::new("k", "not-retried").with_base_url(server.url());
    client.chat(ask(ReasoningEffort::High)).await.unwrap_err();
    long.assert_async().await;

    server.reset();
    let fixed = json!({ "reasoning": { "effort": "ultra", "summary": "auto" } });
    let refused = on(
        &mut server,
        path,
        fixed.clone(),
        Err("reasoning.effort: 'ultra' is not a valid value"),
    )
    .await;
    let client = client.with_extra_body(Some(fixed));
    client.chat(ask(ReasoningEffort::High)).await.unwrap_err();
    refused.assert_async().await;
    // Nor is the level held against the model.
    let plan = client.thinking(&ask(ReasoningEffort::High)).unwrap();
    assert_eq!(plan.choice(), Choice::Level(Level::High));
}
