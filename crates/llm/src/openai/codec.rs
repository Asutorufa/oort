use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::*;
#[derive(Debug, Serialize)]
pub(super) struct OpenAIStreamOptions {
    pub(super) include_usage: bool,
}

#[derive(Debug, Serialize)]
pub(super) struct OpenAIMessage {
    pub(super) role: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) content: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) tool_calls: Option<Vec<OpenAIToolCallWire>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) tool_call_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) reasoning_content: Option<String>,
    /// MiniMax's replay form of split reasoning.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) reasoning_details: Option<Value>,
    /// Sent on Kimi `$web_search` results.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) name: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct OpenAIToolCallWire {
    pub(super) id: String,
    r#type: String,
    pub(super) function: OpenAIFunctionCallWire,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct OpenAIFunctionCallWire {
    pub(super) name: String,
    pub(super) arguments: String,
}

#[derive(Debug, Deserialize)]
pub(super) struct OpenAIChatResponse {
    pub(super) id: Option<String>,
    pub(super) model: Option<String>,
    #[serde(default)]
    pub(super) choices: Vec<OpenAIChoice>,
    pub(super) usage: Option<OpenAIUsage>,
    /// Z.ai / BigModel top-level web search results when `search_result: true`.
    #[serde(default)]
    pub(super) web_search: Vec<Value>,
}

