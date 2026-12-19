use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::*;
#[derive(Debug, Serialize)]
pub(super) struct ResponsesReasoningConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) effort: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) summary: Option<&'static str>,
}

#[derive(Debug, Deserialize)]
pub(super) struct ResponsesApiResponse {
    pub(super) id: Option<String>,
    pub(super) model: Option<String>,
    pub(super) status: Option<String>,
    pub(super) error: Option<Value>,
    pub(super) incomplete_details: Option<ResponsesIncompleteDetails>,
    #[serde(default)]
    pub(super) output: Vec<Value>,
    pub(super) usage: Option<ResponsesUsage>,
    pub(super) title: Option<Value>,
}

#[derive(Debug, Deserialize)]
pub(super) struct ResponsesIncompleteDetails {
    pub(super) reason: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(super) struct ResponsesContentPart {
    #[serde(rename = "type", default)]
    pub(super) part_type: String,
    #[serde(default)]
    pub(super) text: String,
    #[serde(default)]
    pub(super) annotations: Vec<Value>,
}

#[derive(Debug, Deserialize)]
pub(super) struct ResponsesUsage {
    #[serde(default)]
    pub(super) input_tokens: u64,
    #[serde(default)]
    pub(super) output_tokens: u64,
    pub(super) total_tokens: Option<u64>,
    pub(super) input_tokens_details: Option<ResponsesInputTokensDetails>,
    pub(super) output_tokens_details: Option<ResponsesOutputTokensDetails>,
    #[serde(alias = "server_side_tool_usage")]
    pub(super) server_side_tool_usage_details: Option<Value>,
}

#[derive(Debug, Deserialize)]
pub(super) struct ResponsesInputTokensDetails {
    pub(super) cached_tokens: Option<u64>,
}

#[derive(Debug, Deserialize)]
pub(super) struct ResponsesOutputTokensDetails {
    pub(super) reasoning_tokens: Option<u64>,
}

// --- Helpers ---

/// Merges a provider's / request's extra body into the request body. Objects merge key by key
/// (an extra `generationConfig.mediaResolution` or `text.verbosity` keeps the body's other
/// settings there); anything else replaces the body's value.
pub(crate) fn merge_extra_body(target: &mut Value, extra: Option<&Value>) {
    if let (Some(dst), Some(Value::Object(src))) = (target.as_object_mut(), extra) {
        for (k, v) in src {
            match (dst.get_mut(k), v) {
                (Some(existing @ Value::Object(_)), Value::Object(_)) => {
                    merge_extra_body(existing, Some(v))
                }
                _ => {
                    dst.insert(k.clone(), v.clone());
                }
            }
        }
    }
}

pub(super) fn append_responses_server_tools(
    vendor: Vendor,
    options: &ProviderOptions,
    st: &ServerToolConfig,
    out: &mut Vec<Value>,
) -> Result<(), Error> {
    match vendor {
        Vendor::Deepseek => {
            if st.web_search_enabled() {
                out.push(json!({ "type": "deepseek_web_search" }));
            }
            if st.url_context {
                out.push(json!({ "type": "deepseek_read_url" }));
            }
        }
        Vendor::Openrouter => {
            if st.web_search_enabled() {
                out.push(json!({ "type": "openrouter:web_search" }));
            }
            if st.url_context {
                out.push(json!({ "type": "openrouter:web_fetch" }));
            }
        }
        Vendor::Qwen => {
            if st.web_search_enabled() {
                out.push(json!({ "type": "web_search" }));
            }
            if st.url_context {
                out.push(json!({ "type": "web_extractor" }));
            }
            if st.code_execution {
                out.push(json!({ "type": "code_interpreter" }));
            }
        }
        Vendor::Xai => {
            if let Some(ws) = st.web_search.as_ref().filter(|w| w.enabled) {
                let mut tool = json!({ "type": "web_search" });
                if !ws.allowed_domains.is_empty() {
                    tool["allowed_domains"] = json!(ws.allowed_domains);
                }
                if !ws.blocked_domains.is_empty() {
                    tool["excluded_domains"] = json!(ws.blocked_domains);
                }
                if let Some(images) = ws.enable_image_understanding {
                    tool["enable_image_understanding"] = json!(images);
                }
                out.push(tool);
            }
            if let Some(x) = st.x_search.as_ref().filter(|x| x.enabled) {
                let (allowed, excluded) = x.normalized_handles()?;
                let mut tool = json!({ "type": "x_search" });
                if !allowed.is_empty() {
                    tool["allowed_x_handles"] = json!(allowed);
                }
                if !excluded.is_empty() {
                    tool["excluded_x_handles"] = json!(excluded);
                }
                if let Some(date) = &x.from_date {
                    tool["from_date"] = json!(date);
                }
                if let Some(date) = &x.to_date {
                    tool["to_date"] = json!(date);
                }
                out.push(tool);
            }
            if st.code_execution {
                out.push(json!({ "type": "code_execution" }));
            }
            append_file_search(st, out);
            append_remote_mcp(st, false, out);
        }
        Vendor::Openai
        | Vendor::Custom
        | Vendor::Azure
        | Vendor::OpencodeZen
        | Vendor::OpencodeGo
        | Vendor::CommandCode => {
            if let Some(ws) = &st.web_search
                && ws.enabled
            {
                let kind = if vendor == Vendor::Azure && options.web_search_preview {
                    "web_search_preview"
                } else {
                    "web_search"
                };
                let mut tool = json!({ "type": kind });
                if !ws.allowed_domains.is_empty() {
                    tool["filters"] = json!({ "allowed_domains": ws.allowed_domains });
                }
                out.push(tool);
            }
            if st.code_execution {
                out.push(json!({
                    "type": "code_interpreter",
                    "container": { "type": "auto" }
                }));
            }
            append_file_search(st, out);
            append_remote_mcp(st, true, out);
            if st.tool_search {
                out.push(json!({ "type": "tool_search" }));
            }
        }
        Vendor::Zai => {
            if st.web_search_enabled() {
                out.push(json!({ "type": "web_search" }));
            }
        }
        Vendor::Anthropic
        | Vendor::Gemini
        | Vendor::Ollama
        | Vendor::Minimax
        | Vendor::Kimi
        | Vendor::CloudflareWorkersAi => {
            if !st.is_empty() {
                tracing::warn!(
                    vendor = vendor.as_str(),
                    "server tools are not available on the Responses API; ignored"
                );
            }
        }
    }
    Ok(())
}

pub(super) fn append_file_search(st: &ServerToolConfig, out: &mut Vec<Value>) {
    if let Some(fs) = &st.file_search
        && fs.enabled
        && !fs.vector_store_ids.is_empty()
    {
        let mut tool = json!({
            "type": "file_search",
            "vector_store_ids": fs.vector_store_ids
        });
        if let Some(max) = fs.max_num_results {
            tool["max_num_results"] = json!(max);
        }
        out.push(tool);
    }
}

pub(super) fn append_remote_mcp(st: &ServerToolConfig, approvals: bool, out: &mut Vec<Value>) {
    for mcp in &st.remote_mcp {
        let mut tool = json!({
            "type": "mcp",
            "server_url": mcp.server_url,
            "server_label": mcp.server_label,
        });
        if !mcp.allowed_tools.is_empty() {
            tool["allowed_tools"] = json!(mcp.allowed_tools);
        }
        if let Some(authorization) = &mcp.authorization {
            tool["authorization"] = json!(authorization);
        }
        if !mcp.headers.is_empty() {
            tool["headers"] = json!(mcp.headers);
        }
        if let Some(policy) = mcp.require_approval.as_ref().filter(|_| approvals) {
            tool["require_approval"] = json!(policy);
        }
        out.push(tool);
    }
}

pub(super) fn is_responses_server_tool_item_type(t: &str) -> bool {
    matches!(
        t,
        "web_search_call"
            | "code_interpreter_call"
            | "file_search_call"
            | "deepseek_web_search_call"
            | "deepseek_read_url_call"
            | "web_extractor_call"
            | "x_search_call"
            | "code_execution_call"
            | "mcp_call"
            | "mcp_list_tools"
            | "tool_search_call"
    )
}

pub(super) fn parse_responses_server_tool_item(
    item: &Value,
) -> Option<(ContentPart, Option<ContentPart>)> {
    let item_type = item.get("type").and_then(Value::as_str)?;
    if !is_responses_server_tool_item_type(item_type) {
        return None;
    }
    let id = item
        .get("id")
        .or_else(|| item.get("call_id"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let action = item
        .pointer("/action/type")
        .and_then(Value::as_str)
        .or_else(|| item.get("action").and_then(Value::as_str))
        .map(ToString::to_string);
    let input = item
        .get("action")
        .cloned()
        .or_else(|| item.get("code").cloned().map(|c| json!({ "code": c })))
        .or_else(|| {
            item.get("queries")
                .cloned()
                .map(|q| json!({ "queries": q }))
        })
        .unwrap_or_else(|| json!({}));
    let use_block = ContentPart::ServerToolUse {
        id: id.clone(),
        name: item_type.to_string(),
        action,
        input,
        raw_provider_payload: Some(item.clone()),
    };
    let status = item.get("status").and_then(Value::as_str).unwrap_or("");
    let res_block = if status == "completed"
        || status == "failed"
        || item.get("results").is_some()
        || item.get("outputs").is_some()
    {
        let summary = if let Some(results) = item.get("results").and_then(Value::as_array) {
            format!("{} results", results.len())
        } else if let Some(outputs) = item.get("outputs").and_then(Value::as_array) {
            format!("{} outputs", outputs.len())
        } else if !status.is_empty() {
            status.to_string()
        } else {
            "completed".to_string()
        };
        Some(ContentPart::ServerToolResult {
            tool_use_id: id,
            name: item_type.to_string(),
            summary,
            is_error: status == "failed",
            raw_provider_payload: None,
        })
    } else {
        None
    };
    Some((use_block, res_block))
}

/// Extract URL citations from a `web_search_call` item's `action.sources` array (used as a
/// fallback when providers like GLM omit `url_citation` annotations on `output_text`).
pub(super) fn parse_web_search_action_sources(item: &Value, out: &mut Vec<Citation>) {
    let Some(sources) = item.pointer("/action/sources").and_then(Value::as_array) else {
        return;
    };
    for src in sources {
        let Some(url) = src
            .get("url")
            .or_else(|| src.get("link"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        if out.iter().any(|existing| existing.url == url) {
            continue;
        }
        let title = src
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let snippet = src
            .get("snippet")
            .or_else(|| src.get("content"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        out.push(Citation {
            domain: extract_domain(url),
            url: url.to_string(),
            title,
            snippet,
            raw_provider_payload: Some(src.clone()),
        });
    }
}

pub(crate) fn parse_url_citation(ann: &Value) -> Option<Citation> {
    if ann.get("type").and_then(Value::as_str) != Some("url_citation") {
        return None;
    }
    let inner = ann.get("url_citation").unwrap_or(ann);
    let url = inner.get("url").and_then(Value::as_str)?.trim().to_string();
    if url.is_empty() {
        return None;
    }
    let title = inner
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let snippet = inner
        .get("content")
        .or_else(|| inner.get("snippet"))
        .and_then(Value::as_str)
        .map(ToString::to_string);
    Some(Citation {
        domain: extract_domain(&url),
        url,
        title,
        snippet,
        raw_provider_payload: Some(ann.clone()),
    })
}

pub(super) fn encode_responses_tool(tool: &ToolDefinition) -> Value {
    json!({
        "type": "function",
        "name": tool.name,
        "description": tool.description,
        "parameters": tool.parameters,
    })
}

pub(super) fn encode_responses_tool_choice(choice: &ToolChoice) -> Value {
    match choice {
        ToolChoice::Auto => Value::String("auto".to_string()),
        ToolChoice::None => Value::String("none".to_string()),
        ToolChoice::Required => Value::String("required".to_string()),
        ToolChoice::Tool { name } => json!({
            "type": "function",
            "name": name
        }),
    }
}

pub(super) fn encode_responses_input(msg: &Message, include_reasoning: bool, out: &mut Vec<Value>) {
    match msg.role {
        Role::System => {
            let text = msg.text();
            if !text.is_empty() {
                out.push(json!({
                    "type": "message",
                    "role": "system",
                    "content": [{ "type": "input_text", "text": text }]
                }));
            }
        }
        Role::User => {
            let mut content = Vec::new();
            for part in &msg.content {
                match part {
                    ContentPart::Text { text, .. } => {
                        content.push(json!({ "type": "input_text", "text": text }));
                    }
                    ContentPart::Image { source } => content.extend(input_image(source)),
                    ContentPart::Document { source, filename } => match source {
                        DocumentSource::Base64 { media_type, data } => {
                            let name = filename.clone().unwrap_or_else(|| {
                                if media_type == "application/pdf" {
                                    "document.pdf".to_string()
                                } else {
                                    "document".to_string()
                                }
                            });
                            content.push(json!({
                                "type": "input_file",
                                "filename": name,
                                "file_data": format!("data:{media_type};base64,{data}")
                            }));
                        }
                        DocumentSource::Url { url, .. } => {
                            content.push(json!({
                                "type": "input_file",
                                "file_url": url
                            }));
                        }
                        DocumentSource::FileId { file_id, .. } => {
                            content.push(json!({
                                "type": "input_file",
                                "file_id": file_id
                            }));
                        }
                    },
                    _ => {}
                }
            }
            if !content.is_empty() {
                out.push(json!({
                    "type": "message",
                    "role": "user",
                    "content": content
                }));
            }
        }
        Role::Assistant => {
            let mut reasoning_text = String::new();
            let mut text_parts = Vec::new();
            let mut tool_items = Vec::new();
            let mut server_items = Vec::new();
            for part in &msg.content {
                match part {
                    ContentPart::Thinking { thinking, .. }
                        if include_reasoning && !thinking.is_empty() =>
                    {
                        reasoning_text.push_str(thinking);
                    }
                    ContentPart::Text { text, .. } if !text.is_empty() => {
                        text_parts.push(json!({ "type": "output_text", "text": text }));
                    }
                    ContentPart::ToolCall(call) => {
                        tool_items.push(json!({
                            "type": "function_call",
                            "call_id": call.id,
                            "name": call.name,
                            "arguments": call.arguments_json_string(),
                        }));
                    }
                    ContentPart::ServerToolUse {
                        raw_provider_payload: Some(raw),
                        ..
                    } => {
                        if let Some(t) = raw.get("type").and_then(Value::as_str)
                            && is_responses_server_tool_item_type(t)
                        {
                            server_items.push(raw.clone());
                        }
                    }
                    _ => {}
                }
            }
            if !reasoning_text.is_empty() {
                out.push(json!({
                    "type": "reasoning",
                    "summary": [],
                    "content": [{ "type": "reasoning_text", "text": reasoning_text }],
                }));
            }
            out.extend(server_items);
            if !text_parts.is_empty() {
                out.push(json!({
                    "type": "message",
                    "role": "assistant",
                    "content": text_parts
                }));
            }
            out.extend(tool_items);
        }
        Role::Tool => {
            for part in &msg.content {
                if let ContentPart::ToolResult(result) = part {
                    // With pictures the output is a list: the text, then each `input_image`.
                    let images: Vec<Value> = result.images.iter().filter_map(input_image).collect();
                    let output = if images.is_empty() {
                        Value::String(result.content.clone())
                    } else {
                        let text = (!result.content.is_empty())
                            .then(|| json!({ "type": "input_text", "text": result.content }));
                        Value::Array(text.into_iter().chain(images).collect())
                    };
                    out.push(json!({
                        "type": "function_call_output",
                        "call_id": result.tool_call_id,
                        "output": output,
                    }));
                }
            }
        }
    }
}

/// A Responses `input_image` item; `None` for an unresolved attachment.
fn input_image(source: &ImageSource) -> Option<Value> {
    let url = match source {
        ImageSource::Url { url } => url.clone(),
        ImageSource::Base64 { media_type, data } => format!("data:{media_type};base64,{data}"),
        ImageSource::Attachment { .. } => return None,
    };
    Some(json!({ "type": "input_image", "image_url": url, "detail": "auto" }))
}

pub(super) fn map_responses_usage(u: ResponsesUsage) -> Usage {
    Usage {
        input_tokens: u.input_tokens,
        output_tokens: u.output_tokens,
        total_tokens: u.total_tokens,
        reasoning_tokens: u.output_tokens_details.and_then(|d| d.reasoning_tokens),
        cache_read_tokens: u.input_tokens_details.and_then(|d| d.cached_tokens),
        cache_creation_tokens: None,
        server_side_tool_usage: u.server_side_tool_usage_details,
    }
}

pub(super) fn parse_responses_body(resp: ResponsesApiResponse) -> Result<ChatResponse, Error> {
    if resp.status.as_deref() == Some("failed") || resp.error.is_some() {
        let msg = resp
            .error
            .as_ref()
            .and_then(|e| {
                e.get("message")
                    .and_then(Value::as_str)
                    .or_else(|| e.as_str())
            })
            .unwrap_or("OpenAI Responses request failed");
        return Err(Error::api(msg));
    }

    let mut content = String::new();
    let mut thinking: Option<String> = None;
    let mut tool_calls = Vec::new();
    let mut server_tool_blocks = Vec::new();
    let mut citations: Vec<Citation> = Vec::new();
    let mut fallback_citations: Vec<Citation> = Vec::new();

    for item in resp.output {
        let item_type = item.get("type").and_then(Value::as_str).unwrap_or("");
        if item_type == "function_call" {
            let id = item
                .get("call_id")
                .or_else(|| item.get("id"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let arguments =
                parse_tool_arguments(item.get("arguments").and_then(Value::as_str).unwrap_or(""))?;
            tool_calls.push(ToolCall {
                id,
                name,
                arguments,
                signature: None,
            });
            continue;
        }
        if let Some((use_block, res_block)) = parse_responses_server_tool_item(&item) {
            parse_web_search_action_sources(&item, &mut fallback_citations);
            server_tool_blocks.push(use_block);
            if let Some(rb) = res_block {
                server_tool_blocks.push(rb);
            }
            continue;
        }

        if let Some(parts) = item.get("content").and_then(Value::as_array) {
            for part_val in parts {
                if let Ok(part) = serde_json::from_value::<ResponsesContentPart>(part_val.clone()) {
                    match part.part_type.as_str() {
                        "output_text" | "text" => {
                            content.push_str(&part.text);
                            for ann in &part.annotations {
                                if let Some(c) = parse_url_citation(ann)
                                    && !citations.iter().any(|x| x.url == c.url)
                                {
                                    citations.push(c);
                                }
                            }
                        }
                        "reasoning" | "summary_text" | "reasoning_text" => {
                            append_thinking(&mut thinking, &part.text);
                        }
                        _ => {}
                    }
                }
            }
        }
        if let Some(summary) = item.get("summary").and_then(Value::as_array) {
            for part_val in summary {
                if let Ok(part) = serde_json::from_value::<ResponsesContentPart>(part_val.clone())
                    && matches!(part.part_type.as_str(), "summary_text" | "reasoning")
                {
                    append_thinking(&mut thinking, &part.text);
                }
            }
        }
    }

    if citations.is_empty() {
        citations = fallback_citations;
    }

    let stop_reason = if !tool_calls.is_empty() {
        Some(StopReason::ToolUse)
    } else if resp.status.as_deref() == Some("incomplete") {
        match resp
            .incomplete_details
            .as_ref()
            .and_then(|d| d.reason.as_deref())
        {
            Some("max_output_tokens") => Some(StopReason::MaxTokens),
            Some("content_filter") => Some(StopReason::ContentFilter),
            Some(other) => Some(StopReason::Other(other.to_string())),
            None => Some(StopReason::Other("incomplete".to_string())),
        }
    } else {
        Some(StopReason::EndTurn)
    };

    Ok(ChatResponse {
        id: resp.id,
        model: resp.model,
        content,
        thinking,
        thinking_signature: None,
        tool_calls,
        server_tool_blocks,
        citations,
        stop_reason,
        usage: resp.usage.map(map_responses_usage),
        title: title_of(resp.title.as_ref()),
    })
}
