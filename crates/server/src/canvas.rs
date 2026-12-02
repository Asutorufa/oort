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

Two modes (reuse the same `id` across turns to create versions `v1 -> v2 -> v3`):
1. Full creation / replacement: provide `id`, `title`, `kind` (`html` | `svg` | `mermaid` | `markdown`), and `content`.
2. Incremental patch (fast, low-token, cache-friendly): provide `id`, `title`, and `patches: [{"search": "...", "replace": "..."}]` (each `search` string must match the current version's source).

Sandbox & Theme:
- HTML canvases run inside `<iframe sandbox="allow-scripts">` (never same-origin).
- Oort automatically injects `data-mode="light|dark"` on `<html>` and CSS custom properties `--bg`, `--surface`, `--text`, `--text-muted`, `--border`, and `--accent` so your UI natively matches the user's light/dark theme.
- A safe `window.oort` bridge is available inside HTML canvases:
  - `window.oort.ask(prompt: string)` sends a follow-up prompt back to you in the chat.
  - `window.oort.saveState(data)` / `window.oort.loadState()` persists JSON state per session and canvas across reloads."#;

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

    if !has_content && patch_count == 0 {
        return Err(
            "provide either `content` (full canvas) or `patches` (incremental edits)".into(),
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
}
