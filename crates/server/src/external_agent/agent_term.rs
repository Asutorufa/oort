//! Terminal output of external-agent tool calls (#133).
//!
//! Agents such as codex-acp run commands themselves and report them as terminal content blocks,
//! streaming the output in `_meta` chunks (the Zed / AIR conventions):
//!
//! ```text
//! _meta.terminal_info          { terminal_id, cwd }
//! _meta.terminal_output_delta  { terminal_id, data }   (AIR; a chunk per update)
//! _meta.terminal_output        { terminal_id, data }   (Zed; a chunk per update)
//! _meta.terminal_exit          { terminal_id, exit_code, signal }
//! ```
//!
//! [`AgentTerm`] accumulates those chunks per call. A call's result then comes from, in order:
//! its text and diff blocks, the accumulated agent-owned output, the output of a terminal Oort
//! runs for it (`terminal/create`), its `raw_output`, and only then a `[terminal <id>]` mark.

use oort_tools::{normalize_pty_output, truncate_from_start};
use serde_json::{Map, Value};

use super::events::{ExternalToolCall, ExternalToolContent};
use crate::terminal::TerminalManager;

/// The most agent-owned output kept per call (the oldest is dropped beyond it).
const MAX_TERM_BYTES: usize = 512 * 1024;

/// Agent-owned terminal output of one tool call, from `_meta` chunks.
#[derive(Debug, Default, Clone)]
pub(super) struct AgentTerm {
    raw: String,
    truncated: bool,
    exit_code: Option<i64>,
    signal: Option<String>,
}

impl AgentTerm {
    /// Takes in an update's `_meta`; returns the new output chunk, to stream live.
    pub(super) fn absorb(&mut self, meta: Option<&Map<String, Value>>) -> Option<String> {
        let meta = meta?;
        if let Some(exit) = meta.get("terminal_exit").filter(|v| v.is_object()) {
            self.exit_code = exit.get("exit_code").and_then(Value::as_i64);
            self.signal = exit
                .get("signal")
                .and_then(Value::as_str)
                .map(str::to_string);
        }
        // An agent sends one of the two; prefer the delta form if both came.
        let data = ["terminal_output_delta", "terminal_output"]
            .iter()
            .find_map(|k| meta.get(*k)?.get("data")?.as_str())
            .filter(|d| !d.is_empty())?;
        self.raw.push_str(data);
        if self.raw.len() > MAX_TERM_BYTES {
            let (kept, _) = truncate_from_start(&self.raw, MAX_TERM_BYTES);
            self.raw = kept;
            self.truncated = true;
        }
        Some(data.to_string())
    }

    /// The output as a tool result, with an exit footer when it failed; None if nothing came.
    fn text(&self) -> Option<String> {
        let body = normalize_pty_output(self.raw.as_bytes());
        let footer = exit_footer(self.exit_code, self.signal.as_deref());
        if body.trim().is_empty() && footer.is_empty() {
            return None;
        }
        let head = if self.truncated {
            "…(earlier output truncated)\n"
        } else {
            ""
        };
        Some(format!("{head}{body}{footer}"))
    }
}

fn exit_footer(code: Option<i64>, signal: Option<&str>) -> String {
    match (code, signal) {
        (_, Some(s)) => format!("\n[terminated by signal {s}]"),
        (Some(c), None) if c != 0 => format!("\n[exit code {c}]"),
        _ => String::new(),
    }
}

/// The terminal ids a call shows (`content: [{type: "terminal"}]`).
pub(super) fn terminal_ids(c: &ExternalToolCall) -> Vec<String> {
    c.content
        .iter()
        .filter_map(|x| match x {
            ExternalToolContent::Terminal { terminal_id } => Some(terminal_id.clone()),
            _ => None,
        })
        .collect()
}

/// A call's `raw_output` as text.
pub(super) fn raw_text(c: &ExternalToolCall) -> Option<String> {
    let text = match c.raw_output.as_ref()? {
        Value::Null => return None,
        Value::String(s) => s.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_default(),
    };
    (!text.is_empty()).then_some(text)
}

/// Binds the terminals Oort runs for this session (`terminal/create`) that a call shows to
/// the call, so "Open in Terminal" finds them by call id.
pub(super) fn bind_managed(
    terms: &TerminalManager,
    session_id: &str,
    c: &ExternalToolCall,
    call_id: &str,
) {
    for tid in terminal_ids(c) {
        if terms
            .get(&tid)
            .is_some_and(|t| t.info().session_id == session_id)
        {
            terms.set_tool_call_id(&tid, call_id);
        }
    }
}

/// The result of a finished call whose text and diff blocks rendered to `blocks`.
pub(super) fn result_text(
    blocks: String,
    term: Option<&AgentTerm>,
    terms: &TerminalManager,
    session_id: &str,
    c: &ExternalToolCall,
) -> String {
    if !blocks.is_empty() {
        return blocks;
    }
    if let Some(t) = term.and_then(AgentTerm::text) {
        return t;
    }
    let ids = terminal_ids(c);
    let managed: Vec<String> = ids
        .iter()
        .filter_map(|tid| {
            let t = terms.get(tid)?;
            if t.info().session_id != session_id {
                return None;
            }
            let (out, _, exit) = t.command_output(None);
            let footer = exit
                .map(|e| exit_footer(e.exit_code.map(i64::from), e.signal.as_deref()))
                .unwrap_or_default();
            let text = format!("{out}{footer}");
            (!text.trim().is_empty()).then_some(text)
        })
        .collect();
    if !managed.is_empty() {
        return managed.join("\n");
    }
    if let Some(raw) = raw_text(c) {
        return raw;
    }
    ids.iter()
        .map(|id| format!("[terminal {id}]"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn meta(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap()
    }

    #[test]
    fn chunks_accumulate_and_exit_is_kept() {
        let mut t = AgentTerm::default();
        let a = t.absorb(Some(&meta(
            json!({"terminal_output_delta": {"terminal_id": "x", "data": "hel"}}),
        )));
        assert_eq!(a.as_deref(), Some("hel"));
        t.absorb(Some(&meta(
            json!({"terminal_output": {"terminal_id": "x", "data": "lo\n"}}),
        )));
        assert_eq!(
            t.absorb(Some(&meta(
                json!({"terminal_exit": {"terminal_id": "x", "exit_code": 2}})
            ))),
            None
        );
        assert_eq!(t.text().unwrap(), "hello\n\n[exit code 2]");
        assert_eq!(t.absorb(None), None);
    }

    #[test]
    fn empty_output_gives_nothing() {
        let mut t = AgentTerm::default();
        t.absorb(Some(&meta(
            json!({"terminal_exit": {"terminal_id": "x", "exit_code": 0}}),
        )));
        assert_eq!(t.text(), None);
    }
}