#[derive(Debug, Deserialize)]
pub(super) struct OpenAIChoice {
    pub(super) message: OpenAIResponseMessage,
    pub(super) finish_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(super) struct OpenAIResponseMessage {
    pub(super) content: Option<String>,
    pub(super) reasoning_content: Option<String>,
    pub(super) reasoning: Option<String>,
    #[serde(default)]
    pub(super) reasoning_details: Option<Value>,
    #[serde(default)]
    pub(super) tool_calls: Vec<OpenAIToolCallWire>,
    #[serde(default)]
    pub(super) annotations: Vec<Value>,
    pub(super) title: Option<Value>,
}

#[derive(Debug, Deserialize)]
pub(super) struct OpenAIUsage {
    #[serde(default)]
    pub(super) prompt_tokens: u64,
    #[serde(default)]
    pub(super) completion_tokens: u64,
    pub(super) total_tokens: Option<u64>,
    pub(super) prompt_tokens_details: Option<OpenAIPromptTokensDetails>,
    pub(super) completion_tokens_details: Option<OpenAICompletionTokensDetails>,
    /// DeepSeek's name for the cached part of `prompt_tokens`.
    pub(super) prompt_cache_hit_tokens: Option<u64>,
    #[serde(alias = "server_side_tool_usage")]
    pub(super) server_side_tool_usage_details: Option<Value>,
}

#[derive(Debug, Deserialize)]
pub(super) struct OpenAIPromptTokensDetails {
    pub(super) cached_tokens: Option<u64>,
}

#[derive(Debug, Deserialize)]
pub(super) struct OpenAICompletionTokensDetails {
    pub(super) reasoning_tokens: Option<u64>,
}

#[derive(Debug, Deserialize)]
pub(super) struct OpenAIStreamChunk {
    pub(super) id: Option<String>,
    pub(super) model: Option<String>,
    #[serde(default)]
    pub(super) choices: Vec<OpenAIStreamChoice>,
    pub(super) usage: Option<OpenAIUsage>,
}

#[derive(Debug, Deserialize)]
pub(super) struct OpenAIStreamChoice {
    pub(super) delta: OpenAIStreamDelta,
    pub(super) finish_reason: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
pub(super) struct OpenAIStreamDelta {
    pub(super) content: Option<String>,
    pub(super) reasoning_content: Option<String>,
    pub(super) reasoning: Option<String>,
    pub(super) thought: Option<String>,
    #[serde(default)]
    pub(super) reasoning_details: Option<Value>,
    #[serde(default)]
    pub(super) tool_calls: Vec<OpenAIStreamToolCallDelta>,
    #[serde(default)]
    pub(super) annotations: Vec<Value>,
    pub(super) title: Option<Value>,
}

#[derive(Debug, Deserialize)]
pub(super) struct OpenAIStreamToolCallDelta {
    #[serde(default)]
    pub(super) index: usize,
    pub(super) id: Option<String>,
    pub(super) function: Option<OpenAIStreamFunctionDelta>,
}

#[derive(Debug, Deserialize)]
pub(super) struct OpenAIStreamFunctionDelta {
    pub(super) name: Option<String>,
    pub(super) arguments: Option<String>,
}

// --- Encoding & Decoding helpers ---

pub(super) const KIMI_WEB_SEARCH: &str = "$web_search";

/// The reasoning parameters of a Chat Completions body.
#[derive(Default)]
pub(super) struct ChatThinking {
    pub(super) reasoning_effort: Option<&'static str>,
    pub(super) thinking: Option<Value>,
    pub(super) reasoning_split: Option<bool>,
}

pub(super) fn chat_thinking(
    vendor: Vendor,
    model: &str,
    config: Option<&ThinkingConfig>,
) -> ChatThinking {
    let mut out = ChatThinking::default();
    // MiniMax splits reasoning out by default, whether or not a thinking level was chosen.
    if vendor == Vendor::Minimax {
        let split = config.and_then(|t| t.split_reasoning).unwrap_or(true);
        out.reasoning_split = Some(split || is_minimax_flash(model));
    }
    let Some(t) = config else {
        return out;
    };
    let forced = forces_thinking(vendor, model);
    let enabled = t.enabled || forced;
    // A forced model asked not to think gets the least thinking it allows.
    let effort = if t.enabled {
        t.effort
    } else {
        forced.then_some(ReasoningEffort::Low)
    };
    let wire = effort.map(|e| effort_str(vendor, e));
    let kind = if enabled { "enabled" } else { "disabled" };
    match vendor {
        Vendor::Deepseek => out.thinking = Some(json!({ "type": kind })),
        Vendor::Zai => {
            let mut thinking = json!({ "type": kind });
            if let Some(preserve) = t.preserve_history {
                thinking["clear_thinking"] = Value::Bool(!preserve);
            }
            out.thinking = Some(thinking);
            out.reasoning_effort = wire.filter(|_| enabled);
        }
        Vendor::Kimi => {
            let mut thinking = json!({ "type": kind });
            if enabled && t.preserve_history == Some(true) {
                thinking["keep"] = Value::String("all".into());
            }
            out.thinking = Some(thinking);
        }
        Vendor::Minimax => {
            out.reasoning_effort = if enabled { wire } else { Some("none") };
        }
        _ => out.reasoning_effort = wire.filter(|_| t.enabled),
    }
    out
}

pub(super) fn append_zai_server_tools(st: &ServerToolConfig, base_url: &str, out: &mut Vec<Value>) {
    if let Some(ws) = st.web_search.as_ref().filter(|w| w.enabled) {
        let mut search = serde_json::Map::new();
        let mut put = |key: &str, value: Option<Value>| {
            if let Some(v) = value {
                search.insert(key.to_string(), v);
            }
        };
        put("enable", Some(json!(true)));
        let default_engine = if crate::vendor::is_zai_cn_base_url(base_url) {
            "search_std"
        } else {
            "search-prime"
        };
        let engine = ws
            .search_engine
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(default_engine);
        put("search_engine", Some(json!(engine)));
        put("search_result", Some(json!(true)));
        put("count", ws.max_uses.map(|n| json!(n)));
        put(
            "search_domain_filter",
            ws.allowed_domains.first().map(|d| json!(d)),
        );
        put(
            "search_recency_filter",
            ws.recency.as_ref().map(|r| json!(r)),
        );
        put("search_prompt", ws.search_prompt.as_ref().map(|p| json!(p)));
        out.push(json!({ "type": "web_search", "web_search": search }));
    }
    if let Some(r) = &st.retrieval {
        let mut retrieval = json!({ "knowledge_id": r.knowledge_id });
        if let Some(template) = &r.prompt_template {
            retrieval["prompt_template"] = json!(template);
        }
        out.push(json!({ "type": "retrieval", "retrieval": retrieval }));
    }
}

/// Parse an entry from Z.ai / BigModel's top-level `web_search` response array.
pub(super) fn parse_zai_web_search_citation(item: &Value) -> Option<Citation> {
    let url = item
        .get("link")
        .or_else(|| item.get("url"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let title = item
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let snippet = item
        .get("content")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    Some(Citation {
        domain: extract_domain(url),
        url: url.to_string(),
        title,
        snippet,
        raw_provider_payload: Some(item.clone()),
    })
}

pub(crate) fn extract_openai_cache_fields(
    cache: Option<&crate::types::PromptCacheConfig>,
) -> (Option<String>, Option<&'static str>) {
    let Some(cache) = cache.filter(|c| c.enabled) else {
        return (None, None);
    };
    let key = cache
        .key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let retention = match cache.ttl {
        Some(CacheTtl::TwentyFourHours) => Some("24h"),
        _ => None,
    };
    (key, retention)
}

pub(super) fn encode_openai_tool(tool: &ToolDefinition) -> Value {
    json!({
        "type": "function",
        "function": {
            "name": tool.name,
            "description": tool.description,
            "parameters": tool.parameters,
        }
    })
}

pub(super) fn encode_openai_tool_choice(choice: &ToolChoice) -> Value {
    match choice {
        ToolChoice::Auto => Value::String("auto".to_string()),
        ToolChoice::None => Value::String("none".to_string()),
        ToolChoice::Required => Value::String("required".to_string()),
        ToolChoice::Tool { name } => json!({
            "type": "function",
            "function": { "name": name }
        }),
    }
}

pub(super) fn encode_openai_message(
    msg: &Message,
    include_reasoning: bool,
    vendor: Vendor,
    out: &mut Vec<OpenAIMessage>,
) {
    match msg.role {
        Role::System => {
            let text = msg.text();
            if !text.is_empty() {
                out.push(OpenAIMessage {
                    role: "system".to_string(),
                    content: Some(Value::String(text)),
                    tool_calls: None,
                    tool_call_id: None,
                    reasoning_content: None,
                    reasoning_details: None,
                    name: None,
                });
            }
        }
        Role::User => {
            let has_multimodal = msg
                .content
                .iter()
                .any(|p| matches!(p, ContentPart::Image { .. } | ContentPart::Document { .. }));
            if !has_multimodal {
                out.push(OpenAIMessage {
                    role: "user".to_string(),
                    content: Some(Value::String(msg.text())),
                    tool_calls: None,
                    tool_call_id: None,
                    reasoning_content: None,
                    reasoning_details: None,
                    name: None,
                });
            } else {
                let mut parts = Vec::new();
                for part in &msg.content {
                    match part {
                        ContentPart::Text { text, .. } => {
                            parts.push(json!({ "type": "text", "text": text }));
                        }
                        ContentPart::Image { source } => parts.extend(openai_image_part(source)),
                        ContentPart::Document { source, filename } => {
                            let file_obj = match source {
                                DocumentSource::Base64 { media_type, data } => {
                                    let name = filename.clone().unwrap_or_else(|| {
                                        if media_type == "application/pdf" {
                                            "document.pdf".to_string()
                                        } else {
                                            "document".to_string()
                                        }
                                    });
                                    json!({
                                        "filename": name,
                                        "file_data": format!("data:{media_type};base64,{data}")
                                    })
                                }
                                DocumentSource::FileId { file_id, .. } => {
                                    json!({ "file_id": file_id })
                                }
                                DocumentSource::Url { url, .. } => {
                                    let mut obj = serde_json::Map::new();
                                    if let Some(name) = filename {
                                        obj.insert(
                                            "filename".to_string(),
                                            Value::String(name.clone()),
                                        );
                                    }
                                    obj.insert("file_data".to_string(), Value::String(url.clone()));
                                    Value::Object(obj)
                                }
                            };
                            parts.push(json!({
                                "type": "file",
                                "file": file_obj
                            }));
                        }
                        _ => {}
                    }
                }
                out.push(OpenAIMessage {
                    role: "user".to_string(),
                    content: Some(Value::Array(parts)),
                    tool_calls: None,
                    tool_call_id: None,
                    reasoning_content: None,
                    reasoning_details: None,
                    name: None,
                });
            }
        }
        Role::Assistant => {
            let mut text = String::new();
            let mut thinking = String::new();
            let mut has_thinking = false;
            let mut tool_calls = Vec::new();

            for part in &msg.content {
                match part {
                    ContentPart::Text { text: t, .. } => text.push_str(t),
                    ContentPart::Thinking { thinking: t, .. } if include_reasoning => {
                        has_thinking = true;
                        thinking.push_str(t)
                    }
                    ContentPart::ToolCall(call) => {
                        tool_calls.push(OpenAIToolCallWire {
                            id: call.id.clone(),
                            r#type: if vendor == Vendor::Kimi && call.name == KIMI_WEB_SEARCH {
                                "builtin_function".to_string()
                            } else {
                                "function".to_string()
                            },
                            function: OpenAIFunctionCallWire {
                                name: call.name.clone(),
                                arguments: call.arguments_json_string(),
                            },
                        });
                    }
                    _ => {}
                }
            }

            let content = if text.is_empty() && !tool_calls.is_empty() {
                None
            } else {
                Some(Value::String(text))
            };

            // Kimi rejects a tool-call turn whose reasoning field is missing, even when empty.
            let send_empty = vendor == Vendor::Kimi && has_thinking;
            let reasoning = Some(thinking).filter(|t| !t.is_empty() || send_empty);
            let (reasoning_content, reasoning_details) = match (vendor, reasoning) {
                (Vendor::Minimax, Some(text)) => (
                    None,
                    Some(json!([{ "type": "reasoning.text", "text": text }])),
                ),
                (_, reasoning) => (reasoning, None),
            };

            out.push(OpenAIMessage {
                role: "assistant".to_string(),
                content,
                tool_calls: if tool_calls.is_empty() {
                    None
                } else {
                    Some(tool_calls)
                },
                tool_call_id: None,
                reasoning_content,
                reasoning_details,
                name: None,
            });
        }
        Role::Tool => {
            for part in &msg.content {
                if let ContentPart::ToolResult(result) = part {
                    out.push(OpenAIMessage {
                        role: "tool".to_string(),
                        content: Some(Value::String(result.content.clone())),
                        tool_calls: None,
                        tool_call_id: Some(result.tool_call_id.clone()),
                        reasoning_content: None,
                        reasoning_details: None,
                        name: result
                            .name
                            .clone()
                            .filter(|n| vendor == Vendor::Kimi && n == KIMI_WEB_SEARCH),
                    });
                }
            }
        }
    }
}

/// A Chat Completions `image_url` part; `None` for an unresolved attachment.
pub(super) fn openai_image_part(source: &ImageSource) -> Option<Value> {
    let url = match source {
        ImageSource::Url { url } => url.clone(),
        ImageSource::Base64 { media_type, data } => format!("data:{media_type};base64,{data}"),
        ImageSource::Attachment { .. } => return None,
    };
    Some(json!({ "type": "image_url", "image_url": { "url": url, "detail": "auto" } }))
}

/// Chat Completions `tool` messages take text only: the pictures of a run of tool results go in
/// one `user` message right after the run, each introduced by the call it came from.
pub(super) fn tool_result_images(msg: &Message, into: &mut Vec<Value>) {
    for part in &msg.content {
        let ContentPart::ToolResult(result) = part else {
            continue;
        };
        let images: Vec<Value> = result.images.iter().filter_map(openai_image_part).collect();
        if images.is_empty() {
            continue;
        }
        let name = result.name.as_deref().unwrap_or("tool");
        into.push(json!({
            "type": "text",
            "text": format!("Images returned by `{name}` (call {}):", result.tool_call_id),
        }));
        into.extend(images);
    }
}

pub(super) fn map_openai_finish_reason(reason: &str) -> StopReason {
    match reason {
        "stop" => StopReason::EndTurn,
        "length" => StopReason::MaxTokens,
        "tool_calls" | "function_call" => StopReason::ToolUse,
        "content_filter" => StopReason::ContentFilter,
        other => StopReason::Other(other.to_string()),
    }
}

pub(super) fn map_openai_usage(u: OpenAIUsage) -> Usage {
    Usage {
        input_tokens: u.prompt_tokens,
        output_tokens: u.completion_tokens,
        total_tokens: u.total_tokens,
        reasoning_tokens: u.completion_tokens_details.and_then(|d| d.reasoning_tokens),
        cache_read_tokens: u
            .prompt_tokens_details
            .and_then(|d| d.cached_tokens)
            .or(u.prompt_cache_hit_tokens),
        cache_creation_tokens: None,
        server_side_tool_usage: u.server_side_tool_usage_details,
    }
}

/// Text of MiniMax `reasoning_details`.
pub(super) fn reasoning_details_text(details: Option<&Value>) -> String {
    details
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|d| d.get("text").and_then(Value::as_str))
        .collect()
}

pub(super) fn parse_chat_response(resp: OpenAIChatResponse) -> Result<ChatResponse, Error> {
    let Some(choice) = resp.choices.into_iter().next() else {
        return Err(Error::api("OpenAI response contained no choices"));
    };

    let mut tool_calls = Vec::with_capacity(choice.message.tool_calls.len());
    for tc in choice.message.tool_calls {
        let arguments = parse_tool_arguments(&tc.function.arguments)?;
        tool_calls.push(ToolCall {
            id: tc.id,
            name: tc.function.name,
            arguments,
            signature: None,
        });
    }

    let thinking = choice
        .message
        .reasoning_content
        .or(choice.message.reasoning)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            Some(reasoning_details_text(
                choice.message.reasoning_details.as_ref(),
            ))
            .filter(|s| !s.is_empty())
        });

    let stop_reason = choice
        .finish_reason
        .as_deref()
        .map(map_openai_finish_reason);

    let mut citations: Vec<Citation> = Vec::new();
    for ann in &choice.message.annotations {
        if let Some(c) = parse_url_citation(ann)
            && !citations.iter().any(|x| x.url == c.url)
        {
            citations.push(c);
        }
    }
    for item in &resp.web_search {
        if let Some(c) = parse_zai_web_search_citation(item)
            && !citations.iter().any(|x| x.url == c.url)
        {
            citations.push(c);
        }
    }

    let title = title_of(choice.message.title.as_ref());

    Ok(ChatResponse {
        id: resp.id,
        model: resp.model,
        title,
        content: choice.message.content.unwrap_or_default(),
        thinking,
        thinking_signature: None,
        tool_calls,
        server_tool_blocks: Vec::new(),
        citations,
        stop_reason,
        usage: resp.usage.map(map_openai_usage),
    })
}
