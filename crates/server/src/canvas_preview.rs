//! Direct HTTP preview for Canvas artifacts (`GET /api/sessions/{id}/canvas/preview/{canvas_id}`),
//! allowing browser MCP tools (or users) to load and debug a session's rendered Canvas directly.
//!
//! Every response carries `Content-Security-Policy: sandbox allow-scripts` (never `allow-same-origin`)
//! so scripts inside a Canvas execute in an opaque origin, matching the frontend's
//! `<iframe sandbox="allow-scripts">` isolation.

use std::collections::HashMap;
use std::sync::Arc;

use axum::Router;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use oort_llm::{ContentPart, Message, Role, ToolResult};
use serde::Deserialize;
use serde_json::Value;

use crate::api::ApiError;
use crate::canvas;
use crate::manager::SessionManager;
use crate::session_tools::RENDER_CANVAS;

pub(crate) fn routes() -> Router<Arc<SessionManager>> {
    Router::new().route("/sessions/{id}/canvas/preview/{canvas_id}", get(preview))
}

#[derive(Debug, Deserialize)]
struct PreviewQuery {
    /// Optional 1-based version number; defaults to the latest version.
    #[serde(default)]
    v: Option<usize>,
    /// Optional theme hint (`light` | `dark`, default `light`).
    #[serde(default)]
    mode: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum CanvasSource {
    Inline(String),
    LiveFile { path: String, root: Option<String> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DerivedVersion {
    title: String,
    kind: String,
    source: CanvasSource,
}

fn apply_patches(base: &str, patches: &[(&str, &str)]) -> String {
    let mut content = base.to_string();
    for &(search, replace) in patches {
        if search.is_empty() {
            continue;
        }
        if let Some(idx) = content.find(search) {
            content.replace_range(idx..idx + search.len(), replace);
        }
    }
    content
}

fn opt_nonempty<'a>(obj: &'a serde_json::Map<String, Value>, key: &str) -> Option<&'a str> {
    obj.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// Replays `render_canvas` tool calls for `canvas_id` from a session's message history.
fn derive_versions(messages: &[Message], canvas_id: &str) -> Vec<DerivedVersion> {
    let mut results: HashMap<&str, &ToolResult> = HashMap::new();
    for msg in messages {
        if msg.role != Role::Tool {
            continue;
        }
        for part in &msg.content {
            if let ContentPart::ToolResult(r) = part {
                results.insert(r.tool_call_id.as_str(), r);
            }
        }
    }

    let mut versions: Vec<DerivedVersion> = Vec::new();
    for msg in messages {
        if msg.role != Role::Assistant {
            continue;
        }
        for part in &msg.content {
            let ContentPart::ToolCall(call) = part else {
                continue;
            };
            let res = results.get(call.id.as_str()).copied();
            let (name, args) = match res.and_then(|r| r.ui_call.as_ref()) {
                Some(ui) => (ui.name.as_str(), &ui.arguments),
                None => (call.name.as_str(), &call.arguments),
            };
            if name != RENDER_CANVAS || res.is_some_and(|r| r.is_error) {
                continue;
            }
            let Some(obj) = args.as_object() else {
                continue;
            };
            if opt_nonempty(obj, "id") != Some(canvas_id) {
                continue;
            }

            let prev = versions.last();
            let title = opt_nonempty(obj, "title")
                .map(str::to_string)
                .or_else(|| prev.map(|p| p.title.clone()))
                .unwrap_or_else(|| canvas_id.to_string());
            let path = opt_nonempty(obj, "path").map(str::to_string);
            let root = opt_nonempty(obj, "root").map(str::to_string);
            let explicit_kind = opt_nonempty(obj, "kind")
                .filter(|k| canvas::CANVAS_KINDS.contains(k))
                .map(str::to_string);
            let kind = explicit_kind
                .or_else(|| {
                    path.as_deref()
                        .and_then(canvas::kind_for_path)
                        .map(str::to_string)
                })
                .or_else(|| prev.map(|p| p.kind.clone()))
                .unwrap_or_else(|| "html".to_string());

            let content = obj.get("content").and_then(Value::as_str);
            let patches: Vec<(&str, &str)> = obj
                .get("patches")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|item| {
                            let rec = item.as_object()?;
                            let s = rec.get("search")?.as_str()?;
                            let r = rec.get("replace")?.as_str()?;
                            (!s.is_empty()).then_some((s, r))
                        })
                        .collect()
                })
                .unwrap_or_default();

            let source = if let Some(path) = path
                && content.is_none()
                && patches.is_empty()
            {
                CanvasSource::LiveFile { path, root }
            } else if !patches.is_empty() && content.is_none() {
                let prev_text = match prev.map(|p| &p.source) {
                    Some(CanvasSource::Inline(s)) => s.as_str(),
                    _ => "",
                };
                CanvasSource::Inline(apply_patches(prev_text, &patches))
            } else if let Some(c) = content {
                CanvasSource::Inline(c.to_string())
            } else {
                continue;
            };

            versions.push(DerivedVersion {
                title,
                kind,
                source,
            });
        }
    }
    versions
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn theme_head_snippet(mode: &str) -> String {
    let dark = mode == "dark";
    let (bg, surface, text, text_muted, border, accent) = if dark {
        (
            "#141416",
            "#1A1A1D",
            "#F4F4F5",
            "#7A7A82",
            "rgba(255,255,255,0.12)",
            "#5FA987",
        )
    } else {
        (
            "#FFFFFF",
            "#FAFAFB",
            "#18181B",
            "#8E8E93",
            "rgba(0,0,0,0.12)",
            "#2F6B52",
        )
    };
    let mode_attr = if dark { "dark" } else { "light" };
    format!(
        "<style data-oort-canvas-theme>:root{{--bg:{bg};--surface:{surface};--text:{text};--text-muted:{text_muted};--border:{border};--accent:{accent};color-scheme:{mode_attr};}}</style>\
         <script data-oort-canvas-bridge>(function(){{try{{document.documentElement.setAttribute('data-mode','{mode_attr}');}}catch(_){{}}var s=null;window.oort=window.oort||{{ask:function(){{}},saveState:function(d){{s=d;}},loadState:function(){{return s;}}}};}})();</script>"
    )
}

