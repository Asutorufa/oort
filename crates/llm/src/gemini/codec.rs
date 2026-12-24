use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::*;
#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(super) struct GeminiContent {
    #[serde(default)]
    pub(super) role: String,
    #[serde(default)]
    pub(super) parts: Vec<GeminiPart>,
}

#[derive(Debug, Serialize, Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub(super) struct GeminiPart {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) inline_data: Option<GeminiBlob>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) file_data: Option<GeminiFileData>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) thought: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) thought_signature: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) function_call: Option<GeminiFunctionCall>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) function_response: Option<GeminiFunctionResponse>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) executable_code: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) code_execution_result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) tool_call: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) tool_response: Option<Value>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(super) struct GeminiBlob {
    pub(super) mime_type: String,
    pub(super) data: String,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(super) struct GeminiFileData {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) mime_type: Option<String>,
    pub(super) file_uri: String,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(super) struct GeminiFunctionCall {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) id: Option<String>,
    pub(super) name: String,
    #[serde(default)]
    pub(super) args: Value,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(super) struct GeminiFunctionResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) id: Option<String>,
    pub(super) name: String,
    pub(super) response: Value,
    /// Multimodal function responses: pictures the tool returned (`inlineData`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) parts: Vec<GeminiPart>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GeminiFunctionDeclaration {
    pub(super) name: String,
    pub(super) description: String,
    pub(super) parameters: Value,
}

