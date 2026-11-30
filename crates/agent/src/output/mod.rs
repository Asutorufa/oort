//! Output guardrail: no tool result reaches the history above a byte budget.
//!
//! [`OutputGuard`] is applied by the engine to every executed call (builtin, MCP, anything
//! else behind [`crate::ToolExecutor`]). An oversized output is stored in full in the session's
//! [`ToolOutputBlobStore`] and replaced by a preview: head and tail for text, a structural
//! outline for JSON. [`ReadToolOutput`] queries the stored copy.
//!
//! The history only ever receives the final preview, so the prefix cache is unaffected.

mod read;
mod schema;

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use read::{READ_TOOL_OUTPUT, ReadToolOutput};
pub use schema::outline;

use crate::compact::UsageAccounting;
use crate::store::{ToolOutputBlob, ToolOutputBlobStore};

/// No budget is tightened below this: a preview has to fit its own explanation.
const MIN_BUDGET_BYTES: usize = 1024;

/// Largest schema outline put into a preview.
const MAX_OUTLINE_BYTES: usize = 8 * 1024;

/// Rough bytes per token, used only to size budgets.
const BYTES_PER_TOKEN: u64 = 4;

/// Byte budgets for tool results.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputLimits {
    /// Hard cap on one tool result.
    pub per_call_bytes: usize,
    /// Cap on all results of one assistant message together.
    pub per_turn_bytes: usize,
    /// Largest output kept in the cache; the rest is dropped.
    pub max_cached_bytes: usize,
    /// One result may use at most this share of the context window that is still free.
    pub max_headroom_percent: u8,
}

impl Default for OutputLimits {
    fn default() -> Self {
        Self {
            per_call_bytes: 32 * 1024,
            per_turn_bytes: 64 * 1024,
            max_cached_bytes: 8 * 1024 * 1024,
            max_headroom_percent: 25,
        }
    }
}

/// Applies [`OutputLimits`] and spills what does not fit.
#[derive(Clone, Default)]
pub struct OutputGuard {
    limits: OutputLimits,
    cache: Option<(Arc<dyn ToolOutputBlobStore>, String)>,
    window: Option<(u64, UsageAccounting)>,
}

/// A result after [`OutputGuard::apply`] shortened it.
pub(crate) struct Capped {
    pub content: String,
    /// `None` if the full output could not be cached.
    pub output_id: Option<String>,
}

impl OutputGuard {
    pub fn new(limits: OutputLimits) -> Self {
        Self {
            limits,
            ..Self::default()
        }
    }

    /// Keeps full outputs under `session_id`. Without a cache they are only truncated.
    pub fn with_cache(
        mut self,
        store: Arc<dyn ToolOutputBlobStore>,
        session_id: impl Into<String>,
    ) -> Self {
        self.cache = Some((store, session_id.into()));
        self
    }

    /// Enables the headroom cap.
    pub fn with_context_window(mut self, max_tokens: u64, accounting: UsageAccounting) -> Self {
        self.window = Some((max_tokens, accounting));
        self
    }

    pub fn limits(&self) -> OutputLimits {
        self.limits
    }

    /// The cap for one result, given the usage of the last LLM call.
    pub(crate) fn call_budget(&self, last: Option<&oort_llm::Usage>) -> usize {
        let mut budget = self.limits.per_call_bytes;
        if let (Some((max_tokens, accounting)), Some(usage)) = (self.window, last) {
            let mut policy = crate::compact::CompactionPolicy::new(max_tokens);
            policy.accounting = accounting;
            let used = policy.context_tokens(usage) + usage.output_tokens;
            let share = max_tokens.saturating_sub(used)
                * BYTES_PER_TOKEN
                * u64::from(self.limits.max_headroom_percent)
                / 100;
            budget = budget.min(usize::try_from(share).unwrap_or(usize::MAX));
        }
        budget.max(MIN_BUDGET_BYTES)
    }