fn render_html_preview(content: &str, mode: &str) -> String {
    let snippet = theme_head_snippet(mode);
    let lower = content.to_ascii_lowercase();
    let is_full_doc = lower.contains("<!doctype") || lower.contains("<html");
    if is_full_doc {
        if let Some(pos) = lower.find("<head")
            && let Some(rel_end) = content[pos..].find('>')
        {
            let insert_at = pos + rel_end + 1;
            let mut out = String::with_capacity(content.len() + snippet.len());
            out.push_str(&content[..insert_at]);
            out.push_str(&snippet);
            out.push_str(&content[insert_at..]);
            return out;
        }
        return format!("{snippet}{content}");
    }
    let mode_attr = if mode == "dark" { "dark" } else { "light" };
    format!(
        "<!doctype html><html data-mode=\"{mode_attr}\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">{snippet}<style>html,body{{margin:0;height:100%;background:var(--bg);color:var(--text);font-family:system-ui,-apple-system,sans-serif;}}</style></head><body>{content}</body></html>"
    )
}

fn render_text_preview(title: &str, kind: &str, content: &str, mode: &str) -> String {
    let snippet = theme_head_snippet(mode);
    let mode_attr = if mode == "dark" { "dark" } else { "light" };
    format!(
        "<!doctype html><html data-mode=\"{mode_attr}\"><head><meta charset=\"utf-8\"><title>{}</title>{snippet}<style>body{{margin:0;padding:20px;background:var(--bg);color:var(--text);font-family:ui-monospace,SFMono-Regular,Menlo,monospace;font-size:13px;line-height:1.55;}}pre{{margin:0;white-space:pre-wrap;word-break:break-word;}}</style></head><body><pre data-canvas-kind=\"{}\">{}</pre></body></html>",
        escape_html(title),
        escape_html(kind),
        escape_html(content),
    )
}

fn sandboxed_response(content_type: &'static str, body: String) -> Response {
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, HeaderValue::from_static(content_type)),
            (
                header::CONTENT_SECURITY_POLICY,
                HeaderValue::from_static("sandbox allow-scripts"),
            ),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
            (
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            ),
        ],
        body,
    )
        .into_response()
}