#[derive(Debug, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub(super) struct GeminiToolConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) function_calling_config: Option<GeminiFunctionCallingConfig>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) include_server_side_tool_invocations: Option<bool>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GeminiFunctionCallingConfig {
    pub(super) mode: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) allowed_function_names: Option<Vec<String>>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GeminiGenerationConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) stop_sequences: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) max_output_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) top_p: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) top_k: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) thinking_config: Option<GeminiThinkingConfig>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GeminiThinkingConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) include_thoughts: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) thinking_budget: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) thinking_level: Option<&'static str>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GeminiGenerateContentResponse {
    pub(super) response_id: Option<String>,
    pub(super) model_version: Option<String>,
    #[serde(default)]
    pub(super) candidates: Vec<GeminiCandidate>,
    pub(super) usage_metadata: Option<GeminiUsageMetadata>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GeminiCandidate {
    pub(super) content: Option<GeminiContent>,
    pub(super) finish_reason: Option<String>,
    pub(super) grounding_metadata: Option<Value>,
    pub(super) url_context_metadata: Option<Value>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GeminiUsageMetadata {
    #[serde(default)]
    pub(super) prompt_token_count: u64,
    #[serde(default)]
    pub(super) candidates_token_count: u64,
    pub(super) total_token_count: Option<u64>,
    pub(super) thoughts_token_count: Option<u64>,
    pub(super) cached_content_token_count: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GeminiListModelsResponse {
    #[serde(default)]
    pub(super) models: Vec<GeminiListModel>,
    #[serde(default)]
    pub(super) publisher_models: Vec<GeminiListModel>,
    pub(super) next_page_token: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GeminiListModel {
    pub(super) name: String,
    pub(super) base_model_id: Option<String>,
    #[serde(default)]
    pub(super) supported_generation_methods: Vec<String>,
    #[serde(default)]
    pub(super) supported_actions: Vec<String>,
}

// --- Encoding & Decoding helpers ---

/// Gemini 2.x models take a token budget (`thinkingBudget`), Gemini 3 and later a level
/// (`thinkingLevel`). Pro models and those from 3 on cannot turn thinking off: "off" becomes their
/// lowest setting.
pub(super) fn gemini_thinking(
    model: &str,
    t: &crate::ThinkingConfig,
) -> Option<GeminiThinkingConfig> {
    let m = model.trim_start_matches("models/").to_ascii_lowercase();
    let budget_based = m.starts_with("gemini-2") || m.starts_with("gemini-1");
    let pro = m.contains("-pro");
    if !t.enabled {
        return match (budget_based, pro) {
            (true, false) => Some(GeminiThinkingConfig {
                include_thoughts: Some(false),
                thinking_budget: Some(0),
                thinking_level: None,
            }),
            (true, true) => Some(GeminiThinkingConfig {
                include_thoughts: Some(false),
                thinking_budget: Some(128),
                thinking_level: None,
            }),
            (false, _) => Some(GeminiThinkingConfig {
                include_thoughts: Some(false),
                thinking_budget: None,
                thinking_level: Some(if pro || !has_minimal_level(&m) {
                    "LOW"
                } else {
                    "MINIMAL"
                }),
            }),
        };
    }
    let (budget, level) = match (t.budget_tokens, t.effort) {
        (Some(b), _) => (Some(b), None),
        (None, Some(e)) if budget_based => (Some(gemini_budget(e)), None),
        (None, Some(e)) => (None, Some(map_gemini_thinking_level(&m, e))),
        (None, None) => (None, None),
    };
    Some(GeminiThinkingConfig {
        include_thoughts: Some(true),
        thinking_budget: budget,
        thinking_level: level,
    })
}

pub(super) fn gemini_budget(effort: ReasoningEffort) -> u32 {
    match effort {
        ReasoningEffort::Low => 1_024,
        ReasoningEffort::Medium => 8_192,
        ReasoningEffort::High | ReasoningEffort::XHigh | ReasoningEffort::Max => 24_576,
    }
}

/// Whether the model takes `MINIMAL`; Google or models.dev lists the others without it
/// (<https://aistudio.google.com/docs/thinking>).
fn has_minimal_level(model: &str) -> bool {
    !["gemini-4", "gemini-3.7-flash", "gemini-3.8-flash"]
        .iter()
        .any(|name| model.starts_with(name))
}

/// Whether the model has `XHIGH`, Gemini's highest level (there is no `max`).
fn has_xhigh_level(model: &str) -> bool {
    ["gemini-4-neon", "gemini-4-hydrogen", "gemini-helium"]
        .iter()
        .any(|name| model.starts_with(name))
}

/// `model` is lowercase, without `models/`.
fn map_gemini_thinking_level(model: &str, effort: ReasoningEffort) -> &'static str {
    match effort {
        ReasoningEffort::Low => "LOW",
        ReasoningEffort::Medium => "MEDIUM",
        ReasoningEffort::XHigh | ReasoningEffort::Max if has_xhigh_level(model) => "XHIGH",
        ReasoningEffort::High | ReasoningEffort::XHigh | ReasoningEffort::Max => "HIGH",
    }
}

/// Recursively strips JSON Schema keywords that Gemini's Protobuf `Schema` rejects
/// (such as `additionalProperties`, `$schema`, `$defs`, `examples`) while preserving
/// user-defined property names inside `properties`.
pub(super) fn sanitize_gemini_schema(schema: &Value) -> Value {
    let Some(obj) = schema.as_object() else {
        return schema.clone();
    };
    let mut out = serde_json::Map::new();
    let mut set_nullable = false;
    for (k, v) in obj {
        match k.as_str() {
            "additionalProperties"
            | "$schema"
            | "$id"
            | "$defs"
            | "definitions"
            | "examples"
            | "propertyNames"
            | "patternProperties"
            | "unevaluatedProperties"
            | "dependentRequired"
            | "dependentSchemas"
            | "minContains"
            | "maxContains"
            | "contentEncoding"
            | "contentMediaType"
            | "readOnly"
            | "writeOnly"
            | "deprecated" => continue,
            "const" => {
                out.insert("enum".to_string(), Value::Array(vec![v.clone()]));
            }
            "type" => {
                if let Some(arr) = v.as_array() {
                    let mut non_null = None;
                    for item in arr {
                        if item.as_str() == Some("null") {
                            set_nullable = true;
                        } else if non_null.is_none() {
                            non_null = item.as_str();
                        }
                    }
                    if let Some(t) = non_null {
                        out.insert("type".to_string(), Value::String(t.to_string()));
                    }
                } else {
                    out.insert(k.clone(), v.clone());
                }
            }
            "properties" => {
                if let Some(props) = v.as_object() {
                    let mut cleaned = serde_json::Map::new();
                    for (pk, pv) in props {
                        cleaned.insert(pk.clone(), sanitize_gemini_schema(pv));
                    }
                    out.insert(k.clone(), Value::Object(cleaned));
                }
            }
            "items" => {
                out.insert(k.clone(), sanitize_gemini_schema(v));
            }
            "anyOf" => {
                if let Some(arr) = v.as_array() {
                    out.insert(
                        k.clone(),
                        Value::Array(arr.iter().map(sanitize_gemini_schema).collect()),
                    );
                }
            }
            _ => {
                out.insert(k.clone(), v.clone());
            }
        }
    }
    if set_nullable {
        out.entry("nullable".to_string())
            .or_insert(Value::Bool(true));
    }
    Value::Object(out)
}

pub(super) fn encode_gemini_function_declaration(
    tool: &ToolDefinition,
) -> GeminiFunctionDeclaration {
    GeminiFunctionDeclaration {
        name: tool.name.clone(),
        description: tool.description.clone(),
        parameters: sanitize_gemini_schema(&tool.parameters),
    }
}

pub(super) fn encode_gemini_tool_choice(choice: &ToolChoice) -> GeminiToolConfig {
    let function_calling_config = match choice {
        ToolChoice::Auto => GeminiFunctionCallingConfig {
            mode: "AUTO",
            allowed_function_names: None,
        },
        ToolChoice::None => GeminiFunctionCallingConfig {
            mode: "NONE",
            allowed_function_names: None,
        },
        ToolChoice::Required => GeminiFunctionCallingConfig {
            mode: "ANY",
            allowed_function_names: None,
        },
        ToolChoice::Tool { name } => GeminiFunctionCallingConfig {
            mode: "ANY",
            allowed_function_names: Some(vec![name.clone()]),
        },
    };
    GeminiToolConfig {
        function_calling_config: Some(function_calling_config),
        include_server_side_tool_invocations: None,
    }
}

pub(super) fn build_generation_config(
    request: &ChatRequest,
    thinking_config: Option<GeminiThinkingConfig>,
) -> Option<GeminiGenerationConfig> {
    let stop_sequences = if request.stop_sequences.is_empty() {
        None
    } else {
        Some(request.stop_sequences.clone())
    };

    if stop_sequences.is_none()
        && request.max_tokens.is_none()
        && request.temperature.is_none()
        && request.top_p.is_none()
        && request.top_k.is_none()
        && thinking_config.is_none()
    {
        return None;
    }

    Some(GeminiGenerationConfig {
        stop_sequences,
        max_output_tokens: request.max_tokens,
        temperature: request.temperature,
        top_p: request.top_p,
        top_k: request.top_k,
        thinking_config,
    })
}

/// Documented placeholder for history without a signature (older turns, other models).
pub(super) const SKIP_SIGNATURE: &str = "skip_thought_signature_validator";

/// Gemini 3+ rejects a model turn whose first function call has no `thoughtSignature`. Turns
/// recorded before signatures were kept per call, or produced by another model, get the
/// documented placeholder so the conversation can continue.
pub(super) fn ensure_call_signature(model: &str, parts: &mut [GeminiPart]) {
    let m = model.trim_start_matches("models/").to_ascii_lowercase();
    if m.starts_with("gemini-1") || m.starts_with("gemini-2") {
        return;
    }
    if let Some(first) = parts.iter_mut().find(|p| p.function_call.is_some())
        && first.thought_signature.as_deref().is_none_or(str::is_empty)
    {
        first.thought_signature = Some(SKIP_SIGNATURE.to_string());
    }
}

/// Recovers the last whole signature if an older session stored multiple base64
/// `thoughtSignature` values concatenated together (e.g. `...=EqrT...==EpAK...`).
pub(super) fn sanitize_gemini_signature(sig: Option<&str>) -> Option<String> {
    let s = sig?.trim();
    if s.is_empty() {
        return None;
    }
    let trimmed = s.trim_end_matches('=');
    if let Some(pos) = trimmed.rfind('=') {
        let tail = &s[pos + 1..];
        if !tail.is_empty() {
            return Some(tail.to_string());
        }
        return None;
    }
    Some(s.to_string())
}

pub(super) fn is_gemini_replayable_part(v: &Value) -> bool {
    v.as_object().is_some_and(|obj| {
        obj.contains_key("toolCall")
            || obj.contains_key("toolResponse")
            || obj.contains_key("executableCode")
            || obj.contains_key("codeExecutionResult")
    })
}

pub(super) fn summarize_gemini_tool_response(res: &Value) -> String {
    if let Some(s) = res.get("response").and_then(Value::as_str) {
        return s.chars().take(160).collect();
    }
    if let Some(obj) = res.get("response").and_then(Value::as_object) {
        if let Some(arr) = obj.get("results").and_then(Value::as_array) {
            return format!("{} results", arr.len());
        }
        if let Some(s) = obj.get("output").and_then(Value::as_str) {
            return s.chars().take(160).collect();
        }
        if let Some(s) = obj.get("content").and_then(Value::as_str) {
            return s.chars().take(160).collect();
        }
    }
    "completed".to_string()
}

pub(super) fn encode_gemini_message(
    msg: &Message,
    call_names: &BTreeMap<String, String>,
) -> (String, Vec<GeminiPart>) {
    let role = match msg.role {
        Role::Assistant => "model".to_string(),
        Role::User | Role::Tool | Role::System => "user".to_string(),
    };

    let mut parts = Vec::new();
    for part in &msg.content {
        match part {
            ContentPart::Text { text, .. } => {
                parts.push(GeminiPart {
                    text: Some(text.clone()),
                    ..Default::default()
                });
            }
            ContentPart::Image { source } => match source {
                ImageSource::Attachment { .. } => {}
                ImageSource::Base64 { media_type, data } => {
                    parts.push(GeminiPart {
                        inline_data: Some(GeminiBlob {
                            mime_type: media_type.clone(),
                            data: data.clone(),
                        }),
                        ..Default::default()
                    });
                }
                ImageSource::Url { url } => {
                    parts.push(GeminiPart {
                        file_data: Some(GeminiFileData {
                            mime_type: None,
                            file_uri: url.clone(),
                        }),
                        ..Default::default()
                    });
                }
            },
            ContentPart::Document { source, .. } => match source {
                DocumentSource::Base64 { media_type, data } => {
                    parts.push(GeminiPart {
                        inline_data: Some(GeminiBlob {
                            mime_type: media_type.clone(),
                            data: data.clone(),
                        }),
                        ..Default::default()
                    });
                }
                DocumentSource::Url { url, media_type } => {
                    parts.push(GeminiPart {
                        file_data: Some(GeminiFileData {
                            mime_type: media_type.clone(),
                            file_uri: url.clone(),
                        }),
                        ..Default::default()
                    });
                }
                DocumentSource::FileId {
                    file_id,
                    media_type,
                    ..
                } => {
                    parts.push(GeminiPart {
                        file_data: Some(GeminiFileData {
                            mime_type: media_type.clone(),
                            file_uri: file_id.clone(),
                        }),
                        ..Default::default()
                    });
                }
            },
            ContentPart::Thinking {
                thinking,
                signature,
            } => {
                parts.push(GeminiPart {
                    text: if thinking.is_empty() {
                        None
                    } else {
                        Some(thinking.clone())
                    },
                    thought: Some(true),
                    thought_signature: sanitize_gemini_signature(signature.as_deref()),
                    ..Default::default()
                });
            }
            ContentPart::ToolCall(call) => {
                let args = match &call.arguments {
                    Value::Object(_) => call.arguments.clone(),
                    other => json!({ "input": other }),
                };
                parts.push(GeminiPart {
                    thought_signature: sanitize_gemini_signature(call.signature.as_deref()),
                    function_call: Some(GeminiFunctionCall {
                        id: if call.id.is_empty() {
                            None
                        } else {
                            Some(call.id.clone())
                        },
                        name: call.name.clone(),
                        args,
                    }),
                    ..Default::default()
                });
            }
            ContentPart::ToolResult(result) => {
                let name = result
                    .name
                    .clone()
                    .or_else(|| call_names.get(&result.tool_call_id).cloned())
                    .unwrap_or_else(|| result.tool_call_id.clone());

                let response_obj = if result.is_error {
                    json!({ "error": result.content })
                } else {
                    match serde_json::from_str::<Value>(&result.content) {
                        Ok(Value::Object(map)) => Value::Object(map),
                        _ => json!({ "output": result.content }),
                    }
                };

                // Inline pictures ride in the function response; web ones follow it as
                // `fileData` parts (function responses take inline data only).
                let mut inline = Vec::new();
                let mut linked = Vec::new();
                for image in &result.images {
                    match image {
                        ImageSource::Base64 { media_type, data } => inline.push(GeminiPart {
                            inline_data: Some(GeminiBlob {
                                mime_type: media_type.clone(),
                                data: data.clone(),
                            }),
                            ..Default::default()
                        }),
                        ImageSource::Url { url } => linked.push(GeminiPart {
                            file_data: Some(GeminiFileData {
                                mime_type: None,
                                file_uri: url.clone(),
                            }),
                            ..Default::default()
                        }),
                        ImageSource::Attachment { .. } => {}
                    }
                }
                parts.push(GeminiPart {
                    function_response: Some(GeminiFunctionResponse {
                        id: if result.tool_call_id.is_empty() {
                            None
                        } else {
                            Some(result.tool_call_id.clone())
                        },
                        name,
                        response: response_obj,
                        parts: inline,
                    }),
                    ..Default::default()
                });
                parts.extend(linked);
            }
            ContentPart::ServerToolUse {
                raw_provider_payload: Some(raw),
                ..
            }
            | ContentPart::ServerToolResult {
                raw_provider_payload: Some(raw),
                ..
            } => {
                // Replay Gemini server-side parts (`toolCall`, `toolResponse`,
                // `executableCode`, `codeExecutionResult`) verbatim with their original
                // `thoughtSignature`; cross-provider payloads do not match and are skipped.
                if is_gemini_replayable_part(raw)
                    && let Ok(mut gp) = serde_json::from_value::<GeminiPart>(raw.clone())
                {
                    gp.thought_signature =
                        sanitize_gemini_signature(gp.thought_signature.as_deref());
                    parts.push(gp);
                }
            }
            ContentPart::ServerToolUse { .. } | ContentPart::ServerToolResult { .. } => {}
        }
    }

    (role, parts)
}

pub(super) fn map_gemini_finish_reason(reason: &str, has_tool_calls: bool) -> StopReason {
    if has_tool_calls && reason == "STOP" {
        return StopReason::ToolUse;
    }
    match reason {
        "STOP" => StopReason::EndTurn,
        "MAX_TOKENS" => StopReason::MaxTokens,
        "SAFETY" | "RECITATION" | "BLOCKLIST" | "PROHIBITED_CONTENT" => StopReason::ContentFilter,
        other => StopReason::Other(other.to_string()),
    }
}

pub(super) fn map_gemini_usage(u: GeminiUsageMetadata) -> Usage {
    Usage {
        input_tokens: u.prompt_token_count,
        output_tokens: u.candidates_token_count,
        total_tokens: u.total_token_count,
        reasoning_tokens: u.thoughts_token_count,
        cache_read_tokens: u.cached_content_token_count,
        cache_creation_tokens: None,
        server_side_tool_usage: None,
    }
}

pub(super) fn parse_gemini_grounding_citations(meta: &Value) -> Vec<Citation> {
    let mut out = Vec::new();
    let Some(chunks) = meta.get("groundingChunks").and_then(Value::as_array) else {
        return out;
    };
    for chunk in chunks {
        if let Some(web) = chunk.get("web")
            && let Some(uri) = web.get("uri").and_then(Value::as_str)
            && !uri.trim().is_empty()
        {
            let title = web
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if !out.iter().any(|c: &Citation| c.url == uri) {
                out.push(Citation {
                    domain: extract_domain(uri),
                    url: uri.to_string(),
                    title,
                    snippet: None,
                    raw_provider_payload: Some(chunk.clone()),
                });
            }
        }
    }
    out
}

pub(super) fn parse_gemini_url_context_blocks(meta: &Value) -> Vec<ContentPart> {
    let mut out = Vec::new();
    let Some(entries) = meta.get("urlMetadata").and_then(Value::as_array) else {
        return out;
    };
    for (i, entry) in entries.iter().enumerate() {
        let url = entry
            .get("retrievedUrl")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let status = entry
            .get("urlRetrievalStatus")
            .and_then(Value::as_str)
            .unwrap_or("SUCCESS");
        let is_error = status.contains("ERROR") || status.contains("UNSAFE");
        let id = format!("url_ctx_{i}");
        out.push(ContentPart::ServerToolUse {
            id: id.clone(),
            name: "url_context".to_string(),
            action: Some("fetch".to_string()),
            input: json!({ "url": url }),
            raw_provider_payload: None,
        });
        out.push(ContentPart::ServerToolResult {
            tool_use_id: id,
            name: "url_context".to_string(),
            summary: format!("{url} ({status})"),
            is_error,
            raw_provider_payload: Some(entry.clone()),
        });
    }
    out
}

pub(super) fn parse_gemini_response(
    resp: GeminiGenerateContentResponse,
) -> Result<ChatResponse, Error> {
    let Some(candidate) = resp.candidates.into_iter().next() else {
        return Err(Error::api("Gemini response contained no candidates"));
    };

    let mut content = String::new();
    let mut thinking: Option<String> = None;
    let mut thinking_signature: Option<String> = None;
    let mut tool_calls = Vec::new();
    let mut server_tool_blocks = Vec::new();
    let mut citations = Vec::new();

    let mut saw_server_tool_parts = false;
    if let Some(cand_content) = candidate.content {
        for (pidx, part) in cand_content.parts.into_iter().enumerate() {
            let is_server_part = part.tool_call.is_some()
                || part.tool_response.is_some()
                || part.executable_code.is_some()
                || part.code_execution_result.is_some();
            let raw_part = if is_server_part {
                serde_json::to_value(&part).ok()
            } else {
                None
            };

            // A signature on a function/server-tool call belongs to that part;
            // others belong to the thinking/text turn. Never concatenate signatures.
            let sig = part.thought_signature.filter(|s| !s.is_empty());
            if part.function_call.is_none()
                && !is_server_part
                && let Some(sig) = &sig
            {
                thinking_signature = Some(sig.clone());
            }
            if let Some(text) = part.text {
                if part.thought.unwrap_or(false) {
                    if !text.is_empty() {
                        thinking.get_or_insert_with(String::new).push_str(&text);
                    }
                } else {
                    content.push_str(&text);
                }
            }
            if let Some(tc) = part.tool_call {
                saw_server_tool_parts = true;
                let id = tc
                    .get("id")
                    .and_then(Value::as_str)
                    .map(ToString::to_string)
                    .unwrap_or_else(|| format!("gemini_tool_{pidx}"));
                let tool_type = tc
                    .get("toolType")
                    .and_then(Value::as_str)
                    .unwrap_or("server_tool")
                    .to_string();
                let args = tc.get("args").cloned().unwrap_or_else(|| json!({}));
                server_tool_blocks.push(ContentPart::ServerToolUse {
                    id,
                    name: tool_type.clone(),
                    action: Some(tool_type),
                    input: args,
                    raw_provider_payload: raw_part.clone(),
                });
            }
            if let Some(tr) = part.tool_response {
                saw_server_tool_parts = true;
                let id = tr
                    .get("id")
                    .and_then(Value::as_str)
                    .map(ToString::to_string)
                    .unwrap_or_else(|| format!("gemini_tool_{}", pidx.saturating_sub(1)));
                let tool_type = tr
                    .get("toolType")
                    .and_then(Value::as_str)
                    .unwrap_or("server_tool")
                    .to_string();
                let summary = summarize_gemini_tool_response(&tr);
                server_tool_blocks.push(ContentPart::ServerToolResult {
                    tool_use_id: id,
                    name: tool_type,
                    summary,
                    is_error: false,
                    raw_provider_payload: raw_part.clone(),
                });
            }
            if let Some(code) = part.executable_code {
                saw_server_tool_parts = true;
                server_tool_blocks.push(ContentPart::ServerToolUse {
                    id: format!("code_exec_{pidx}"),
                    name: "code_execution".to_string(),
                    action: Some("execute".to_string()),
                    input: code,
                    raw_provider_payload: raw_part.clone(),
                });
            }
            if let Some(res) = part.code_execution_result {
                saw_server_tool_parts = true;
                let outcome = res
                    .get("outcome")
                    .and_then(Value::as_str)
                    .unwrap_or("OUTCOME_OK");
                let summary = res
                    .get("output")
                    .and_then(Value::as_str)
                    .unwrap_or(outcome)
                    .chars()
                    .take(160)
                    .collect();
                server_tool_blocks.push(ContentPart::ServerToolResult {
                    tool_use_id: format!("code_exec_{}", pidx.saturating_sub(1)),
                    name: "code_execution".to_string(),
                    summary,
                    is_error: outcome != "OUTCOME_OK",
                    raw_provider_payload: raw_part,
                });
            }
            if let Some(fc) = part.function_call {
                let idx = tool_calls.len();
                let id = fc.id.unwrap_or_else(|| format!("call_{idx}"));
                tool_calls.push(ToolCall {
                    id,
                    name: fc.name,
                    arguments: fc.args,
                    signature: sig.clone(),
                });
            }
        }
    }

    if let Some(gm) = &candidate.grounding_metadata {
        citations = parse_gemini_grounding_citations(gm);
        if !saw_server_tool_parts {
            if let Some(queries) = gm.get("webSearchQueries").and_then(Value::as_array)
                && !queries.is_empty()
            {
                server_tool_blocks.push(ContentPart::ServerToolUse {
                    id: "google_search_0".to_string(),
                    name: "google_search".to_string(),
                    action: Some("search".to_string()),
                    input: json!({ "queries": queries }),
                    raw_provider_payload: Some(gm.clone()),
                });
            }
            if !citations.is_empty() {
                server_tool_blocks.push(ContentPart::ServerToolResult {
                    tool_use_id: "google_search_0".to_string(),
                    name: "google_search".to_string(),
                    summary: format!("{} sources", citations.len()),
                    is_error: false,
                    raw_provider_payload: None,
                });
            }
        }
    }
    if !saw_server_tool_parts && let Some(uc) = &candidate.url_context_metadata {
        server_tool_blocks.extend(parse_gemini_url_context_blocks(uc));
    }

    let stop_reason = candidate
        .finish_reason
        .as_deref()
        .map(|r| map_gemini_finish_reason(r, !tool_calls.is_empty()));

    Ok(ChatResponse {
        title: None,
        id: resp.response_id,
        model: resp.model_version,
        content,
        thinking,
        thinking_signature,
        tool_calls,
        server_tool_blocks,
        citations,
        stop_reason,
        usage: resp.usage_metadata.map(map_gemini_usage),
    })
}
