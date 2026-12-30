//! The `render_canvas` contract: its schema and argument validation for standalone interactive
//! HTML/CSS/JS apps, SVG diagrams, Mermaid charts, and long-form Markdown reports rendered in
//! the side Canvas pane.
//!
//! Everything here is deterministic: the schema is frozen into the session's tool catalog and
//! canvas state/version history is derived directly from append-only `tool_call` payloads.

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use oort_agent::{LocalTool, SessionStore, Tool, ToolContext, ToolError, ToolOutput};
use oort_llm::{Message, ToolDefinition};
pub use oort_share::canvas::{CANVAS_KINDS, kind_for_path};
use oort_share::canvas::{CanvasSource, CanvasVersion, derive_versions};
use serde::Serialize;
use serde_json::{Value, json};

use crate::library::LibraryScope;
use crate::session_tools::RENDER_CANVAS;

pub const READ_CANVAS: &str = "read_canvas";

pub const DESCRIPTION: &str = r#"Render or incrementally update a standalone interactive Canvas artifact in the side pane.

Use `render_canvas` (NOT `render_widget`) for standalone interactive apps, full HTML/CSS/JS pages, complex SVGs, Mermaid diagrams, or long-form Markdown reports. Use `render_widget` for lightweight inline cards or small charts inside a chat bubble, and `present_file` for downloadable binary/workspace deliverables.

Three modes (reuse the same `id` across turns to create versions `v1 -> v2 -> v3`):
1. Full creation / replacement: provide `id`, `title`, `kind` (`html` | `svg` | `mermaid` | `markdown`), and `content`.
2. Incremental patch (fast, low-token, cache-friendly): provide `id`, `title`, and `patches: [{"search": "...", "replace": "..."}]` (each `search` string must match the current version's source). If an earlier canvas's source is no longer in context (e.g. after compaction), call `read_canvas` first to inspect the canvas list or exact source before patching.
3. Live workspace file: provide `id`, `title`, and `path` (relative to the workspace; `root` picks a folder in a multi-folder workspace). `kind` is inferred from `.html`/`.htm`, `.svg`, `.mmd`/`.mermaid`, `.md`/`.markdown`. Edit the file with `write_file` / `edit_file` / scripts and the pane reloads by itself: call `render_canvas` once, not after every edit, and never paste the file's source into `content`.

Sandbox & Theme:
- HTML canvases run inside `<iframe sandbox="allow-scripts">` (never same-origin).
- Oort automatically injects `data-mode="light|dark"` on `<html>` and CSS custom properties `--bg`, `--surface`, `--text`, `--text-muted`, `--border`, and `--accent` so your UI natively matches the user's light/dark theme.
- A safe `window.oort` bridge is available inside HTML canvases:
  - `window.oort.ask(prompt: string)` sends a follow-up prompt back to you in the chat.
  - `window.oort.saveState(data)` / `window.oort.loadState()` persists JSON state per session and canvas across reloads.
- Each call returns a local `Preview URL` that browser tools can open directly to visually inspect the rendered Canvas, take screenshots, and check console errors."#;

pub fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "id": {
                "type": "string",
                "description": "Stable kebab-case slug identifying this canvas across versions (e.g. 'loan-calculator')."
            },
            "title": {
                "type": "string",
                "description": "Short human-readable title shown in the canvas header and chat card."
            },
            "kind": {
                "type": "string",
                "enum": CANVAS_KINDS,
                "description": "Artifact format. Required when creating a new canvas with `content`; optional when applying `patches`."
            },
            "content": {
                "type": "string",
                "description": "Full source content of the canvas (HTML document, SVG markup, Mermaid diagram, or Markdown report)."
            },
            "path": {
                "type": "string",
                "description": "Workspace file to render live instead of `content` / `patches` (e.g. 'site/index.html', or '<root>/<path>'). Later edits to the file reload the pane."
            },
            "root": {
                "type": "string",
                "description": "Workspace folder alias for `path` in a multi-folder workspace (default: the primary folder)."
            },
            "patches": {
                "type": "array",
                "description": "Ordered search-and-replace edits applied to the previous version of this canvas `id`.",
                "items": {
                    "type": "object",
                    "properties": {
                        "search": { "type": "string", "description": "Exact existing snippet to find." },
                        "replace": { "type": "string", "description": "Replacement text." }
                    },
                    "required": ["search", "replace"]
                }
            }
        },
        "required": ["id", "title"]
    })
}

