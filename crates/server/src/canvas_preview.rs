//! Direct HTTP preview for Canvas artifacts (`GET /api/sessions/{id}/canvas/preview/{canvas_id}`),
//! allowing browser MCP tools (or users) to load and debug a session's rendered Canvas directly.
//!
//! Every response carries `Content-Security-Policy: sandbox allow-scripts` (never `allow-same-origin`)
//! so scripts inside a Canvas execute in an opaque origin, matching the frontend's
//! `<iframe sandbox="allow-scripts">` isolation.

use std::sync::Arc;

use axum::Json;
use axum::Router;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use oort_share::canvas::{CanvasSource, CanvasVersion, derive_versions};
use serde::{Deserialize, Serialize};

use crate::api::ApiError;
use crate::manager::SessionManager;

pub(crate) fn routes() -> Router<Arc<SessionManager>> {
    Router::new()
        .route("/sessions/{id}/canvas/preview/{canvas_id}", get(preview))
        .route("/sessions/{id}/canvas/content/{canvas_id}", get(content))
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

#[derive(Debug, Deserialize)]
struct ContentQuery {
    /// Optional 1-based version number; defaults to the latest version.
    #[serde(default)]
    v: Option<usize>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CanvasContentResponse {
    pub id: String,
    pub call_id: String,
    pub version: usize,
    pub title: String,
    pub kind: String,
    pub content: String,
    pub patched: bool,
    pub patch_count: usize,
    pub failed_patches: usize,
}

pub(crate) fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn theme_head_snippet(mode: &str) -> String {
    let dark = mode == "dark";
    let (bg, surface, text, text_muted, border, accent) = if dark {
        (
            "#161616",
            "#1C1C1C",
            "#F4F4F3",
            "#7E7E7B",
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

/// A canvas version (the latest without `version_arg`) and its source.
pub(crate) async fn resolve_version_content(
    m: &SessionManager,
    session_id: &str,
    canvas_id: &str,
    version_arg: Option<usize>,
) -> Result<(CanvasVersion, String), ApiError> {
    let stored = m.store().load_state(session_id).await?;
    let mut versions = derive_versions(stored.state.messages());
    versions.retain(|v| v.canvas_id == canvas_id);
    if versions.is_empty() {
        return Err(ApiError::NotFound(format!(
            "canvas `{canvas_id}` not found"
        )));
    }
    let version = match version_arg {
        Some(0) => {
            return Err(ApiError::NotFound("canvas version must be >= 1".into()));
        }
        Some(v) => versions
            .get(v - 1)
            .cloned()
            .ok_or_else(|| ApiError::NotFound(format!("canvas `{canvas_id}` v{v} not found")))?,
        None => versions.pop().expect("non-empty"),
    };

    let content = match &version.source {
        CanvasSource::Inline(s) => s.clone(),
        CanvasSource::LiveFile(live) => {
            let ws = m.session_workspace_set(session_id).await?;
            let file =
                crate::canvas_file::read(ws.as_deref(), live.root.as_deref(), &live.path, None)
                    .await
                    .map_err(ApiError::BadRequest)?;
            file.content.unwrap_or_default()
        }
    };
    Ok((version, content))
}

/// `GET /api/sessions/{id}/canvas/content/{canvas_id}?v=`
async fn content(
    State(m): State<Arc<SessionManager>>,
    AxumPath((session_id, canvas_id)): AxumPath<(String, String)>,
    Query(q): Query<ContentQuery>,
) -> Result<Json<CanvasContentResponse>, ApiError> {
    let (version, content) = resolve_version_content(&m, &session_id, &canvas_id, q.v).await?;
    Ok(Json(CanvasContentResponse {
        id: version.canvas_id,
        call_id: version.call_id,
        version: version.version,
        title: version.title,
        kind: version.kind,
        content,
        patched: version.patched,
        patch_count: version.patch_count,
        failed_patches: version.failed_patches,
    }))
}

/// `GET /api/sessions/{id}/canvas/preview/{canvas_id}`
async fn preview(
    State(m): State<Arc<SessionManager>>,
    AxumPath((session_id, canvas_id)): AxumPath<(String, String)>,
    Query(q): Query<PreviewQuery>,
) -> Result<Response, ApiError> {
    let (version, content) = resolve_version_content(&m, &session_id, &canvas_id, q.v).await?;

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
