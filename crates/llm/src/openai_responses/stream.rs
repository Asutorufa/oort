use std::collections::VecDeque;

use futures_util::{Stream, StreamExt};
use serde_json::Value;

use super::*;
pub(super) fn append_thinking(target: &mut Option<String>, value: &str) {
    if value.is_empty() {
        return;
    }
    target.get_or_insert_with(String::new).push_str(value);
}

pub(super) struct ResponsesStreamState<S> {
    sse: S,
    queue: VecDeque<Result<StreamEvent, Error>>,
    open_tool_calls: BTreeSet<usize>,
    had_tool_calls: bool,
    saw_annotation_citation: bool,
    fallback_citations: Vec<Citation>,
    done: bool,
}

pub(super) fn responses_sse_to_events<S>(
    sse: S,
) -> impl Stream<Item = Result<StreamEvent, Error>> + Send + 'static
where
    S: Stream<Item = Result<crate::sse::SseEvent, Error>> + Send + Unpin + 'static,
{
    let state = ResponsesStreamState {
        sse,
        queue: VecDeque::new(),
        open_tool_calls: BTreeSet::new(),
        had_tool_calls: false,
        saw_annotation_citation: false,
        fallback_citations: Vec::new(),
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
                        finish_responses_stream(&mut st, None);
                        continue;
                    }

                    let value: Value = match serde_json::from_str(data) {
                        Ok(v) => v,
                        Err(e) => {
                            st.done = true;
                            return Some((Err(Error::Serialization(e)), st));
                        }
                    };

                    let event_type = value
                        .get("type")
                        .and_then(Value::as_str)
                        .or(event.event.as_deref());

                    match event_type {
                        Some("response.created") => {
                            let id = value
                                .pointer("/response/id")
                                .and_then(Value::as_str)
                                .map(ToString::to_string);
                            let model = value
                                .pointer("/response/model")
                                .and_then(Value::as_str)
                                .map(ToString::to_string);
                            st.queue
                                .push_back(Ok(StreamEvent::MessageStart { id, model }));
                        }
                        Some("response.output_item.added") => {
                            if value.pointer("/item/type").and_then(Value::as_str)
                                == Some("function_call")
                            {
                                let idx = value
                                    .get("output_index")
                                    .and_then(Value::as_u64)
                                    .unwrap_or(0)
                                    as usize;
                                let id = value
                                    .pointer("/item/call_id")
                                    .or_else(|| value.pointer("/item/id"))
                                    .and_then(Value::as_str)
                                    .unwrap_or_default()
                                    .to_string();
                                let name = value
                                    .pointer("/item/name")
                                    .and_then(Value::as_str)
                                    .unwrap_or_default()
                                    .to_string();
                                st.open_tool_calls.insert(idx);
                                st.had_tool_calls = true;
                                st.queue.push_back(Ok(StreamEvent::ToolCallStart {
                                    index: idx,
                                    id,
                                    name,
                                }));
                            }
                        }
                        Some("response.output_text.delta") => {
                            if let Some(delta) = value.get("delta").and_then(Value::as_str)
                                && !delta.is_empty()
                            {
                                st.queue
                                    .push_back(Ok(StreamEvent::TextDelta(delta.to_string())));
                            }
                        }
                        Some(
                            "response.reasoning.delta"
                            | "response.reasoning_summary.delta"
                            | "response.reasoning_summary_text.delta"
                            | "response.reasoning_text.delta",
                        ) => {
                            if let Some(delta) = value
                                .get("delta")
                                .and_then(Value::as_str)
                                .or_else(|| value.get("text").and_then(Value::as_str))
                                && !delta.is_empty()
                            {
                                st.queue
                                    .push_back(Ok(StreamEvent::ThinkingDelta(delta.to_string())));
                            }
                        }
                        Some("response.function_call_arguments.delta") => {
                            let idx = value
                                .get("output_index")
                                .and_then(Value::as_u64)
                                .unwrap_or(0) as usize;
                            if let Some(delta) = value.get("delta").and_then(Value::as_str)
                                && !delta.is_empty()
                            {
                                st.queue.push_back(Ok(StreamEvent::ToolCallDelta {
                                    index: idx,
                                    arguments_delta: delta.to_string(),
                                }));
                            }
                        }
                        Some("response.output_text.annotation.added") => {
                            if let Some(ann) = value.get("annotation")
                                && let Some(c) = parse_url_citation(ann)
                            {
                                st.saw_annotation_citation = true;
                                st.queue.push_back(Ok(StreamEvent::Citation(c)));
                            }
                        }
                        Some("response.output_item.done") => {
                            if let Some(item) = value.get("item") {
                                let item_type =
                                    item.get("type").and_then(Value::as_str).unwrap_or("");
                                if item_type == "function_call" {
                                    let idx = value
                                        .get("output_index")
                                        .and_then(Value::as_u64)
                                        .unwrap_or(0)
                                        as usize;
                                    if st.open_tool_calls.remove(&idx) {
                                        st.queue
                                            .push_back(Ok(StreamEvent::ToolCallEnd { index: idx }));
                                    }
                                } else if let Some((use_block, res_block)) =
                                    parse_responses_server_tool_item(item)
                                {
                                    parse_web_search_action_sources(
                                        item,
                                        &mut st.fallback_citations,
                                    );
                                    if let ContentPart::ServerToolUse {
                                        id,
                                        name,
                                        action,
                                        input,
                                        raw_provider_payload,
                                    } = use_block
                                    {
                                        st.queue.push_back(Ok(StreamEvent::ServerToolUse {
                                            id,
                                            name,
                                            action,
                                            input,
                                            raw_provider_payload,
                                        }));
                                    }
                                    if let Some(ContentPart::ServerToolResult {
                                        tool_use_id,
                                        name,
                                        summary,
                                        is_error,
                                        raw_provider_payload,
                                    }) = res_block
                                    {
                                        st.queue.push_back(Ok(StreamEvent::ServerToolResult {
                                            tool_use_id,
                                            name,
                                            summary,
                                            is_error,
                                            raw_provider_payload,
                                        }));
                                    }
                                } else if item_type == "message"
                                    && let Some(parts) =
                                        item.get("content").and_then(Value::as_array)
                                {
                                    for part in parts {
                                        if let Some(anns) =
                                            part.get("annotations").and_then(Value::as_array)
                                        {
                                            for ann in anns {
                                                if let Some(c) = parse_url_citation(ann) {
                                                    st.saw_annotation_citation = true;
                                                    st.queue
                                                        .push_back(Ok(StreamEvent::Citation(c)));
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        Some("response.completed" | "response.done") => {
                            if let Some(usage_val) = value.pointer("/response/usage")
                                && let Ok(usage) =
                                    serde_json::from_value::<ResponsesUsage>(usage_val.clone())
                            {
                                st.queue
                                    .push_back(Ok(StreamEvent::Usage(map_responses_usage(usage))));
                            }
                            if let Some(title) = title_of(value.pointer("/response/title")) {
                                st.queue.push_back(Ok(StreamEvent::Title(title)));
                            }
                            let stop_reason = if st.had_tool_calls {
                                Some(StopReason::ToolUse)
                            } else {
                                Some(StopReason::EndTurn)
                            };
                            finish_responses_stream(&mut st, stop_reason);
                        }
                        Some("response.failed" | "response.incomplete" | "error") => {
                            let msg = extract_error_message_from_value(&value)
                                .or_else(|| {
                                    // `incomplete` carries a reason instead of an error.
                                    value
                                        .pointer("/response/incomplete_details/reason")
                                        .and_then(Value::as_str)
                                        .map(|r| format!("OpenAI Responses incomplete: {r}"))
                                })
                                .unwrap_or_else(|| "OpenAI Responses stream error".to_string());
                            st.done = true;
                            return Some((Err(Error::api(msg)), st));
                        }
                        _ => {}
                    }
                }
                Some(Err(err)) => {
                    st.done = true;
                    return Some((Err(err), st));
                }
                None => {
                    finish_responses_stream(&mut st, None);
                }
            }
        }
    })
}

pub(super) fn finish_responses_stream<S>(
    st: &mut ResponsesStreamState<S>,
    stop_reason: Option<StopReason>,
) {
    st.done = true;
    if !st.saw_annotation_citation {
        for c in std::mem::take(&mut st.fallback_citations) {
            st.queue.push_back(Ok(StreamEvent::Citation(c)));
        }
    }
    let open = std::mem::take(&mut st.open_tool_calls);
    for idx in open {
        st.queue
            .push_back(Ok(StreamEvent::ToolCallEnd { index: idx }));
    }
    let reason = stop_reason.or(if st.had_tool_calls {
        Some(StopReason::ToolUse)
    } else {
        None
    });
    st.queue.push_back(Ok(StreamEvent::Done {
        stop_reason: reason,
    }));
}