/// Validated summary of a `render_canvas` tool call.
#[derive(Debug, PartialEq, Eq)]
pub struct ValidatedCanvas<'a> {
    pub id: &'a str,
    pub title: &'a str,
    pub kind: Option<&'a str>,
    pub patch_count: usize,
    /// A live workspace file (with `kind` inferred from it when not given).
    pub path: Option<&'a str>,
    pub root: Option<&'a str>,
}

fn opt_str<'a>(
    obj: &'a serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<&'a str>, String> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_str()
            .map(|s| Some(s.trim()).filter(|s| !s.is_empty()))
            .ok_or_else(|| format!("`{key}` must be a string")),
    }
}

pub fn validate(args: &Value) -> Result<ValidatedCanvas<'_>, String> {
    let obj = args
        .as_object()
        .ok_or_else(|| "arguments must be an object".to_string())?;

    let id = obj
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing non-empty string argument `id`".to_string())?;

    let title = obj
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing non-empty string argument `title`".to_string())?;

    let kind = match obj.get("kind") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let k = v
                .as_str()
                .ok_or_else(|| "`kind` must be a string".to_string())?;
            if !CANVAS_KINDS.contains(&k) {
                return Err(format!(
                    "`kind` must be one of {}, got `{k}`",
                    CANVAS_KINDS.join(", ")
                ));
            }
            Some(k)
        }
    };

    let has_content = match obj.get("content") {
        None | Some(Value::Null) => false,
        Some(v) => {
            let s = v
                .as_str()
                .ok_or_else(|| "`content` must be a string".to_string())?;
            if s.trim().is_empty() {
                return Err("`content` must not be empty".to_string());
            }
            true
        }
    };

    let patch_count = match obj.get("patches") {
        None | Some(Value::Null) => 0,
        Some(v) => {
            let arr = v
                .as_array()
                .ok_or_else(|| "`patches` must be an array".to_string())?;
            if arr.is_empty() && !has_content {
                return Err("`patches` must be a non-empty array".to_string());
            }
            for (idx, item) in arr.iter().enumerate() {
                let p = item
                    .as_object()
                    .ok_or_else(|| format!("`patches[{idx}]` must be an object"))?;
                let search = p
                    .get("search")
                    .and_then(Value::as_str)
                    .ok_or_else(|| format!("`patches[{idx}].search` must be a string"))?;
                if search.is_empty() {
                    return Err(format!("`patches[{idx}].search` must not be empty"));
                }
                p.get("replace")
                    .and_then(Value::as_str)
                    .ok_or_else(|| format!("`patches[{idx}].replace` must be a string"))?;
            }
            arr.len()
        }
    };

    let path = opt_str(obj, "path")?;
    let root = opt_str(obj, "root")?;
    if let Some(path) = path {
        if has_content || obj.get("patches").is_some_and(|p| !p.is_null()) {
            return Err(
                "`path` renders a workspace file: do not combine it with `content` or `patches`"
                    .into(),
            );
        }
        let kind = match kind {
            Some(k) => k,
            None => kind_for_path(path).ok_or_else(|| {
                format!(
                    "cannot tell the canvas kind of `{path}` from its extension: pass `kind` \
                     (one of {}) or use .html, .svg, .mmd or .md",
                    CANVAS_KINDS.join(", ")
                )
            })?,
        };
        return Ok(ValidatedCanvas {
            id,
            title,
            kind: Some(kind),
            patch_count: 0,
            path: Some(path),
            root,
        });
    }
    if root.is_some() {
        return Err("`root` only applies with `path`".into());
    }

    if !has_content && patch_count == 0 {
        return Err(
            "provide `content` (full canvas), `patches` (incremental edits) or `path` (a live \
             workspace file)"
                .into(),
        );
    }

    if has_content && patch_count == 0 && kind.is_none() {
        return Err(format!(
            "`kind` is required when creating a canvas with `content` (one of {})",
            CANVAS_KINDS.join(", ")
        ));
    }

    Ok(ValidatedCanvas {
        id,
        title,
        kind,
        patch_count,
        path: None,
        root: None,
    })
}

// ----- SessionDetail lightweight canvas index ------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct CanvasLiveFileView {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CanvasVersionSummary {
    pub version: usize,
    pub call_id: String,
    pub seq: usize,
    pub title: String,
    pub kind: String,
    pub patched: bool,
    pub patch_count: usize,
    pub failed_patches: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live: Option<CanvasLiveFileView>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CanvasDocumentSummary {
    pub id: String,
    pub title: String,
    pub kind: String,
    pub versions: Vec<CanvasVersionSummary>,
    pub latest_seq: usize,
}