/// `GET /api/sessions/{id}/canvas/preview/{canvas_id}`
async fn preview(
    State(m): State<Arc<SessionManager>>,
    AxumPath((session_id, canvas_id)): AxumPath<(String, String)>,
    Query(q): Query<PreviewQuery>,
) -> Result<Response, ApiError> {
    let stored = m.store().load_state(&session_id).await?;
    let versions = derive_versions(stored.state.messages(), &canvas_id);
    if versions.is_empty() {
        return Err(ApiError::NotFound(format!(
            "canvas `{canvas_id}` not found"
        )));
    }
    let version = match q.v {
        Some(0) => {
            return Err(ApiError::NotFound("canvas version must be >= 1".into()));
        }
        Some(v) => versions
            .get(v - 1)
            .ok_or_else(|| ApiError::NotFound(format!("canvas `{canvas_id}` v{v} not found")))?,
        None => versions.last().expect("non-empty"),
    };

    let content = match &version.source {
        CanvasSource::Inline(s) => s.clone(),
        CanvasSource::LiveFile { path, root } => {
            let ws = m.session_workspace_set(&session_id).await?;
            let file = crate::canvas_file::read(ws.as_deref(), root.as_deref(), path, None)
                .await
                .map_err(ApiError::BadRequest)?;
            file.content.unwrap_or_default()
        }
    };

    let mode = if q.mode.as_deref() == Some("dark") {
        "dark"
    } else {
        "light"
    };

    Ok(match version.kind.as_str() {
        "html" => sandboxed_response(
            "text/html; charset=utf-8",
            render_html_preview(&content, mode),
        ),
        "svg" => sandboxed_response("image/svg+xml; charset=utf-8", content),
        other => sandboxed_response(
            "text/html; charset=utf-8",
            render_text_preview(&version.title, other, &content, mode),
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use oort_llm::ToolCall;
    use serde_json::json;

    #[test]
    fn replays_content_and_patches_and_skips_errors() {
        let msgs = vec![
            Message::new(
                Role::Assistant,
                vec![ContentPart::ToolCall(ToolCall {
                    id: "c1".into(),
                    name: RENDER_CANVAS.into(),
                    arguments: json!({
                        "id": "demo",
                        "title": "Demo",
                        "kind": "html",
                        "content": "<h1>v1</h1>"
                    }),
                    signature: None,
                })],
            ),
            Message::new(
                Role::Tool,
                vec![ContentPart::ToolResult(ToolResult::ok(
                    "c1",
                    Some(RENDER_CANVAS),
                    "ok",
                ))],
            ),
            Message::new(
                Role::Assistant,
                vec![ContentPart::ToolCall(ToolCall {
                    id: "c2".into(),
                    name: RENDER_CANVAS.into(),
                    arguments: json!({
                        "id": "demo",
                        "title": "Demo",
                        "patches": [{ "search": "v1", "replace": "bad" }]
                    }),
                    signature: None,
                })],
            ),
            Message::new(
                Role::Tool,
                vec![ContentPart::ToolResult(ToolResult::error(
                    "c2",
                    Some(RENDER_CANVAS),
                    "failed",
                ))],
            ),
            Message::new(
                Role::Assistant,
                vec![ContentPart::ToolCall(ToolCall {
                    id: "c3".into(),
                    name: RENDER_CANVAS.into(),
                    arguments: json!({
                        "id": "demo",
                        "title": "Demo v2",
                        "patches": [{ "search": "v1", "replace": "v2" }]
                    }),
                    signature: None,
                })],
            ),
            Message::new(
                Role::Tool,
                vec![ContentPart::ToolResult(ToolResult::ok(
                    "c3",
                    Some(RENDER_CANVAS),
                    "ok",
                ))],
            ),
        ];

        let versions = derive_versions(&msgs, "demo");
        assert_eq!(versions.len(), 2);
        assert_eq!(
            versions[0].source,
            CanvasSource::Inline("<h1>v1</h1>".into())
        );
        assert_eq!(versions[1].title, "Demo v2");
        assert_eq!(
            versions[1].source,
            CanvasSource::Inline("<h1>v2</h1>".into())
        );
    }

    #[test]
    fn html_preview_injects_theme_and_oort_stub_into_full_doc() {
        let html = render_html_preview(
            "<!doctype html><html><head><title>T</title></head><body>Hi</body></html>",
            "dark",
        );
        assert!(html.contains("data-oort-canvas-theme"));
        assert!(html.contains("data-oort-canvas-bridge"));
        assert!(html.contains("<title>T</title>"));
        assert!(html.contains("<body>Hi</body>"));
    }
}
