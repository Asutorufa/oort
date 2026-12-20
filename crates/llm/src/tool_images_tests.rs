//! Tool results that carry pictures (`ToolResult::images`): each wire format gets them in the
//! form it accepts, and text-only results keep their exact bytes.

use serde_json::{Value, json};

use crate::types::{
    ChatRequest, ContentPart, ImageSource, Message, Role, ToolCall, ToolResult, Vendor,
};
use crate::{AnthropicClient, GeminiClient, OpenAIClient, OpenAIResponsesClient};

fn png() -> ImageSource {
    ImageSource::Base64 {
        media_type: "image/png".into(),
        data: "iVBORw0K".into(),
    }
}

fn request(images: Vec<ImageSource>) -> ChatRequest {
    let call = ToolCall::new("call_1", "view_image", json!({ "path": "a.png" }));
    ChatRequest::new(vec![
        Message::user("what is in a.png?"),
        Message::new(Role::Assistant, vec![ContentPart::ToolCall(call)]),
        Message::new(
            Role::Tool,
            vec![ContentPart::ToolResult(ToolResult {
                images,
                ..ToolResult::ok("call_1", Some("view_image"), "a.png, 2×2 PNG")
            })],
        ),
    ])
}

#[test]
fn anthropic_tool_result_lists_text_then_images() {
    let client = AnthropicClient::new("k", "claude-x");
    let body = client
        .build_request_json(&request(vec![png()]), false)
        .unwrap();
    let result = &body["messages"][2]["content"][0];
    assert_eq!(result["type"], "tool_result");
    assert_eq!(
        result["content"],
        json!([
            { "type": "text", "text": "a.png, 2×2 PNG" },
            { "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": "iVBORw0K" } },
        ])
    );
    // Without pictures the content stays a plain string.
    let body = client.build_request_json(&request(vec![]), false).unwrap();
    assert_eq!(
        body["messages"][2]["content"][0]["content"],
        "a.png, 2×2 PNG"
    );
}

#[test]
fn responses_function_call_output_carries_input_images() {
    let client = OpenAIResponsesClient::new("k", "gpt-x").with_vendor(Vendor::Openai);
    let body = client
        .build_request_json(&request(vec![png()]), false)
        .unwrap();
    let out = body["input"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["type"] == "function_call_output")
        .unwrap();
    assert_eq!(
        out["output"],
        json!([
            { "type": "input_text", "text": "a.png, 2×2 PNG" },
            { "type": "input_image", "image_url": "data:image/png;base64,iVBORw0K", "detail": "auto" },
        ])
    );
}

#[test]
fn chat_completions_follow_tool_messages_with_a_user_image_message() {
    let client = OpenAIClient::new("k", "gpt-x").with_vendor(Vendor::Openai);
    let body = client
        .build_request_json(&request(vec![png()]), false)
        .unwrap();
    let msgs = body["messages"].as_array().unwrap();
    let tool = msgs.iter().position(|m| m["role"] == "tool").unwrap();
    assert_eq!(msgs[tool]["content"], "a.png, 2×2 PNG");
    let next = &msgs[tool + 1];
    assert_eq!(next["role"], "user");
    assert_eq!(next["content"][1]["type"], "image_url");
    assert_eq!(
        next["content"][1]["image_url"]["url"],
        "data:image/png;base64,iVBORw0K"
    );
    // No pictures: no extra message.
    let body = client.build_request_json(&request(vec![]), false).unwrap();
    assert_eq!(body["messages"].as_array().unwrap().len(), tool + 1);
}

#[test]
fn gemini_function_response_has_inline_parts() {
    let client = GeminiClient::new("k", "gemini-x");
    let web = ImageSource::Url {
        url: "https://example.com/a.png".into(),
    };
    let (_, body) = client
        .build_request_json(&request(vec![png(), web]))
        .unwrap();
    let parts = body["contents"][2]["parts"].as_array().unwrap();
    let fr = &parts[0]["functionResponse"];
    assert_eq!(
        fr["parts"],
        json!([{ "inlineData": { "mimeType": "image/png", "data": "iVBORw0K" } }])
    );
    assert_eq!(parts[1]["fileData"]["fileUri"], "https://example.com/a.png");
    let (_, body) = client.build_request_json(&request(vec![])).unwrap();
    assert_eq!(
        body["contents"][2]["parts"][0]["functionResponse"].get("parts"),
        None::<&Value>
    );
}

#[test]
fn unresolved_attachments_are_never_sent() {
    let att = ImageSource::Attachment {
        attachment_id: "att".into(),
        media_type: "image/png".into(),
        filename: None,
        width: None,
        height: None,
    };
    let client = AnthropicClient::new("k", "claude-x");
    let body = client
        .build_request_json(&request(vec![att]), false)
        .unwrap();
    assert_eq!(
        body["messages"][2]["content"][0]["content"],
        "a.png, 2×2 PNG"
    );
}

#[test]
fn extra_body_objects_merge_key_by_key() {
    let mut req = request(vec![]);
    req.temperature = Some(0.4);
    let client = GeminiClient::new("k", "gemini-x").with_extra_body(Some(serde_json::json!({
        "generationConfig": { "mediaResolution": "MEDIA_RESOLUTION_LOW" },
    })));
    let (_, body) = client.build_request_json(&req).unwrap();
    // The extra setting joins the body's generation settings instead of replacing them.
    assert_eq!(
        body["generationConfig"]["mediaResolution"],
        "MEDIA_RESOLUTION_LOW"
    );
    assert_eq!(
        body["generationConfig"]["temperature"]
            .as_f64()
            .map(|t| (t * 10.0).round()),
        Some(4.0)
    );

    let client = OpenAIResponsesClient::new("k", "gpt-x")
        .with_vendor(Vendor::Openai)
        .with_extra_body(Some(
            serde_json::json!({ "text": { "verbosity": "low" }, "service_tier": "flex" }),
        ));
    let body = client.build_request_json(&request(vec![]), false).unwrap();
    assert_eq!(body["text"]["verbosity"], "low");
    assert_eq!(body["service_tier"], "flex");
    // A scalar or array still replaces.
    let mut target = serde_json::json!({ "a": { "b": 1 }, "c": [1] });
    crate::openai_responses::merge_extra_body(
        &mut target,
        Some(&serde_json::json!({ "a": 2, "c": [3] })),
    );
    assert_eq!(target, serde_json::json!({ "a": 2, "c": [3] }));
}
