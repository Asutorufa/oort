//! Calls the model is still writing. UI tools (`stream_tool_arguments`) get their argument
//! text relayed; every other call only a light [`AgentEvent::ToolCallDraft`] beat, so the chat
//! can show the row at once without the arguments crossing the wire twice.

use std::time::Duration;

use tokio::time::Instant;

use super::{Agent, BlockIds};
use crate::io::AgentEvent;

/// Argument bytes kept to find a call's target.
const HEAD_BYTES: usize = 512;
/// Least time between two size updates of one call.
const BEAT: Duration = Duration::from_millis(500);
/// Longest target shown.
const MAX_TARGET_CHARS: usize = 120;
/// Argument keys that say what a call acts on, in order of preference.
const TARGET_KEYS: [&str; 9] = [
    "path",
    "file_path",
    "command",
    "query",
    "url",
    "pattern",
    "name",
    "title",
    "id",
];

/// One call of the stream.
#[derive(Default)]
pub(crate) struct ArgsDraft {
    pub(super) id: String,
    pub(super) name: String,
    /// Not yet relayed (the id or name may come after the first fragment).
    pub(super) pending: String,
    /// Argument bytes written so far.
    bytes: u64,
    /// The first [`HEAD_BYTES`] of the arguments.
    head: String,
    /// What the last beat said: `None` before the first one.
    told: Option<(Option<(String, String)>, u64)>,
    last_beat: Option<Instant>,
}

impl ArgsDraft {
    pub(super) fn grow(&mut self, delta: &str) {
        self.bytes += delta.len() as u64;
        if self.head.len() < HEAD_BYTES {
            let room = HEAD_BYTES - self.head.len();
            let mut cut = delta.len().min(room);
            while !delta.is_char_boundary(cut) {
                cut -= 1;
            }
            self.head.push_str(&delta[..cut]);
        }
    }
}

/// The first complete string value of a target key in partial JSON (`{"path":"src/a.rs",…`),
/// with its key.
pub(crate) fn target_of(head: &str) -> Option<(String, String)> {
    TARGET_KEYS.iter().find_map(|key| {
        let at = head.find(&format!("\"{key}\""))? + key.len() + 2;
        let rest = head[at..].trim_start().strip_prefix(':')?.trim_start();
        let body = rest.strip_prefix('"')?;
        let mut out = String::new();
        let mut chars = body.chars();
        loop {
            match chars.next()? {
                '"' => break,
                '\\' => match chars.next()? {
                    'n' | 't' | 'r' => out.push(' '),
                    c => out.push(c),
                },
                c => out.push(c),
            }
        }
        let line = out.split_whitespace().collect::<Vec<_>>().join(" ");
        (!line.is_empty()).then(|| {
            (
                key.to_string(),
                line.chars().take(MAX_TARGET_CHARS).collect(),
            )
        })
    })
}

impl Agent {
    /// Tells the UI about a call of a non-streamed tool: when it starts, when its target shows
    /// up, and how far it has got at most every [`BEAT`].
    pub(super) async fn draft_beat(&self, blocks: BlockIds, draft: &mut ArgsDraft) {
        if draft.id.is_empty() || draft.name.is_empty() || self.streamed_args.contains(&draft.name)
        {
            return;
        }
        let target = target_of(&draft.head);
        let due = match &draft.told {
            None => true,
            Some((told, bytes)) => {
                (target.is_some() && *told != target)
                    || (*bytes != draft.bytes
                        && draft.last_beat.is_none_or(|t| t.elapsed() >= BEAT))
            }
        };
        if !due {
            return;
        }
        draft.told = Some((target.clone(), draft.bytes));
        draft.last_beat = Some(Instant::now());
        self.events
            .emit(AgentEvent::ToolCallDraft {
                block_id: blocks.tool(),
                call_id: draft.id.clone(),
                name: draft.name.clone(),
                target,
                args_bytes: draft.bytes,
            })
            .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_come_from_the_first_complete_value() {
        let t = |s: &str| target_of(s).map(|(k, v)| format!("{k}={v}"));
        assert_eq!(
            t(r#"{"path":"src/a.rs","content":"x"#).as_deref(),
            Some("path=src/a.rs")
        );
        assert_eq!(
            t(r#"{"command": "cargo test\n -p x"}"#).as_deref(),
            Some("command=cargo test -p x")
        );
        assert_eq!(target_of(r#"{"query":"rust rel"#), None);
        assert_eq!(target_of(r#"{"content":"abc"}"#), None);
        let mut d = ArgsDraft::default();
        d.grow(&"é".repeat(400));
        assert!(d.head.len() <= HEAD_BYTES && d.bytes == 800);
    }
}
