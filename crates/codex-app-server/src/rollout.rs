//! Incremental reader for the inter-agent deliveries Codex records in a thread's local rollout
//! file (`thread.path`, `.jsonl` or `.jsonl.zst`) (#181).
//!
//! Under `multi_agent_v2` neither `subAgentActivity` nor the child thread carries the task a
//! subagent was given, but the child's rollout records each addressed delivery as text with a
//! header:
//!
//! ```text
//! Message Type: NEW_TASK | MESSAGE | FINAL_ANSWER
//! Task name: <recipient>
//! Sender: <author>
//! Payload:
//! <body text>
//! ```
//!
//! Only input the thread was given is searched: `input_text` content blocks and `user_message`
//! events, where the text starts a line with the header. Tool output, file contents and the
//! agent's own answers that merely quote such a header are not deliveries. A delivery whose body
//! Codex keeps as `encrypted_content` (or that has no readable body) is reported with
//! `text: None` and `encrypted: true`.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde_json::Value;

/// What a delivery is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryKind {
    NewTask,
    Message,
    FinalAnswer,
}

impl DeliveryKind {
    fn parse(s: &str) -> Option<Self> {
        match s.trim() {
            "NEW_TASK" => Some(Self::NewTask),
            "MESSAGE" => Some(Self::Message),
            "FINAL_ANSWER" => Some(Self::FinalAnswer),
            _ => None,
        }
    }
}

/// One addressed inter-agent delivery found in a rollout file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delivery {
    /// Stable within one file: the line it was found on and its index in that line.
    pub id: String,
    pub kind: DeliveryKind,
    pub author: Option<String>,
    pub recipient: Option<String>,
    /// The body, `None` when Codex encrypted it or it is empty.
    pub text: Option<String>,
    pub encrypted: bool,
}

const HEADER: &str = "Message Type:";

/// Where a header starts a line of `s`, from byte `from` on.
fn header_at(s: &str, from: usize) -> Option<usize> {
    let mut at = from;
    while let Some(i) = s[at..].find(HEADER) {
        let i = at + i;
        let line_start = s[..i].rfind('\n').map_or(0, |n| n + 1);
        if s[line_start..i].trim().is_empty() {
            return Some(i);
        }
        at = i + HEADER.len();
    }
    None
}

/// Parses the deliveries in one string (usually one, but a message may hold several). A header
/// counts only at the start of a line.
pub fn parse_deliveries(s: &str) -> Vec<(DeliveryKind, Option<String>, Option<String>, String)> {
    let mut out = Vec::new();
    let mut at = header_at(s, 0);
    while let Some(start) = at {
        // The next delivery (if any) ends this one.
        at = header_at(s, start + HEADER.len());
        let one = &s[start..at.unwrap_or(s.len())];
        let mut kind = None;
        let mut recipient = None;
        let mut author = None;
        let mut body = String::new();
        let mut in_body = false;
        for line in one.lines() {
            if in_body {
                body.push_str(line);
                body.push('\n');
                continue;
            }
            let l = line.trim();
            if let Some(v) = l.strip_prefix(HEADER) {
                kind = DeliveryKind::parse(v);
            } else if let Some(v) = l.strip_prefix("Task name:") {
                recipient = Some(v.trim().to_string()).filter(|v| !v.is_empty());
            } else if let Some(v) = l.strip_prefix("Sender:") {
                author = Some(v.trim().to_string()).filter(|v| !v.is_empty());
            } else if let Some(v) = l.strip_prefix("Payload:") {
                in_body = true;
                if !v.trim().is_empty() {
                    body.push_str(v.trim_start());
                    body.push('\n');
                }
            }
        }
        if let Some(kind) = kind {
            out.push((kind, author, recipient, body.trim().to_string()));
        }
    }
    out
}

/// The input texts in `v`, depth first: `input_text` blocks and `user_message` events.
fn inputs<'a>(v: &'a Value, out: &mut Vec<&'a str>) {
    match v {
        Value::Array(a) => a.iter().for_each(|x| inputs(x, out)),
        Value::Object(o) => {
            let field = match o.get("type").and_then(Value::as_str) {
                Some("input_text") => Some("text"),
                Some("user_message") => Some("message"),
                _ => None,
            };
            if let Some(t) = field.and_then(|f| o.get(f)).and_then(Value::as_str) {
                out.push(t);
            }
            o.iter()
                .filter(|(k, _)| *k != "encrypted_content" && *k != "encryptedContent")
                .for_each(|(_, x)| inputs(x, out));
        }
        _ => {}
    }
}

/// The deliveries recorded on one rollout line.
pub fn deliveries_in_line(line_no: u64, line: &str) -> Vec<Delivery> {
    if !line.contains(HEADER) {
        return Vec::new();
    }
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return Vec::new();
    };
    let mut texts = Vec::new();
    inputs(&v, &mut texts);
    let found: Vec<_> = texts.into_iter().flat_map(parse_deliveries).collect();
    found
        .into_iter()
        .enumerate()
        .map(|(i, (kind, author, recipient, body))| {
            // The body stays with the encrypted blob: only the header is readable.
            let encrypted = body.is_empty() || body == "encrypted_content";
            Delivery {
                id: format!("{line_no}:{i}"),
                kind,
                author,
                recipient,
                text: (!encrypted).then_some(body),
                encrypted,
            }
        })
        .collect()
}

/// Follows one rollout file, returning only what was added since the last read.
#[derive(Debug)]
pub struct RolloutTail {
    path: PathBuf,
    /// Bytes of (decompressed) content already consumed, always at a line boundary.
    offset: u64,
    /// Lines already consumed.
    lines: u64,
    /// Size and modification time at the last read: an unchanged file is not read again (a
    /// `.zst` one would be decompressed whole).
    seen: Option<(u64, Option<SystemTime>)>,
}

