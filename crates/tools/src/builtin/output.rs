//! Early spill for `web_fetch` and `run_command`.
//!
//! These two keep their previews shorter than the engine's output guard would. Storage,
//! previews and `read_tool_output` are the engine's ([`oort_agent::output`]).

use oort_agent::OutputLimits;
use oort_agent::output::{cache_output, head_tail, preview};

use super::BuiltinContext;

/// Threshold (in chars) above which `web_fetch` / `run_command` spill full output to storage.
pub const SPILL_THRESHOLD_CHARS: usize = 12_000;

/// If `content` exceeds `threshold_chars` and a session-scoped blob store is available, persists
/// the full output and returns a preview: a schema outline for JSON, otherwise the first
/// `head_bytes` and last `tail_bytes`. Returns `None` if no spill is needed or possible.
pub async fn spill_if_needed(
    ctx: &BuiltinContext,
    tool_name: &str,
    source_hint: Option<&str>,
    content: &str,
    threshold_chars: usize,
    head_bytes: usize,
    tail_bytes: usize,
) -> Option<String> {
    if content.chars().count() <= threshold_chars {
        return None;
    }
    let store = ctx.output_blobs.as_ref()?;
    let session_id = ctx.session_id.as_deref()?;
    let id = cache_output(
        store.as_ref(),
        session_id,
        tool_name,
        source_hint,
        content,
        OutputLimits::default().max_cached_bytes,
    )
    .await?;
    Some(if content.trim_start().starts_with(['{', '[']) {
        preview(content, head_bytes + tail_bytes, Some(&id), true)
    } else {
        head_tail(content, head_bytes, tail_bytes, Some(&id), true)
    })
}