    /// Shortens `content` to `budget` bytes; `None` if it already fits.
    ///
    /// `output_id` is the cache entry of an earlier, larger preview of the same output.
    /// `can_read` says whether the session has [`ReadToolOutput`] to point the model at.
    pub(crate) async fn apply(
        &self,
        tool: &str,
        content: &str,
        budget: usize,
        output_id: Option<String>,
        can_read: bool,
    ) -> Option<Capped> {
        if content.len() <= budget {
            return None;
        }
        // Caching the reader's own output would only produce another id to read.
        if tool == READ_TOOL_OUTPUT {
            let hint = format!(
                "\n\n[Result truncated to fit {budget} bytes. Narrow the query: use json_path, \
                 fields, max_items, grep or a smaller limit.]"
            );
            let head = floor_boundary(content, budget.saturating_sub(hint.len()));
            return Some(Capped {
                content: format!("{}{hint}", &content[..head]),
                output_id: None,
            });
        }
        let output_id = match (output_id, &self.cache) {
            (Some(id), _) => Some(id),
            (None, Some((store, session_id))) => {
                cache_output(
                    store.as_ref(),
                    session_id,
                    tool,
                    None,
                    content,
                    self.limits.max_cached_bytes,
                )
                .await
            }
            (None, None) => None,
        };
        Some(Capped {
            content: preview(content, budget, output_id.as_deref(), can_read),
            output_id,
        })
    }

    /// Splits the turn budget over results of the given sizes: small results keep their size
    /// and the large ones share what is left equally.
    pub(crate) fn allocate(&self, sizes: &[usize]) -> Vec<usize> {
        let mut order: Vec<usize> = (0..sizes.len()).collect();
        order.sort_by_key(|&i| sizes[i]);
        let mut left = self.limits.per_turn_bytes;
        let mut budgets = vec![0; sizes.len()];
        for (done, &i) in order.iter().enumerate() {
            let share = left / (sizes.len() - done);
            budgets[i] = sizes[i].min(share.max(MIN_BUDGET_BYTES));
            left = left.saturating_sub(budgets[i]);
        }
        budgets
    }
}

/// Stores `content` (up to `max_bytes`) and returns its new output id.
pub async fn cache_output(
    store: &dyn ToolOutputBlobStore,
    session_id: &str,
    tool_name: &str,
    source_hint: Option<&str>,
    content: &str,
    max_bytes: usize,
) -> Option<String> {
    let kept = &content[..floor_boundary(content, max_bytes)];
    // The tail of a v7 UUID is random; its head is a timestamp that parallel calls share.
    let uuid = uuid::Uuid::now_v7().simple().to_string();
    let id = format!("out_{}", &uuid[uuid.len() - 12..]);
    let blob = ToolOutputBlob {
        id: id.clone(),
        session_id: session_id.to_string(),
        tool_name: tool_name.to_string(),
        source_hint: source_hint.map(str::to_string),
        content: kept.to_string(),
        total_chars: kept.chars().count(),
        total_lines: kept.lines().count(),
        created_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
    };
    match store.save_tool_output_blob(&blob).await {
        Ok(()) => Some(id),
        Err(e) => {
            tracing::warn!(error = %e, tool = %tool_name, "failed to spill tool output");
            None
        }
    }
}

/// A preview of at most about `budget` bytes: JSON outline, or ~60% head and ~40% tail.
pub fn preview(content: &str, budget: usize, output_id: Option<&str>, can_read: bool) -> String {
    if let Some(json) = parse_json(content) {
        return json_preview(&json, content.len(), budget, output_id, can_read);
    }
    // Room for the notice between the two halves.
    let room = budget.saturating_sub(400).max(budget / 2);
    let head = room * 3 / 5;
    head_tail(content, head, room - head, output_id, can_read)
}

