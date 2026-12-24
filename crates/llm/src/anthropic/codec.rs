use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::*;
#[derive(Debug, Serialize)]
pub(super) struct AnthropicMessage {
    pub(super) role: &'static str,
    pub(super) content: Vec<Value>,
}

#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub(super) enum AnthropicThinkingConfig {
    Enabled {
        budget_tokens: u32,
    },
    #[serde(rename = "enabled")]
    EnabledNoBudget,
    /// Claude 4.6 and later, MiniMax; the level goes in `output_config.effort`.
    Adaptive {
        #[serde(skip_serializing_if = "Option::is_none")]
        display: Option<&'static str>,
    },
    Disabled,
}

#[derive(Debug, Deserialize)]
pub(super) struct AnthropicMessagesResponse {
    pub(super) id: Option<String>,
    pub(super) model: Option<String>,
    #[serde(default)]
    pub(super) content: Vec<Value>,
    pub(super) stop_reason: Option<String>,
    pub(super) usage: Option<AnthropicUsage>,
    pub(super) title: Option<Value>,
}

#[derive(Debug, Deserialize, Default)]
pub(super) struct AnthropicUsage {
    #[serde(default)]
    pub(super) input_tokens: u64,
    #[serde(default)]
    pub(super) output_tokens: u64,
    pub(super) cache_read_input_tokens: Option<u64>,
    pub(super) cache_creation_input_tokens: Option<u64>,
}

