//! `read_tool_output`: query a cached tool output without loading all of it.

use std::sync::Arc;

use async_trait::async_trait;
use oort_llm::ToolDefinition;
use regex::{Regex, RegexBuilder};
use serde_json::{Map, Value, json};
use serde_json_path::JsonPath;

use super::{floor_boundary, outline, parse_json};
use crate::store::{ToolOutputBlob, ToolOutputBlobStore};
use crate::tool::{LocalTool, Tool, ToolContext, ToolError, ToolOutput};

pub const READ_TOOL_OUTPUT: &str = "read_tool_output";

const DEFAULT_LIMIT_CHARS: usize = 8_000;
const MAX_LIMIT_CHARS: usize = 16_000;
const DEFAULT_MAX_ITEMS: usize = 20;
const MAX_MAX_ITEMS: usize = 500;
const DEFAULT_CONTEXT_LINES: usize = 2;
const MAX_CONTEXT_LINES: usize = 20;
/// Bytes of a long line shown around a match (minified JSON is one huge line).
const LINE_WINDOW: usize = 200;
/// Room kept for headers and continuation notes.
const NOTE_BYTES: usize = 300;

/// Reads the outputs cached for one session (and its ancestors).
pub struct ReadToolOutput {
    store: Arc<dyn ToolOutputBlobStore>,
    /// `None` while only a catalog is being built.
    session_id: Option<String>,
    max_bytes: usize,
}

impl ReadToolOutput {
    /// `max_bytes` bounds what one call returns.
    pub fn new(
        store: Arc<dyn ToolOutputBlobStore>,
        session_id: Option<String>,
        max_bytes: usize,
    ) -> Self {
        Self {
            store,
            session_id,
            max_bytes,
        }
    }
}

impl Tool for ReadToolOutput {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::new(
            READ_TOOL_OUTPUT,
            "Inspect a long tool output that was truncated and cached under an id (out_...). \
             For JSON use json_path (RFC 9535) with fields to pick only what you need, or \
             schema_path to see the structure of a nested node. For text use grep, or offset and \
             limit to page through it.",
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Cached output id (out_...)" },
                    "json_path": { "type": "string", "description": "RFC 9535 JSONPath, e.g. $.items[?@.state == 'open']" },
                    "fields": { "type": "array", "items": { "type": "string" }, "description": "Keys to keep on each matched object (dots reach nested keys, e.g. user.login)" },
                    "max_items": { "type": "integer", "minimum": 1, "maximum": MAX_MAX_ITEMS, "description": "Maximum matches returned (default 20)" },
                    "schema_path": { "type": "string", "description": "JSONPath whose structure to outline" },
                    "grep": { "type": "string", "description": "Case-insensitive regular expression to search lines for" },
                    "context_lines": { "type": "integer", "minimum": 0, "maximum": MAX_CONTEXT_LINES, "description": "Lines shown around each grep match (default 2)" },
                    "offset": { "type": "integer", "minimum": 0, "description": "Characters to skip (with grep: matches to skip; with json_path: items to skip)" },
                    "limit": { "type": "integer", "minimum": 100, "maximum": MAX_LIMIT_CHARS, "description": "Maximum characters returned (default 8000)" }
                },
                "required": ["id"]
            }),
        )
    }

    fn is_read_only(&self) -> bool {
        true
    }
}

#[async_trait]
impl LocalTool for ReadToolOutput {
    async fn run(&self, args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let text = |key: &str| {
            args.get(key)
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
        };
        let number = |key: &str| args.get(key).and_then(Value::as_u64).map(|v| v as usize);
        // `output_id` and `query` are the names in catalogs frozen by older sessions.
        let id = text("id")
            .or_else(|| text("output_id"))
            .ok_or_else(|| ToolError::InvalidArguments("missing string argument `id`".into()))?;
        let blob = self.load(id).await?;

        let limit = number("limit")
            .unwrap_or(DEFAULT_LIMIT_CHARS)
            .clamp(100, MAX_LIMIT_CHARS);
        let offset = number("offset").unwrap_or(0);
        let room = self.max_bytes.saturating_sub(NOTE_BYTES).max(100);

        let out = if let Some(path) = text("schema_path") {
            let json = json_of(&blob)?;
            let nodes = select(&json, path)?;
            if nodes.is_empty() {
                format!("[No match for schema_path {path:?}]")
            } else {
                outline(&nodes, path, room)
            }
        } else if let Some(path) = text("json_path") {
            let fields: Vec<&str> = args
                .get("fields")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            let max_items = number("max_items")
                .unwrap_or(DEFAULT_MAX_ITEMS)
                .clamp(1, MAX_MAX_ITEMS);
            let json = json_of(&blob)?;
            query_json(
                &select(&json, path)?,
                path,
                &fields,
                offset,
                max_items,
                room,
            )
        } else if let Some(pattern) = text("grep").or_else(|| text("query")) {
            let context = number("context_lines")
                .unwrap_or(DEFAULT_CONTEXT_LINES)
                .min(MAX_CONTEXT_LINES);
            grep(&blob, pattern, context, offset, limit.min(room))
        } else {
            page(&blob, offset, limit, room)
        };
        Ok(ToolOutput::ok(out))
    }
}

