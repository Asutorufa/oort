use std::collections::VecDeque;

use futures_util::{Stream, StreamExt};
use serde_json::Value;

use super::*;
pub(super) struct OpenAIStreamState<S> {
    sse: S,
    queue: VecDeque<Result<StreamEvent, Error>>,
    started: bool,
    open_tool_calls: BTreeSet<usize>,
    finish_reason: Option<StopReason>,
    done: bool,
    /// Read MiniMax `reasoning_details`, which may repeat the text so far.
    split_reasoning: bool,
    reasoning_seen: String,
}

pub(super) fn openai_sse_to_events<S>(
    sse: S,
    split_reasoning: bool,
) -> impl Stream<Item = Result<StreamEvent, Error>> + Send + 'static
where
    S: Stream<Item = Result<crate::sse::SseEvent, Error>> + Send + Unpin + 'static,
{
    let state = OpenAIStreamState {
        sse,
        queue: VecDeque::new(),
        started: false,
        open_tool_calls: BTreeSet::new(),
        finish_reason: None,
        done: false,
        split_reasoning,
        reasoning_seen: String::new(),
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
                        flush_openai_end(&mut st);
                        continue;
                    }

                    // Check for in-stream error object before decoding chunk
                    let raw: Value = match serde_json::from_str(data) {
                        Ok(v) => v,
                        Err(e) => {
                            st.done = true;
                            return Some((Err(Error::Serialization(e)), st));
                        }
                    };

                    if raw.get("error").is_some() {
                        let msg = extract_error_message_from_value(&raw)
                            .unwrap_or_else(|| "OpenAI stream error".to_string());
                        st.done = true;
                        return Some((Err(Error::api(msg)), st));
                    }

                    // Extract Qwen `search_info.search_results` citations if present on chunk
                    if let Some(results) = raw
                        .pointer("/search_info/search_results")
                        .and_then(Value::as_array)
                    {
                        for item in results {
                            if let Some(url) = item.get("url").and_then(Value::as_str)
                                && !url.trim().is_empty()
                            {
                                let title = item
                                    .get("title")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_string();
                                st.queue.push_back(Ok(StreamEvent::Citation(Citation {
                                    domain: extract_domain(url),
                                    url: url.to_string(),
                                    title,
                                    snippet: None,
                                    raw_provider_payload: Some(item.clone()),
                                })));
                            }
                        }
                    }

                    // Extract Z.ai / BigModel top-level `web_search` citations if present on chunk
                    if let Some(results) = raw.get("web_search").and_then(Value::as_array) {
                        for item in results {
                            if let Some(citation) = parse_zai_web_search_citation(item) {
                                st.queue.push_back(Ok(StreamEvent::Citation(citation)));
                            }
                        }
                    }

                    let chunk: OpenAIStreamChunk = match serde_json::from_value(raw) {
                        Ok(c) => c,
                        Err(e) => {
                            st.done = true;
                            return Some((Err(Error::Serialization(e)), st));
                        }
                    };

                    if !st.started && (chunk.id.is_some() || chunk.model.is_some()) {
                        st.started = true;
                        st.queue.push_back(Ok(StreamEvent::MessageStart {
                            id: chunk.id,
                            model: chunk.model,
                        }));
                    }

                    if let Some(choice) = chunk.choices.into_iter().next() {
                        // Some gateways send an empty `reasoning_content` beside the
                        // field that carries the text, so take the first non-empty one.
                        if let Some(thinking) = [
                            choice.delta.reasoning_content,
                            choice.delta.reasoning,
                            choice.delta.thought,
                        ]
                        .into_iter()
                        .flatten()
                        .find(|t| !t.is_empty())
                        {
                            st.queue.push_back(Ok(StreamEvent::ThinkingDelta(thinking)));
                        } else if st.split_reasoning {
                            let text =
                                reasoning_details_text(choice.delta.reasoning_details.as_ref());
                            let delta = match text.strip_prefix(&st.reasoning_seen) {
                                Some(rest) if !st.reasoning_seen.is_empty() => rest.to_string(),
                                _ => text,
                            };
                            if !delta.is_empty() {
                                st.reasoning_seen.push_str(&delta);
                                st.queue.push_back(Ok(StreamEvent::ThinkingDelta(delta)));
                            }
                        }

                        if let Some(content) = choice.delta.content
                            && !content.is_empty()
                        {
                            st.queue.push_back(Ok(StreamEvent::TextDelta(content)));
                        }

                        for tc in choice.delta.tool_calls {
                            let idx = tc.index;
                            if st.open_tool_calls.insert(idx) {
                                let name = tc
                                    .function
                                    .as_ref()
                                    .and_then(|f| f.name.clone())
                                    .unwrap_or_default();
                                st.queue.push_back(Ok(StreamEvent::ToolCallStart {
                                    index: idx,
                                    id: tc.id.unwrap_or_default(),
                                    name,
                                }));
                            }
                            if let Some(args) = tc.function.and_then(|f| f.arguments)
                                && !args.is_empty()
                            {
                                st.queue.push_back(Ok(StreamEvent::ToolCallDelta {
                                    index: idx,
                                    arguments_delta: args,
                                }));
                            }
                        }

                        if let Some(title) = title_of(choice.delta.title.as_ref()) {
                            st.queue.push_back(Ok(StreamEvent::Title(title)));
                        }

                        for ann in &choice.delta.annotations {
                            if let Some(c) = parse_url_citation(ann) {
                                st.queue.push_back(Ok(StreamEvent::Citation(c)));
                            }
                        }

                        if let Some(reason) = choice.finish_reason {
                            st.finish_reason = Some(map_openai_finish_reason(&reason));
                        }
                    }

                    if let Some(usage) = chunk.usage {
                        st.queue
                            .push_back(Ok(StreamEvent::Usage(map_openai_usage(usage))));
                    }
                }
                Some(Err(err)) => {
                    st.done = true;
                    return Some((Err(err), st));
                }
                None => {
                    flush_openai_end(&mut st);
                }
            }
        }
    })
}

pub(super) fn flush_openai_end<S>(st: &mut OpenAIStreamState<S>) {
    st.done = true;
    let open = std::mem::take(&mut st.open_tool_calls);
    for idx in open {
        st.queue
            .push_back(Ok(StreamEvent::ToolCallEnd { index: idx }));
    }
    st.queue.push_back(Ok(StreamEvent::Done {
        stop_reason: st.finish_reason.take(),
    }));
}