#[derive(Debug, Deserialize)]
pub(super) struct AnthropicModelsResponse {
    #[serde(default)]
    pub(super) data: Vec<AnthropicModel>,
    #[serde(default)]
    pub(super) has_more: bool,
    pub(super) last_id: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(super) struct AnthropicModel {
    pub(super) id: String,
}

// --- Encoding & Decoding helpers ---

pub(super) fn build_cache_control(cache: Option<&PromptCacheConfig>) -> Option<Value> {
    let cache = cache.filter(|c| c.enabled)?;
    match cache.ttl {
        Some(CacheTtl::OneHour) => Some(json!({ "type": "ephemeral", "ttl": "1h" })),
        _ => Some(json!({ "type": "ephemeral" })),
    }
}

pub(super) fn append_anthropic_server_tools(
    vendor: Vendor,
    st: &crate::types::ServerToolConfig,
    out: &mut Vec<Value>,
) {
    match vendor {
        // MiniMax takes only web search here and ignores `mcp_servers`, so none is sent.
        Vendor::Minimax => {
            if st.web_search_enabled() {
                out.push(json!({ "type": "web_search_20250305", "name": "web_search" }));
            }
        }
        Vendor::Deepseek => {
            if st.web_search_enabled() {
                out.push(json!({
                    "type": "deepseek_web_search",
                    "name": "deepseek_web_search"
                }));
            }
            if st.url_context {
                out.push(json!({
                    "type": "deepseek_read_url",
                    "name": "deepseek_read_url"
                }));
            }
        }
        _ => {
            if let Some(ws) = &st.web_search
                && ws.enabled
            {
                let mut tool = serde_json::Map::new();
                tool.insert(
                    "type".to_string(),
                    Value::String("web_search_20250305".to_string()),
                );
                tool.insert("name".to_string(), Value::String("web_search".to_string()));
                tool.insert(
                    "max_uses".to_string(),
                    Value::from(ws.max_uses.unwrap_or(5)),
                );
                if !ws.allowed_domains.is_empty() {
                    tool.insert("allowed_domains".to_string(), json!(ws.allowed_domains));
                }
                if !ws.blocked_domains.is_empty() {
                    tool.insert("blocked_domains".to_string(), json!(ws.blocked_domains));
                }
                out.push(Value::Object(tool));
            }
            if st.url_context {
                out.push(json!({
                    "type": "web_fetch_20250910",
                    "name": "web_fetch",
                    "max_uses": 5
                }));
            }
            if st.code_execution {
                out.push(json!({
                    "type": "code_execution_20250825",
                    "name": "code_execution"
                }));
            }
        }
    }
}

pub(super) fn is_anthropic_server_block_type(t: &str) -> bool {
    matches!(
        t,
        "server_tool_use"
            | "web_search_tool_result"
            | "web_fetch_tool_result"
            | "code_execution_tool_result"
            | "bash_code_execution_tool_result"
            | "text_editor_code_execution_tool_result"
    )
}

pub(super) fn parse_anthropic_citation(c: &Value) -> Option<Citation> {
    let url = c.get("url").and_then(Value::as_str)?.trim().to_string();
    if url.is_empty() {
        return None;
    }
    let title = c
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let snippet = c
        .get("cited_text")
        .and_then(Value::as_str)
        .map(ToString::to_string);
    Some(Citation {
        domain: extract_domain(&url),
        url,
        title,
        snippet,
        raw_provider_payload: Some(c.clone()),
    })
}

pub(super) fn summarize_anthropic_server_result(block: &Value) -> (String, bool) {
    let content = block.get("content");
    let is_error = content
        .and_then(|c| c.get("type"))
        .and_then(Value::as_str)
        .is_some_and(|t| t.contains("error"));
    let summary = if is_error {
        content
            .and_then(|c| c.get("error_code"))
            .and_then(Value::as_str)
            .unwrap_or("error")
            .to_string()
    } else if let Some(arr) = content.and_then(Value::as_array) {
        format!("{} results", arr.len())
    } else if let Some(url) = content.and_then(|c| c.get("url")).and_then(Value::as_str) {
        url.to_string()
    } else if let Some(stdout) = content
        .and_then(|c| c.get("stdout"))
        .and_then(Value::as_str)
    {
        stdout.chars().take(120).collect()
    } else {
        "completed".to_string()
    };
    (summary, is_error)
}

pub(super) fn encode_anthropic_tool(tool: &ToolDefinition) -> Value {
    json!({
        "name": tool.name,
        "description": tool.description,
        "input_schema": tool.parameters,
    })
}

pub(super) fn encode_anthropic_tool_choice(choice: &ToolChoice) -> Value {
    match choice {
        ToolChoice::Auto => json!({ "type": "auto" }),
        ToolChoice::None => json!({ "type": "none" }),
        ToolChoice::Required => json!({ "type": "any" }),
        ToolChoice::Tool { name } => json!({ "type": "tool", "name": name }),
    }
}

pub(super) fn encode_anthropic_message(
    msg: &Message,
    vendor: Vendor,
) -> (&'static str, Vec<Value>) {
    let role = match msg.role {
        Role::Assistant => "assistant",
        Role::User | Role::Tool | Role::System => "user",
    };

    let mut blocks = Vec::new();
    for part in &msg.content {
        match part {
            ContentPart::Text { text, citations } => {
                let mut obj = serde_json::Map::new();
                obj.insert("type".to_string(), Value::String("text".to_string()));
                obj.insert("text".to_string(), Value::String(text.clone()));
                // Replay raw Anthropic citations verbatim (preserves encrypted_index).
                let raw_cites: Vec<Value> = citations
                    .iter()
                    .filter_map(|c| c.raw_provider_payload.as_ref())
                    .filter(|v| {
                        v.get("type").and_then(Value::as_str).is_some_and(|t| {
                            t == "web_search_result_location" || t == "char_location"
                        })
                    })
                    .cloned()
                    .collect();
                if !raw_cites.is_empty() {
                    obj.insert("citations".to_string(), Value::Array(raw_cites));
                }
                blocks.push(Value::Object(obj));
            }
            ContentPart::Image { source } => blocks.extend(image_block(source)),
            ContentPart::Document { source, filename } => {
                let source_val = match source {
                    DocumentSource::Base64 { media_type, data } => json!({
                        "type": "base64",
                        "media_type": media_type,
                        "data": data,
                    }),
                    DocumentSource::Url { url, .. } => json!({
                        "type": "url",
                        "url": url,
                    }),
                    DocumentSource::FileId { file_id, .. } => json!({
                        "type": "file",
                        "file_id": file_id,
                    }),
                };
                let mut obj = serde_json::Map::new();
                obj.insert("type".to_string(), Value::String("document".to_string()));
                obj.insert("source".to_string(), source_val);
                if let Some(title) = filename {
                    obj.insert("title".to_string(), Value::String(title.clone()));
                }
                blocks.push(Value::Object(obj));
            }
            ContentPart::Thinking {
                thinking,
                signature,
            } => {
                // Native Anthropic rejects unsigned `thinking` blocks (e.g. from another vendor).
                let has_sig = signature.as_deref().is_some_and(|s| !s.is_empty());
                if vendor == Vendor::Anthropic && !has_sig {
                    continue;
                }
                let mut obj = serde_json::Map::new();
                obj.insert("type".to_string(), Value::String("thinking".to_string()));
                obj.insert("thinking".to_string(), Value::String(thinking.clone()));
                if let Some(sig) = signature
                    && !sig.is_empty()
                {
                    obj.insert("signature".to_string(), Value::String(sig.clone()));
                }
                blocks.push(Value::Object(obj));
            }
            ContentPart::ToolCall(call) => {
                blocks.push(json!({
                    "type": "tool_use",
                    "id": call.id,
                    "name": call.name,
                    "input": call.arguments,
                }));
            }
            ContentPart::ToolResult(result) => {
                let mut obj = serde_json::Map::new();
                obj.insert("type".to_string(), Value::String("tool_result".to_string()));
                obj.insert(
                    "tool_use_id".to_string(),
                    Value::String(result.tool_call_id.clone()),
                );
                // With pictures the content is a block list: the text, then each image.
                let images: Vec<Value> = result.images.iter().filter_map(image_block).collect();
                let content = if images.is_empty() {
                    Value::String(result.content.clone())
                } else {
                    let text = (!result.content.is_empty())
                        .then(|| json!({ "type": "text", "text": result.content }));
                    Value::Array(text.into_iter().chain(images).collect())
                };
                obj.insert("content".to_string(), content);
                if result.is_error {
                    obj.insert("is_error".to_string(), Value::Bool(true));
                }
                blocks.push(Value::Object(obj));
            }
            ContentPart::ServerToolUse {
                raw_provider_payload,
                ..
            }
            | ContentPart::ServerToolResult {
                raw_provider_payload,
                ..
            } => {
                // Replay verbatim when the raw block is an Anthropic/DeepSeek-Anthropic server
                // block (preserves encrypted_content & signature); safely skip foreign blocks.
                if let Some(raw) = raw_provider_payload
                    && let Some(t) = raw.get("type").and_then(Value::as_str)
                    && is_anthropic_server_block_type(t)
                {
                    blocks.push(raw.clone());
                }
            }
        }
    }

    (role, blocks)
}

pub(super) fn map_anthropic_stop_reason(reason: &str) -> StopReason {
    match reason {
        "end_turn" => StopReason::EndTurn,
        "max_tokens" => StopReason::MaxTokens,
        "tool_use" => StopReason::ToolUse,
        "stop_sequence" => StopReason::StopSequence,
        "refusal" => StopReason::ContentFilter,
        other => StopReason::Other(other.to_string()),
    }
}

pub(super) fn map_anthropic_usage(u: &AnthropicUsage) -> Usage {
    Usage {
        input_tokens: u.input_tokens,
        output_tokens: u.output_tokens,
        total_tokens: Some(u.input_tokens.saturating_add(u.output_tokens)),
        reasoning_tokens: None,
        cache_read_tokens: u.cache_read_input_tokens,
        cache_creation_tokens: u.cache_creation_input_tokens,
        server_side_tool_usage: None,
    }
}

pub(super) fn parse_anthropic_response(resp: AnthropicMessagesResponse) -> ChatResponse {
    let mut content = String::new();
    let mut thinking: Option<String> = None;
    let mut thinking_signature: Option<String> = None;
    let mut tool_calls = Vec::new();
    let mut server_tool_blocks = Vec::new();
    let mut citations: Vec<Citation> = Vec::new();

    for block in resp.content {
        match block.get("type").and_then(Value::as_str) {
            Some("text") => {
                if let Some(text) = block.get("text").and_then(Value::as_str) {
                    content.push_str(text);
                }
                if let Some(cites) = block.get("citations").and_then(Value::as_array) {
                    for c in cites {
                        if let Some(parsed) = parse_anthropic_citation(c)
                            && !citations.iter().any(|x| x.url == parsed.url)
                        {
                            citations.push(parsed);
                        }
                    }
                }
            }
            Some("thinking") => {
                if let Some(t) = block.get("thinking").and_then(Value::as_str)
                    && !t.is_empty()
                {
                    thinking.get_or_insert_with(String::new).push_str(t);
                }
                if let Some(sig) = block.get("signature").and_then(Value::as_str)
                    && !sig.is_empty()
                {
                    thinking_signature
                        .get_or_insert_with(String::new)
                        .push_str(sig);
                }
            }
            Some("tool_use") => {
                let id = block
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let name = block
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let input = block.get("input").cloned().unwrap_or_else(|| json!({}));
                tool_calls.push(ToolCall {
                    id,
                    name,
                    arguments: input,
                    signature: None,
                });
            }
            Some("server_tool_use") => {
                let id = block
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let name = block
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let input = block.get("input").cloned().unwrap_or_else(|| json!({}));
                server_tool_blocks.push(ContentPart::ServerToolUse {
                    id,
                    name,
                    action: None,
                    input,
                    raw_provider_payload: Some(block),
                });
            }
            Some(
                t @ ("web_search_tool_result"
                | "web_fetch_tool_result"
                | "code_execution_tool_result"
                | "bash_code_execution_tool_result"
                | "text_editor_code_execution_tool_result"),
            ) => {
                let tool_use_id = block
                    .get("tool_use_id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let (summary, is_error) = summarize_anthropic_server_result(&block);
                server_tool_blocks.push(ContentPart::ServerToolResult {
                    tool_use_id,
                    name: t.to_string(),
                    summary,
                    is_error,
                    raw_provider_payload: Some(block),
                });
            }
            _ => {}
        }
    }

    ChatResponse {
        id: resp.id,
        model: resp.model,
        content,
        thinking,
        thinking_signature,
        tool_calls,
        server_tool_blocks,
        citations,
        stop_reason: resp.stop_reason.as_deref().map(map_anthropic_stop_reason),
        usage: resp.usage.as_ref().map(map_anthropic_usage),
        title: title_of(resp.title.as_ref()),
    }
}

/// An Anthropic `image` block; `None` for an unresolved attachment (the host inlines those).
fn image_block(source: &ImageSource) -> Option<Value> {
    match source {
        ImageSource::Base64 { media_type, data } => Some(json!({
            "type": "image",
            "source": { "type": "base64", "media_type": media_type, "data": data },
        })),
        ImageSource::Url { url } => Some(json!({
            "type": "image",
            "source": { "type": "url", "url": url },
        })),
        ImageSource::Attachment { .. } => None,
    }
}