/// The first `head_bytes` and last `tail_bytes` of `content` around a notice.
pub fn head_tail(
    content: &str,
    head_bytes: usize,
    tail_bytes: usize,
    output_id: Option<&str>,
    can_read: bool,
) -> String {
    let head = floor_boundary(content, head_bytes);
    let tail = ceil_boundary(content, content.len().saturating_sub(tail_bytes)).max(head);
    let notice = format!(
        "... [Output truncated: {} of {} bytes omitted. {}] ...",
        tail - head,
        content.len(),
        match output_id {
            Some(id) if can_read => format!(
                "Full output cached as id=\"{id}\". Use read_tool_output(id=\"{id}\", offset=..., \
                 limit=...) or read_tool_output(id=\"{id}\", grep=\"ERROR\") to inspect it."
            ),
            Some(id) => format!("Full output cached as id=\"{id}\"."),
            None => "The full output was not cached.".to_string(),
        }
    );
    format!("{}\n\n{notice}\n\n{}", &content[..head], &content[tail..])
        .trim_end()
        .to_string()
}

fn json_preview(
    json: &Value,
    bytes: usize,
    budget: usize,
    output_id: Option<&str>,
    can_read: bool,
) -> String {
    let cached = output_id.map_or("not cached".to_string(), |id| {
        format!("cached: id=\"{id}\"")
    });
    let head = format!(
        "[JSON output truncated, {cached}, size={bytes} bytes (~{}k tokens)]\nSchema outline:\n",
        (bytes as u64 / BYTES_PER_TOKEN).div_ceil(1000)
    );
    let foot = match output_id {
        Some(id) if can_read => format!(
            "\nQuery this cached JSON without loading all of it:\n\
             - read_tool_output(id=\"{id}\", json_path=\"$..\", fields=[...], max_items=20)\n\
             - read_tool_output(id=\"{id}\", schema_path=\"$..\")\n\
             - read_tool_output(id=\"{id}\", grep=\"...\")"
        ),
        _ => String::new(),
    };
    let room = budget
        .saturating_sub(head.len() + foot.len())
        .min(MAX_OUTLINE_BYTES);
    format!("{head}{}{foot}", outline(&[json], "$", room))
}

/// Only objects and arrays: a bare string or number has no structure to outline.
fn parse_json(content: &str) -> Option<Value> {
    let trimmed = content.trim();
    if !trimmed.starts_with(['{', '[']) {
        return None;
    }
    serde_json::from_str(trimmed).ok()
}

fn floor_boundary(s: &str, index: usize) -> usize {
    let mut i = index.min(s.len());
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn ceil_boundary(s: &str, index: usize) -> usize {
    let mut i = index.min(s.len());
    while !s.is_char_boundary(i) {
        i += 1;
    }
    i
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_preview_keeps_head_and_tail_within_budget() {
        let content = format!("HEAD{}TAIL", "é".repeat(50_000));
        let out = preview(&content, 4096, Some("out_1"), true);
        assert!(out.starts_with("HEAD"));
        assert!(out.ends_with("TAIL"));
        assert!(out.contains("id=\"out_1\""));
        assert!(out.len() <= 4096, "{}", out.len());
    }

    #[test]
    fn turn_budget_spares_small_results() {
        let guard = OutputGuard::new(OutputLimits {
            per_turn_bytes: 10_000,
            ..Default::default()
        });
        assert_eq!(guard.allocate(&[8000, 500, 8000]), [4750, 500, 4750]);
        assert_eq!(guard.allocate(&[100, 200]), [100, 200]);
    }

    #[test]
    fn headroom_tightens_the_call_budget() {
        let guard = OutputGuard::new(OutputLimits::default())
            .with_context_window(100_000, UsageAccounting::Inclusive);
        let usage = oort_llm::Usage {
            input_tokens: 90_000,
            ..Default::default()
        };
        assert_eq!(guard.call_budget(Some(&usage)), 10_000);
        assert_eq!(guard.call_budget(None), 32 * 1024);
    }
}