impl ReadToolOutput {
    async fn load(&self, id: &str) -> Result<ToolOutputBlob, ToolError> {
        let session_id = self.session_id.as_deref().ok_or_else(|| {
            ToolError::Failed("tool output cache is not available in this session".into())
        })?;
        let failed = |e: crate::store::StoreError| ToolError::Failed(e.to_string());
        let blob = self
            .store
            .get_tool_output_blob(id)
            .await
            .map_err(failed)?
            .ok_or_else(|| ToolError::Failed(format!("unknown output id: {id}")))?;
        let allowed = self
            .store
            .can_access_blob(session_id, &blob.session_id)
            .await
            .map_err(failed)?;
        if !allowed {
            return Err(ToolError::Failed(format!(
                "access denied: output `{id}` does not belong to this session"
            )));
        }
        Ok(blob)
    }
}

fn json_of(blob: &ToolOutputBlob) -> Result<Value, ToolError> {
    parse_json(&blob.content).ok_or_else(|| {
        ToolError::Failed(format!(
            "output `{}` is not a complete JSON document; use grep or offset/limit",
            blob.id
        ))
    })
}

fn select<'a>(json: &'a Value, path: &str) -> Result<Vec<&'a Value>, ToolError> {
    let parsed = JsonPath::parse(path)
        .map_err(|e| ToolError::InvalidArguments(format!("invalid JSONPath {path:?}: {e}")))?;
    Ok(parsed.query(json).all())
}

/// Keeps only `fields` of an object; other values pass through.
fn project(value: &Value, fields: &[&str]) -> Value {
    let Value::Object(map) = value else {
        return value.clone();
    };
    if fields.is_empty() {
        return value.clone();
    }
    let mut out = Map::new();
    for field in fields {
        let found = map.get(*field).or_else(|| {
            field
                .split('.')
                .try_fold(value, |v, key| v.as_object()?.get(key))
        });
        if let Some(v) = found {
            out.insert((*field).to_string(), v.clone());
        }
    }
    Value::Object(out)
}

/// One compact JSON value per line.
fn query_json(
    nodes: &[&Value],
    path: &str,
    fields: &[&str],
    offset: usize,
    max_items: usize,
    room: usize,
) -> String {
    // A path naming an array means its elements.
    let items: Vec<&Value> = match nodes {
        [Value::Array(list)] => list.iter().collect(),
        _ => nodes.to_vec(),
    };
    let mut body = String::new();
    let mut shown = 0;
    for item in items.iter().skip(offset).take(max_items) {
        let line = project(item, fields).to_string();
        if body.len() + line.len() + 1 > room {
            if shown == 0 {
                body.push_str(&line[..floor_boundary(&line, room)]);
                body.push_str("\n[Match cut off. Pick fewer fields or a deeper json_path.]\n");
            } else {
                body.push_str("[Size limit reached. Pick fewer fields or continue with offset.]\n");
            }
            break;
        }
        body.push_str(&line);
        body.push('\n');
        shown += 1;
    }
    let more = if offset + shown < items.len() {
        format!(", continue with offset={}", offset + shown)
    } else {
        String::new()
    };
    format!(
        "[{} match(es) for {path:?}; showing {shown} from {offset}{more}]\n{body}",
        items.len()
    )
}

/// The part of a line to show: all of it, or a window around the match.
fn window(line: &str, at: usize) -> String {
    if line.len() <= LINE_WINDOW * 2 {
        return line.to_string();
    }
    let start = floor_boundary(line, at.saturating_sub(LINE_WINDOW));
    let end = floor_boundary(line, at.saturating_add(LINE_WINDOW));
    format!(
        "…{}… [bytes {start}-{end} of a {} byte line]",
        &line[start..end],
        line.len()
    )
}

fn matcher(pattern: &str) -> Result<Regex, regex::Error> {
    let build = |p: &str| RegexBuilder::new(p).case_insensitive(true).build();
    // Not a regular expression (`foo(`): search for it literally.
    build(pattern).or_else(|_| build(&regex::escape(pattern)))
}

