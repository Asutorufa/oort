use std::collections::VecDeque;

use futures_util::{Stream, StreamExt};
use serde_json::Value;

use super::*;
pub(super) struct PendingServerToolBlock {
    id: String,
    name: String,
    partial_json: String,
    raw_block: Value,
}

pub(super) struct AnthropicStreamState<S> {
    sse: S,
    queue: VecDeque<Result<StreamEvent, Error>>,
    /// Maps Anthropic content block index -> tool call ordinal index.
    tool_block_indices: BTreeMap<usize, usize>,
    /// Maps Anthropic content block index -> in-progress server_tool_use block.
    server_tool_blocks: BTreeMap<usize, PendingServerToolBlock>,
    next_tool_index: usize,
    usage: AnthropicUsage,
    has_usage: bool,
    stop_reason: Option<StopReason>,
    done: bool,
}

pub(super) fn anthropic_sse_to_events<S>(
    sse: S,
) -> impl Stream<Item = Result<StreamEvent, Error>> + Send + 'static
where
    S: Stream<Item = Result<crate::sse::SseEvent, Error>> + Send + Unpin + 'static,
{
    let state = AnthropicStreamState {
        sse,
        queue: VecDeque::new(),
        tool_block_indices: BTreeMap::new(),
        server_tool_blocks: BTreeMap::new(),
        next_tool_index: 0,
        usage: AnthropicUsage::default(),
        has_usage: false,
        stop_reason: None,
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
                        finish_anthropic_stream(&mut st);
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
                        Some("message_start") => {
                            let msg = value.get("message");
                            let id = msg
                                .and_then(|m| m.get("id"))
                                .and_then(Value::as_str)
                                .map(ToString::to_string);
                            let model = msg
                                .and_then(|m| m.get("model"))
                                .and_then(Value::as_str)
                                .map(ToString::to_string);
                            if let Some(usage_val) = msg.and_then(|m| m.get("usage"))
                                && let Ok(u) =
                                    serde_json::from_value::<AnthropicUsage>(usage_val.clone())
                            {
                                st.usage = u;
                                st.has_usage = true;
                            }
                            st.queue
                                .push_back(Ok(StreamEvent::MessageStart { id, model }));
                        }
                        Some("content_block_start") => {
                            let block_idx =
                                value.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                            if let Some(block) = value.get("content_block") {
                                match block.get("type").and_then(Value::as_str) {
                                    Some("tool_use") => {
                                        let tool_idx = st.next_tool_index;
                                        st.next_tool_index += 1;
                                        st.tool_block_indices.insert(block_idx, tool_idx);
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
                                        st.queue.push_back(Ok(StreamEvent::ToolCallStart {
                                            index: tool_idx,
                                            id,
                                            name,
                                        }));
                                    }
                                    Some("text") => {
                                        if let Some(t) = block.get("text").and_then(Value::as_str)
                                            && !t.is_empty()
                                        {
                                            st.queue.push_back(Ok(StreamEvent::TextDelta(
                                                t.to_string(),
                                            )));
                                        }
                                    }
                                    Some("thinking") => {
                                        if let Some(t) =
                                            block.get("thinking").and_then(Value::as_str)
                                            && !t.is_empty()
                                        {
                                            st.queue.push_back(Ok(StreamEvent::ThinkingDelta(
                                                t.to_string(),
                                            )));
                                        }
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
                                        st.server_tool_blocks.insert(
                                            block_idx,
                                            PendingServerToolBlock {
                                                id,
                                                name,
                                                partial_json: String::new(),
                                                raw_block: block.clone(),
                                            },
                                        );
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
                                        let (summary, is_error) =
                                            summarize_anthropic_server_result(block);
                                        st.queue.push_back(Ok(StreamEvent::ServerToolResult {
                                            tool_use_id,
                                            name: t.to_string(),
                                            summary,
                                            is_error,
                                            raw_provider_payload: Some(block.clone()),
                                        }));
                                    }
                                    _ => {}
                                }
                            }
                        }
                        Some("content_block_delta") => {
                            let block_idx =
                                value.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                            if let Some(delta) = value.get("delta") {
                                match delta.get("type").and_then(Value::as_str) {
                                    Some("text_delta") => {
                                        if let Some(t) = delta.get("text").and_then(Value::as_str)
                                            && !t.is_empty()
                                        {
                                            st.queue.push_back(Ok(StreamEvent::TextDelta(
                                                t.to_string(),
                                            )));
                                        }
                                    }
                                    Some("thinking_delta") => {
                                        if let Some(t) =
                                            delta.get("thinking").and_then(Value::as_str)
                                            && !t.is_empty()
                                        {
                                            st.queue.push_back(Ok(StreamEvent::ThinkingDelta(
                                                t.to_string(),
                                            )));
                                        }
                                    }
                                    Some("signature_delta") => {
                                        if let Some(sig) =
                                            delta.get("signature").and_then(Value::as_str)
                                            && !sig.is_empty()
                                        {
                                            st.queue.push_back(Ok(
                                                StreamEvent::ThinkingSignatureDelta(
                                                    sig.to_string(),
                                                ),
                                            ));
                                        }
                                    }
                                    Some("input_json_delta") => {
                                        if let Some(partial) =
                                            delta.get("partial_json").and_then(Value::as_str)
                                            && !partial.is_empty()
                                        {
                                            if let Some(&tool_idx) =
                                                st.tool_block_indices.get(&block_idx)
                                            {
                                                st.queue.push_back(Ok(
                                                    StreamEvent::ToolCallDelta {
                                                        index: tool_idx,
                                                        arguments_delta: partial.to_string(),
                                                    },
                                                ));
                                            } else if let Some(pending) =
                                                st.server_tool_blocks.get_mut(&block_idx)
                                            {
                                                pending.partial_json.push_str(partial);
                                            }
                                        }
                                    }
                                    Some("citations_delta") => {
                                        if let Some(cite) = delta.get("citation")
                                            && let Some(parsed) = parse_anthropic_citation(cite)
                                        {
                                            st.queue.push_back(Ok(StreamEvent::Citation(parsed)));
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                        Some("content_block_stop") => {
                            let block_idx =
                                value.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                            if let Some(tool_idx) = st.tool_block_indices.remove(&block_idx) {
                                st.queue
                                    .push_back(Ok(StreamEvent::ToolCallEnd { index: tool_idx }));
                            }
                            if let Some(mut pending) = st.server_tool_blocks.remove(&block_idx) {
                                let input = if pending.partial_json.trim().is_empty() {
                                    pending
                                        .raw_block
                                        .get("input")
                                        .cloned()
                                        .unwrap_or_else(|| json!({}))
                                } else {
                                    serde_json::from_str::<Value>(&pending.partial_json)
                                        .unwrap_or_else(|_| json!({ "raw": pending.partial_json }))
                                };
                                if let Some(obj) = pending.raw_block.as_object_mut() {
                                    obj.insert("input".to_string(), input.clone());
                                }
                                st.queue.push_back(Ok(StreamEvent::ServerToolUse {
                                    id: pending.id,
                                    name: pending.name,
                                    action: None,
                                    input,
                                    raw_provider_payload: Some(pending.raw_block),
                                }));
                            }
                        }
                        Some("message_delta") => {
                            if let Some(title) = title_of(value.pointer("/delta/title")) {
                                st.queue.push_back(Ok(StreamEvent::Title(title)));
                            }
                            if let Some(reason) =
                                value.pointer("/delta/stop_reason").and_then(Value::as_str)
                            {
                                st.stop_reason = Some(map_anthropic_stop_reason(reason));
                            }
                            if let Some(usage_val) = value.get("usage") {
                                if let Some(out) =
                                    usage_val.get("output_tokens").and_then(Value::as_u64)
                                {
                                    st.usage.output_tokens = out;
                                    st.has_usage = true;
                                }
                                if let Some(inp) =
                                    usage_val.get("input_tokens").and_then(Value::as_u64)
                                {
                                    st.usage.input_tokens = inp;
                                    st.has_usage = true;
                                }
                                if let Some(cr) = usage_val
                                    .get("cache_read_input_tokens")
                                    .and_then(Value::as_u64)
                                {
                                    st.usage.cache_read_tokens_set(cr);
                                    st.has_usage = true;
                                }
                                if let Some(cc) = usage_val
                                    .get("cache_creation_input_tokens")
                                    .and_then(Value::as_u64)
                                {
                                    st.usage.cache_creation_tokens_set(cc);
                                    st.has_usage = true;
                                }
                            }
                        }
                        Some("message_stop") => {
                            finish_anthropic_stream(&mut st);
                        }
                        Some("error") => {
                            let msg = extract_error_message_from_value(&value)
                                .unwrap_or_else(|| "Anthropic stream error".to_string());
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
                    finish_anthropic_stream(&mut st);
                }
            }
        }
    })
}

impl AnthropicUsage {
    fn cache_read_tokens_set(&mut self, value: u64) {
        self.cache_read_input_tokens = Some(value);
    }

    fn cache_creation_tokens_set(&mut self, value: u64) {
        self.cache_creation_input_tokens = Some(value);
    }
}

pub(super) fn finish_anthropic_stream<S>(st: &mut AnthropicStreamState<S>) {
    st.done = true;
    let remaining = std::mem::take(&mut st.tool_block_indices);
    for (_, tool_idx) in remaining {
        st.queue
            .push_back(Ok(StreamEvent::ToolCallEnd { index: tool_idx }));
    }
    if st.has_usage {
        st.queue
            .push_back(Ok(StreamEvent::Usage(map_anthropic_usage(&st.usage))));
    }
    st.queue.push_back(Ok(StreamEvent::Done {
        stop_reason: st.stop_reason.take(),
    }));
}