/// Lightweight index of all canvases across the whole history (without inline source bodies),
/// included in `SessionDetail` so windowed sessions (`?tail=`) still know every canvas and its
/// true version numbers.
pub fn derive_summaries(messages: &[Message]) -> Vec<CanvasDocumentSummary> {
    let versions = derive_versions(messages);
    let mut index_by_id: HashMap<String, usize> = HashMap::new();
    let mut docs: Vec<CanvasDocumentSummary> = Vec::new();
    for v in versions {
        let live = match v.source {
            CanvasSource::LiveFile(live) => Some(CanvasLiveFileView {
                path: live.path,
                root: live.root,
            }),
            CanvasSource::Inline(_) => None,
        };
        let summary = CanvasVersionSummary {
            version: v.version,
            call_id: v.call_id,
            seq: v.seq,
            title: v.title.clone(),
            kind: v.kind.clone(),
            patched: v.patched,
            patch_count: v.patch_count,
            failed_patches: v.failed_patches,
            live,
        };
        if let Some(&idx) = index_by_id.get(&v.canvas_id) {
            let doc = &mut docs[idx];
            doc.title = v.title;
            doc.kind = v.kind;
            doc.latest_seq = v.seq;
            doc.versions.push(summary);
        } else {
            index_by_id.insert(v.canvas_id.clone(), docs.len());
            docs.push(CanvasDocumentSummary {
                id: v.canvas_id,
                title: v.title,
                kind: v.kind,
                versions: vec![summary],
                latest_seq: v.seq,
            });
        }
    }
    docs
}

// ----- render_canvas -------------------------------------------------------------------------

/// `render_canvas`; `workspace` serves its `path` mode (absent: no workspace, path refused).
#[derive(Default)]
pub struct RenderCanvas {
    pub workspace: Option<Arc<oort_tools::WorkspaceSet>>,
    /// Base preview URL (`{loopback_url}/api/sessions/{session_id}/canvas/preview`), when known.
    pub preview_base: Option<String>,
    /// Where Recent Canvases is indexed, so that listing them never scans `messages`.
    pub library: Option<LibraryScope>,
}

fn preview_url_note(base: Option<&str>, canvas_id: &str) -> String {
    let Some(base) = base else {
        return String::new();
    };
    let mut encoded = String::with_capacity(canvas_id.len());
    for b in canvas_id.as_bytes() {
        match *b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(*b as char);
            }
            other => {
                use std::fmt::Write;
                let _ = write!(&mut encoded, "%{other:02X}");
            }
        }
    }
    format!(" Preview URL: {}/{encoded}", base.trim_end_matches('/'))
}

impl RenderCanvas {
    async fn index(&self, canvas: &ValidatedCanvas<'_>) {
        if let Some(library) = &self.library {
            library
                .index_canvas(canvas.id, canvas.title, canvas.kind)
                .await;
        }
    }
}

impl Tool for RenderCanvas {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::new(RENDER_CANVAS, DESCRIPTION, schema())
    }

    fn is_read_only(&self) -> bool {
        true
    }
}

#[async_trait]
impl LocalTool for RenderCanvas {
    async fn run(&self, args: Value, ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let valid = validate(&args).map_err(ToolError::InvalidArguments)?;
        // The call id lets an ACP session match the bridge's call to the agent's report of it.
        let call = &ctx.call_id;
        let preview = preview_url_note(self.preview_base.as_deref(), valid.id);
        if let Some(path) = valid.path {
            // Checked now so a wrong path is the model's to fix, not an empty pane.
            let file = crate::canvas_file::read(self.workspace.as_deref(), valid.root, path, None)
                .await
                .map_err(ToolError::InvalidArguments)?;
            let shown = if file.root.is_empty() {
                file.path.clone()
            } else {
                format!("{}/{}", file.root, file.path)
            };
            self.index(&valid).await;
            return Ok(ToolOutput::ok(format!(
                "Displayed workspace file {shown} as canvas \"{}\" (id={}, kind={}, {} bytes, call {call}). \
                 The pane reloads whenever the file changes: keep editing the file with write_file / \
                 edit_file and do not call render_canvas again for it.{preview}",
                valid.title,
                valid.id,
                valid.kind.unwrap_or("html"),
                file.size_bytes
            )));
        }
        self.index(&valid).await;
        let msg = if valid.patch_count > 0 {
            format!(
                "Updated canvas \"{}\" (id={}, call {call}) with {} patch(es).{preview}",
                valid.title, valid.id, valid.patch_count
            )
        } else {
            format!(
                "Displayed canvas \"{}\" (id={}, kind={}, call {call}).{preview}",
                valid.title,
                valid.id,
                valid.kind.unwrap_or("html")
            )
        };
        Ok(ToolOutput::ok(msg))
    }
}