fn grep(
    blob: &ToolOutputBlob,
    pattern: &str,
    context: usize,
    skip: usize,
    max_bytes: usize,
) -> String {
    let re = match matcher(pattern) {
        Ok(re) => re,
        Err(e) => return format!("[Invalid pattern {pattern:?}: {e}]"),
    };
    let lines: Vec<&str> = blob.content.lines().collect();
    let matched: Vec<(usize, usize)> = lines
        .iter()
        .enumerate()
        .filter_map(|(i, line)| re.find(line).map(|m| (i, m.start())))
        .collect();
    if matched.is_empty() {
        return format!(
            "[No matches for {pattern:?} in output `{}` ({} chars / {} lines)]",
            blob.id, blob.total_chars, blob.total_lines
        );
    }

    let mut out = format!(
        "[{} matching line(s) for {pattern:?} in output `{}` ({})]\n",
        matched.len(),
        blob.id,
        blob.source_hint.as_deref().unwrap_or(&blob.tool_name)
    );
    let mut next = 0; // first line not printed yet
    for (n, &(m, _)) in matched.iter().enumerate().skip(skip) {
        let start = m.saturating_sub(context).max(next);
        let end = (m + context + 1).min(lines.len());
        let mut block = String::new();
        if next > 0 && start > next {
            block.push_str("  ...\n");
        }
        for (i, line) in lines.iter().enumerate().take(end).skip(start) {
            let found = re.find(line);
            let marker = if found.is_some() { '>' } else { ' ' };
            let shown = window(line, found.map_or(0, |f| f.start()));
            block.push_str(&format!("{marker}{:>5} | {shown}\n", i + 1));
        }
        if out.len() + block.len() > max_bytes {
            out.push_str(&format!(
                "[Size limit reached. Refine the pattern or continue with offset={n}.]\n"
            ));
            return out;
        }
        out.push_str(&block);
        next = next.max(end);
    }
    out
}

fn page(blob: &ToolOutputBlob, offset: usize, limit: usize, room: usize) -> String {
    let (id, total) = (&blob.id, blob.total_chars);
    if offset >= total {
        return format!("[End of output `{id}`: offset {offset} >= total {total} chars]");
    }
    let mut slice = String::new();
    let mut shown = 0;
    for c in blob.content.chars().skip(offset).take(limit) {
        if slice.len() + c.len_utf8() > room {
            break;
        }
        slice.push(c);
        shown += 1;
    }
    let end = offset + shown;
    if end < total {
        slice.push_str(&format!(
            "\n\n[Showing chars {offset}-{end} of {total} total. Call read_tool_output(id=\"{id}\", offset={end}, limit={limit}) to continue.]"
        ));
    } else {
        slice.push_str(&format!(
            "\n\n[End of output `{id}`: showing chars {offset}-{end} of {total} total.]"
        ));
    }
    slice
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blob(content: &str) -> ToolOutputBlob {
        ToolOutputBlob {
            id: "out_1".into(),
            session_id: "s".into(),
            tool_name: "t".into(),
            source_hint: None,
            content: content.into(),
            total_chars: content.chars().count(),
            total_lines: content.lines().count(),
            created_at: String::new(),
        }
    }

    #[test]
    fn json_path_filters_and_projects() {
        let doc = json!({ "items": [
            { "id": 1, "state": "open", "body": "long", "user": { "login": "a" } },
            { "id": 2, "state": "closed", "body": "long", "user": { "login": "b" } },
            { "id": 3, "state": "open", "body": "long", "user": { "login": "c" } },
        ]});
        let nodes = select(&doc, "$.items[?@.state == 'open']").unwrap();
        let out = query_json(&nodes, "p", &["id", "user.login"], 0, 20, 4096);
        assert!(out.contains(r#"{"id":1,"user.login":"a"}"#), "{out}");
        assert!(out.contains(r#"{"id":3,"user.login":"c"}"#), "{out}");
        assert!(!out.contains("long"));

        let nodes = select(&doc, "$.items").unwrap();
        let out = query_json(&nodes, "$.items", &["id"], 0, 2, 4096);
        assert!(out.starts_with("[3 match(es)"), "{out}");
        assert!(out.contains("continue with offset=2"), "{out}");
        assert!(select(&doc, "$[").is_err());
    }

    #[test]
    fn broad_queries_are_bounded() {
        let doc = json!({ "items": vec!["x".repeat(300); 100] });
        let nodes = select(&doc, "$..*").unwrap();
        let out = query_json(&nodes, "$..*", &[], 0, 500, 1000);
        assert!(out.len() < 1300, "{}", out.len());
        assert!(out.contains("Size limit reached") || out.contains("Match cut off"));
    }

    #[test]
    fn grep_takes_regexes_and_clips_long_lines() {
        let content = format!("ok\nthread panicked\n{}ERROR here", "a".repeat(5000));
        let out = grep(&blob(&content), "panic|error", 0, 0, 4096);
        assert!(out.contains("thread panicked"), "{out}");
        assert!(out.contains("ERROR here"), "{out}");
        assert!(out.len() < 1000, "{}", out.len());
        assert!(grep(&blob("call foo(1)"), "foo(", 0, 0, 4096).contains("call foo(1)"));
    }
}
