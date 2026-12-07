use std::collections::VecDeque;

use futures_util::{Stream, StreamExt};
use serde_json::Value;

use super::*;
pub(super) struct GeminiStreamState<S> {
    sse: S,
    queue: VecDeque<Result<StreamEvent, Error>>,
    started: bool,
    next_tool_index: usize,
    saw_server_tool_parts: bool,
    latest_thinking_signature: Option<String>,
    finish_reason: Option<String>,
    usage: Option<Usage>,
    done: bool,
}

pub(super) fn gemini_sse_to_events<S>(
    sse: S,
) -> impl Stream<Item = Result<StreamEvent, Error>> + Send + 'static
where
    S: Stream<Item = Result<crate::sse::SseEvent, Error>> + Send + Unpin + 'static,
{
    let state = GeminiStreamState {
        sse,
        queue: VecDeque::new(),
        started: false,
        next_tool_index: 0,
        saw_server_tool_parts: false,
        latest_thinking_signature: None,
        finish_reason: None,
        usage: None,
        done: false,
    };

    futures_util::stream::unfold(state, |mut st| async move {
        loop {
            if let Some(item) = st.queue.pop_front() {
                return Some((item, st));
            }
            if st.done {
                return None;
            }

            match st.sse.next().await {
                Some(Ok(event)) => {
                    let data = event.data.trim();
                    if data.is_empty() {
                        continue;
                    }
                    if data == "[DONE]" {
                        finish_gemini_stream(&mut st);
                        continue;
                    }

                    let raw: Value = match serde_json::from_str(data) {
                        Ok(v) => v,
                        Err(e) => {
                            st.done = true;
                            return Some((Err(Error::Serialization(e)), st));
                        }
                    };

                    if raw.get("error").is_some() {
                        let msg = extract_error_message_from_value(&raw)
                            .unwrap_or_else(|| "Gemini stream error".to_string());
                        st.done = true;
                        return Some((Err(Error::api(msg)), st));
                    }

                    let chunk: GeminiGenerateContentResponse = match serde_json::from_value(raw) {
                        Ok(c) => c,
                        Err(e) => {
                            st.done = true;
                            return Some((Err(Error::Serialization(e)), st));
                        }
                    };

                    if !st.started && (chunk.response_id.is_some() || chunk.model_version.is_some())
                    {
                        st.started = true;
                        st.queue.push_back(Ok(StreamEvent::MessageStart {
                            id: chunk.response_id,
                            model: chunk.model_version,
                        }));
                    }

                    if let Some(candidate) = chunk.candidates.into_iter().next() {
                        if let Some(cand_content) = candidate.content {
                            for part in cand_content.parts {
                                let is_server_part = part.tool_call.is_some()
                                    || part.tool_response.is_some()
                                    || part.executable_code.is_some()
                                    || part.code_execution_result.is_some();
                                let raw_part = if is_server_part {
                                    serde_json::to_value(&part).ok()
                                } else {
                                    None
                                };
                                // Gemini emits a complete base64 `thoughtSignature` per part (never
                                // chunked deltas). Signatures on server-tool parts stay on those
                                // parts via `raw_provider_payload`; others update the turn's latest
                                // thinking signature emitted once at stream end.
                                let sig = part.thought_signature.filter(|s| !s.is_empty());
                                if part.function_call.is_none()
                                    && !is_server_part
                                    && let Some(sig) = &sig
                                {
                                    st.latest_thinking_signature = Some(sig.clone());
                                }
                                if let Some(text) = part.text
                                    && !text.is_empty()
                                {
                                    if part.thought.unwrap_or(false) {
                                        st.queue.push_back(Ok(StreamEvent::ThinkingDelta(text)));
                                    } else {
                                        st.queue.push_back(Ok(StreamEvent::TextDelta(text)));
                                    }
                                }
                                if let Some(tc) = part.tool_call {
                                    st.saw_server_tool_parts = true;
                                    let id = tc
                                        .get("id")
                                        .and_then(Value::as_str)
                                        .unwrap_or("gemini_tool")
                                        .to_string();
                                    let tool_type = tc
                                        .get("toolType")
                                        .and_then(Value::as_str)
                                        .unwrap_or("server_tool")
                                        .to_string();
                                    let args = tc.get("args").cloned().unwrap_or_else(|| json!({}));
                                    st.queue.push_back(Ok(StreamEvent::ServerToolUse {
                                        id,
                                        name: tool_type.clone(),
                                        action: Some(tool_type),
                                        input: args,
                                        raw_provider_payload: raw_part.clone(),
                                    }));
                                }
                                if let Some(tr) = part.tool_response {
                                    st.saw_server_tool_parts = true;
                                    let id = tr
                                        .get("id")
                                        .and_then(Value::as_str)
                                        .unwrap_or("gemini_tool")
                                        .to_string();
                                    let tool_type = tr
                                        .get("toolType")
                                        .and_then(Value::as_str)
                                        .unwrap_or("server_tool")
                                        .to_string();
                                    let summary = summarize_gemini_tool_response(&tr);
                                    st.queue.push_back(Ok(StreamEvent::ServerToolResult {
                                        tool_use_id: id,
                                        name: tool_type,
                                        summary,
                                        is_error: false,
                                        raw_provider_payload: raw_part.clone(),
                                    }));
                                }
                                if let Some(code) = part.executable_code {
                                    st.saw_server_tool_parts = true;
                                    st.queue.push_back(Ok(StreamEvent::ServerToolUse {
                                        id: "code_exec".to_string(),
                                        name: "code_execution".to_string(),
                                        action: Some("execute".to_string()),
                                        input: code,
                                        raw_provider_payload: raw_part.clone(),
                                    }));
                                }
                                if let Some(res) = part.code_execution_result {
                                    st.saw_server_tool_parts = true;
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
                                    st.queue.push_back(Ok(StreamEvent::ServerToolResult {
                                        tool_use_id: "code_exec".to_string(),
                                        name: "code_execution".to_string(),
                                        summary,
                                        is_error: outcome != "OUTCOME_OK",
                                        raw_provider_payload: raw_part,
                                    }));
                                }
                                if let Some(fc) = part.function_call {
                                    let idx = st.next_tool_index;
                                    st.next_tool_index += 1;
                                    let id = fc.id.unwrap_or_else(|| format!("call_{idx}"));
                                    let args_str = serde_json::to_string(&fc.args)
                                        .unwrap_or_else(|_| "{}".to_string());
                                    st.queue.push_back(Ok(StreamEvent::ToolCallStart {
                                        index: idx,
                                        id,
                                        name: fc.name,
                                    }));
                                    st.queue.push_back(Ok(StreamEvent::ToolCallDelta {
                                        index: idx,
                                        arguments_delta: args_str,
                                    }));
                                    if let Some(signature) = sig {
                                        st.queue.push_back(Ok(StreamEvent::ToolCallSignature {
                                            index: idx,
                                            signature,
                                        }));
                                    }
                                    st.queue
                                        .push_back(Ok(StreamEvent::ToolCallEnd { index: idx }));
                                }
                            }
                        }

                        if let Some(gm) = &candidate.grounding_metadata {
                            let cites = parse_gemini_grounding_citations(gm);
                            if !st.saw_server_tool_parts {
                                if let Some(queries) =
                                    gm.get("webSearchQueries").and_then(Value::as_array)
                                    && !queries.is_empty()
                                {
                                    st.queue.push_back(Ok(StreamEvent::ServerToolUse {
                                        id: "google_search_0".to_string(),
                                        name: "google_search".to_string(),
                                        action: Some("search".to_string()),
                                        input: json!({ "queries": queries }),
                                        raw_provider_payload: Some(gm.clone()),
                                    }));
                                }
                                if !cites.is_empty() {
                                    st.queue.push_back(Ok(StreamEvent::ServerToolResult {
                                        tool_use_id: "google_search_0".to_string(),
                                        name: "google_search".to_string(),
                                        summary: format!("{} sources", cites.len()),
                                        is_error: false,
                                        raw_provider_payload: None,
                                    }));
                                }
                            }
                            for c in cites {
                                st.queue.push_back(Ok(StreamEvent::Citation(c)));
                            }
                        }
                        if !st.saw_server_tool_parts
                            && let Some(uc) = &candidate.url_context_metadata
                        {
                            for block in parse_gemini_url_context_blocks(uc) {
                                match block {
                                    ContentPart::ServerToolUse {
                                        id,
                                        name,
                                        action,
                                        input,
                                        raw_provider_payload,
                                    } => {
                                        st.queue.push_back(Ok(StreamEvent::ServerToolUse {
                                            id,
                                            name,
                                            action,
                                            input,
                                            raw_provider_payload,
                                        }));
                                    }
                                    ContentPart::ServerToolResult {
                                        tool_use_id,
                                        name,
                                        summary,
                                        is_error,
                                        raw_provider_payload,
                                    } => {
                                        st.queue.push_back(Ok(StreamEvent::ServerToolResult {
                                            tool_use_id,
                                            name,
                                            summary,
                                            is_error,
                                            raw_provider_payload,
                                        }));
                                    }
                                    _ => {}
                                }
                            }
                        }

                        if let Some(reason) = candidate.finish_reason {
                            st.finish_reason = Some(reason);
                        }
                    }

                    if let Some(usage) = chunk.usage_metadata {
                        st.usage = Some(map_gemini_usage(usage));
                    }
                }
                Some(Err(err)) => {
                    st.done = true;
                    return Some((Err(err), st));
                }
                None => {
                    finish_gemini_stream(&mut st);
                }
            }
        }
    })
}

pub(super) fn finish_gemini_stream<S>(st: &mut GeminiStreamState<S>) {
    st.done = true;
    if let Some(sig) = st.latest_thinking_signature.take() {
        st.queue
            .push_back(Ok(StreamEvent::ThinkingSignatureDelta(sig)));
    }
    if let Some(usage) = st.usage.take() {
        st.queue.push_back(Ok(StreamEvent::Usage(usage)));
    }
    let has_tools = st.next_tool_index > 0;
    let stop_reason = st
        .finish_reason
        .take()
        .as_deref()
        .map(|r| map_gemini_finish_reason(r, has_tools));
    st.queue.push_back(Ok(StreamEvent::Done { stop_reason }));
}