// ----- read_canvas ---------------------------------------------------------------------------

pub const READ_DESCRIPTION: &str = r#"List canvases created in the current conversation or read the exact source of a specific canvas.

- Omit `id` to list all canvases in this conversation (with their `id`, `title`, `kind`, latest version number, and source type).
- Provide `id` (and optional 1-based `version`, defaulting to the latest) to read the exact source code — useful before applying `render_canvas` `patches` when the canvas source is no longer in context (e.g. after compaction)."#;

pub fn read_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "id": {
                "type": "string",
                "description": "Canvas `id` to read. Omit to list all canvases created in the current conversation."
            },
            "version": {
                "type": "integer",
                "minimum": 1,
                "description": "Optional 1-based version number to read when `id` is provided (defaults to the latest version)."
            }
        }
    })
}

#[derive(Clone)]
pub struct CanvasReadTarget {
    pub store: Arc<dyn SessionStore>,
    pub session_id: String,
}

#[derive(Default)]
pub struct ReadCanvas {
    pub target: Option<CanvasReadTarget>,
    pub workspace: Option<Arc<oort_tools::WorkspaceSet>>,
}

impl Tool for ReadCanvas {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::new(READ_CANVAS, READ_DESCRIPTION, read_schema())
    }

    fn is_read_only(&self) -> bool {
        true
    }
}

fn format_canvas_list(versions: &[CanvasVersion]) -> String {
    let mut order: Vec<&str> = Vec::new();
    let mut latest: HashMap<&str, &CanvasVersion> = HashMap::new();
    for v in versions {
        if !latest.contains_key(v.canvas_id.as_str()) {
            order.push(v.canvas_id.as_str());
        }
        latest.insert(v.canvas_id.as_str(), v);
    }
    if order.is_empty() {
        return "No canvases have been created in this conversation yet.".into();
    }
    let mut lines = Vec::with_capacity(order.len() + 2);
    lines.push(format!("Canvases in this conversation ({}):", order.len()));
    for id in order {
        let v = latest[id];
        let src = match &v.source {
            CanvasSource::Inline(s) => format!("inline, {} bytes", s.len()),
            CanvasSource::LiveFile(live) => match &live.root {
                Some(r) => format!("workspace file: {r}/{}", live.path),
                None => format!("workspace file: {}", live.path),
            },
        };
        lines.push(format!(
            "- id={} | title={:?} | kind={} | v{} | {}",
            v.canvas_id, v.title, v.kind, v.version, src
        ));
    }
    lines.push("Call read_canvas(id=\"<id>\") to read a canvas's full source.".into());
    lines.join("\n")
}

