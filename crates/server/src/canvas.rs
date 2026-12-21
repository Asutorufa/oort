//! The `render_canvas` contract: its schema and argument validation for standalone interactive
//! HTML/CSS/JS apps, SVG diagrams, Mermaid charts, and long-form Markdown reports rendered in
//! the side Canvas pane.
//!
//! Everything here is deterministic: the schema is frozen into the session's tool catalog and
//! canvas state/version history is derived directly from append-only `tool_call` payloads.

use serde_json::{Value, json};

pub const CANVAS_KINDS: [&str; 4] = ["html", "svg", "mermaid", "markdown"];

pub const DESCRIPTION: &str = r#"Render or incrementally update a standalone interactive Canvas artifact in the side pane.

Use `render_canvas` (NOT `render_widget`) for standalone interactive apps, full HTML/CSS/JS pages, complex SVGs, Mermaid diagrams, or long-form Markdown reports. Use `render_widget` for lightweight inline cards or small charts inside a chat bubble, and `present_file` for downloadable binary/workspace deliverables.

Three modes (reuse the same `id` across turns to create versions `v1 -> v2 -> v3`):
1. Full creation / replacement: provide `id`, `title`, `kind` (`html` | `svg` | `mermaid` | `markdown`), and `content`.
2. Incremental patch (fast, low-token, cache-friendly): provide `id`, `title`, and `patches: [{"search": "...", "replace": "..."}]` (each `search` string must match the current version's source).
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

/// The canvas kind of a file, from its extension.
pub fn kind_for_path(path: &str) -> Option<&'static str> {
    let ext = std::path::Path::new(path.trim())
        .extension()?
        .to_str()?
        .to_ascii_lowercase();
    match ext.as_str() {
        "html" | "htm" => Some("html"),
        "svg" => Some("svg"),
        "mmd" | "mermaid" => Some("mermaid"),
        "md" | "markdown" => Some("markdown"),
        _ => None,
    }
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