impl RolloutTail {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            offset: 0,
            lines: 0,
            seen: None,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn compressed(&self) -> bool {
        self.path.extension().is_some_and(|e| e == "zst")
    }

    /// Reads the complete lines appended since the last call (a trailing partial line is left
    /// for the next one) and returns the deliveries on them.
    pub fn read_new(&mut self) -> std::io::Result<Vec<Delivery>> {
        let meta = std::fs::metadata(&self.path)?;
        let stamp = (meta.len(), meta.modified().ok());
        if self.seen == Some(stamp) {
            return Ok(Vec::new());
        }
        self.seen = Some(stamp);
        let bytes = if self.compressed() {
            // A zstd stream cannot be resumed mid-frame: decompress all, skip what was read.
            let raw = std::fs::read(&self.path)?;
            let mut all = Vec::new();
            // A file still being written may end mid-frame: keep what decoded.
            let mut dec = zstd::stream::read::Decoder::new(raw.as_slice())?;
            let _ = dec.read_to_end(&mut all);
            all.get(self.offset as usize..)
                .map(<[u8]>::to_vec)
                .unwrap_or_default()
        } else {
            let mut f = std::fs::File::open(&self.path)?;
            if f.metadata()?.len() < self.offset {
                // Truncated or replaced: start over.
                self.offset = 0;
                self.lines = 0;
            }
            f.seek(SeekFrom::Start(self.offset))?;
            let mut buf = Vec::new();
            f.read_to_end(&mut buf)?;
            buf
        };
        let Some(last_nl) = bytes.iter().rposition(|b| *b == b'\n') else {
            return Ok(Vec::new());
        };
        let complete = &bytes[..=last_nl];
        self.offset += complete.len() as u64;
        let mut out = Vec::new();
        for line in complete.split(|b| *b == b'\n') {
            if line.is_empty() {
                continue;
            }
            let n = self.lines;
            self.lines += 1;
            out.extend(deliveries_in_line(n, &String::from_utf8_lossy(line)));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write;

    fn delivery_text(kind: &str, body: &str) -> String {
        format!("Message Type: {kind}\nTask name: /root/research\nSender: /root\nPayload:\n{body}")
    }

    #[test]
    fn parses_header_and_body() {
        let d = parse_deliveries(&delivery_text("NEW_TASK", "Find the license\nand report"));
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].0, DeliveryKind::NewTask);
        assert_eq!(d[0].1.as_deref(), Some("/root"));
        assert_eq!(d[0].2.as_deref(), Some("/root/research"));
        assert_eq!(d[0].3, "Find the license\nand report");
    }

    #[test]
    fn encrypted_payload_has_no_text() {
        let line = json!({
            "type": "response_item",
            "payload": {
                "content": [{ "type": "input_text", "text": delivery_text("MESSAGE", "") }],
                "encrypted_content": "gAAAA..."
            }
        })
        .to_string();
        let d = deliveries_in_line(3, &line);
        assert_eq!(d.len(), 1);
        assert!(d[0].encrypted);
        assert_eq!(d[0].text, None);
        assert_eq!(d[0].kind, DeliveryKind::Message);
        assert_eq!(d[0].id, "3:0");
    }

    fn input_line(text: &str) -> String {
        json!({ "type": "response_item", "payload": { "type": "message", "role": "user",
            "content": [{ "type": "input_text", "text": text }] } })
        .to_string()
            + "\n"
    }

    #[test]
    fn quoted_headers_are_not_deliveries() {
        let text = delivery_text("NEW_TASK", "Read rollout.rs");
        // Tool output and the agent's own answer quoting a header.
        for line in [
            json!({ "type": "response_item", "payload": { "type": "function_call_output",
                "output": text } }),
            json!({ "type": "response_item", "payload": { "type": "message", "role": "assistant",
                "content": [{ "type": "output_text", "text": text }] } }),
            json!({ "type": "response_item", "payload": { "type": "message", "role": "user",
                "content": [{ "type": "input_text", "text": format!("see `{text}`") }] } }),
        ] {
            assert!(
                deliveries_in_line(0, &line.to_string()).is_empty(),
                "{line}"
            );
        }
        let event = json!({ "type": "event_msg", "payload": { "type": "user_message",
            "message": text } });
        assert_eq!(deliveries_in_line(0, &event.to_string()).len(), 1);
    }

    fn tmp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("oort-rollout-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn tails_plain_jsonl_incrementally() {
        let dir = tmp("plain");
        let path = dir.join("rollout.jsonl");
        let line = |body: &str| input_line(&delivery_text("NEW_TASK", body));
        std::fs::write(&path, line("first")).unwrap();
        let mut tail = RolloutTail::new(&path);
        let d = tail.read_new().unwrap();
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].text.as_deref(), Some("first"));
        assert!(tail.read_new().unwrap().is_empty());

        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        let second = line("second");
        // A partial line waits for its end.
        f.write_all(&second.as_bytes()[..10]).unwrap();
        assert!(tail.read_new().unwrap().is_empty());
        f.write_all(&second.as_bytes()[10..]).unwrap();
        let d = tail.read_new().unwrap();
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].text.as_deref(), Some("second"));
        assert_eq!(d[0].id, "1:0");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn tails_zstd_rollouts() {
        let dir = tmp("zst");
        let path = dir.join("rollout.jsonl.zst");
        let plain = input_line(&delivery_text("NEW_TASK", "zipped"));
        std::fs::write(&path, zstd::encode_all(plain.as_bytes(), 0).unwrap()).unwrap();
        let mut tail = RolloutTail::new(&path);
        let d = tail.read_new().unwrap();
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].text.as_deref(), Some("zipped"));
        assert!(tail.read_new().unwrap().is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