#[async_trait]
impl LocalTool for ReadCanvas {
    async fn run(&self, args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let obj = args
            .as_object()
            .ok_or_else(|| ToolError::InvalidArguments("arguments must be an object".into()))?;
        let id = opt_str(obj, "id").map_err(ToolError::InvalidArguments)?;
        let version_arg = match obj.get("version") {
            None | Some(Value::Null) => None,
            Some(v) => {
                let n = v.as_u64().ok_or_else(|| {
                    ToolError::InvalidArguments("`version` must be a positive integer".into())
                })?;
                if n == 0 {
                    return Err(ToolError::InvalidArguments("`version` must be >= 1".into()));
                }
                Some(n as usize)
            }
        };
        if id.is_none() && version_arg.is_some() {
            return Err(ToolError::InvalidArguments(
                "`version` requires `id`".into(),
            ));
        }

        let target = self
            .target
            .as_ref()
            .ok_or_else(|| ToolError::Failed("canvas storage is unavailable".into()))?;
        let stored = target
            .store
            .load_state(&target.session_id)
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;
        let all_versions = derive_versions(stored.state.messages());

        let Some(canvas_id) = id else {
            return Ok(ToolOutput::ok(format_canvas_list(&all_versions)));
        };

        let matching: Vec<&CanvasVersion> = all_versions
            .iter()
            .filter(|v| v.canvas_id == canvas_id)
            .collect();
        if matching.is_empty() {
            let mut ids: Vec<&str> = Vec::new();
            for v in &all_versions {
                if !ids.contains(&v.canvas_id.as_str()) {
                    ids.push(v.canvas_id.as_str());
                }
            }
            let hint = if ids.is_empty() {
                "No canvases exist in this conversation.".to_string()
            } else {
                format!("Available canvas ids: {}", ids.join(", "))
            };
            return Err(ToolError::Failed(format!(
                "canvas `{canvas_id}` not found. {hint}"
            )));
        }

        let total = matching.len();
        let selected = match version_arg {
            Some(v) => matching.get(v - 1).copied().ok_or_else(|| {
                ToolError::InvalidArguments(format!(
                    "canvas `{canvas_id}` has {total} version(s); requested v{v}"
                ))
            })?,
            None => *matching.last().expect("non-empty"),
        };

        let (source_desc, content) = match &selected.source {
            CanvasSource::Inline(s) => ("inline".to_string(), s.clone()),
            CanvasSource::LiveFile(live) => {
                let file = crate::canvas_file::read(
                    self.workspace.as_deref(),
                    live.root.as_deref(),
                    &live.path,
                    None,
                )
                .await
                .map_err(ToolError::Failed)?;
                let shown = if file.root.is_empty() {
                    file.path
                } else {
                    format!("{}/{}", file.root, file.path)
                };
                (
                    format!("workspace file: {shown}"),
                    file.content.unwrap_or_default(),
                )
            }
        };

        Ok(ToolOutput::ok(format!(
            "Canvas {:?} (id={}, kind={}, v{}/{}, {})\n\n{}",
            selected.title,
            selected.canvas_id,
            selected.kind,
            selected.version,
            total,
            source_desc,
            content
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_full_creation_and_incremental_patch() {
        let create = json!({
            "id": "loan-calculator",
            "title": "Loan Calculator",
            "kind": "html",
            "content": "<!doctype html><html><body>hi</body></html>"
        });
        assert_eq!(
            validate(&create).unwrap(),
            ValidatedCanvas {
                id: "loan-calculator",
                title: "Loan Calculator",
                kind: Some("html"),
                patch_count: 0,
                path: None,
                root: None,
            }
        );

        let patch = json!({
            "id": "loan-calculator",
            "title": "Loan Calculator",
            "patches": [{ "search": "hi", "replace": "hello" }]
        });
        assert_eq!(
            validate(&patch).unwrap(),
            ValidatedCanvas {
                id: "loan-calculator",
                title: "Loan Calculator",
                kind: None,
                patch_count: 1,
                path: None,
                root: None,
            }
        );
    }

    #[test]
    fn rejects_invalid_canvas_calls() {
        assert!(validate(&json!({ "id": "a", "title": "A" })).is_err());
        assert!(
            validate(&json!({ "id": "a", "title": "A", "content": "<p>x</p>" })).is_err(),
            "missing kind on full creation"
        );
        assert!(
            validate(&json!({ "id": "a", "title": "A", "kind": "jsx", "content": "x" })).is_err()
        );
        assert!(
            validate(
                &json!({ "id": "a", "title": "A", "patches": [{ "search": "", "replace": "b" }] })
            )
            .is_err()
        );
    }

    #[test]
    fn path_mode_infers_kind_and_refuses_mixing() {
        let args = json!({ "id": "a", "title": "A", "path": "site/Index.HTML" });
        let v = validate(&args).unwrap();
        assert_eq!(
            (v.kind, v.path, v.root),
            (Some("html"), Some("site/Index.HTML"), None)
        );
        let args =
            json!({ "id": "a", "title": "A", "path": "d.txt", "kind": "markdown", "root": "docs" });
        let v = validate(&args).unwrap();
        assert_eq!((v.kind, v.root), (Some("markdown"), Some("docs")));
        for (path, kind) in [
            ("a.svg", "svg"),
            ("a.mmd", "mermaid"),
            ("a.mermaid", "mermaid"),
            ("a.md", "markdown"),
            ("a.htm", "html"),
        ] {
            assert_eq!(kind_for_path(path), Some(kind));
        }
        let err = validate(&json!({ "id": "a", "title": "A", "path": "notes.txt" })).unwrap_err();
        assert!(err.contains("kind"), "{err}");
        assert!(
            validate(&json!({ "id": "a", "title": "A", "path": "a.html", "content": "<p>x</p>" }))
                .is_err()
        );
        assert!(validate(&json!({ "id": "a", "title": "A", "path": "a.html", "patches": [{ "search": "a", "replace": "b" }] })).is_err());
        assert!(
            validate(
                &json!({ "id": "a", "title": "A", "kind": "html", "content": "x", "root": "docs" })
            )
            .is_err()
        );
        assert!(validate(&json!({ "id": "a", "title": "A", "path": 3 })).is_err());
    }
}
