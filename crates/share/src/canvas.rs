//! Canvas artifacts: replaying `render_canvas` calls, freezing one version (a live workspace
//! file becomes its content now) and the standalone page of it.

use std::collections::HashMap;

use oort_llm::{ContentPart, Message, Role, ToolResult};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Sanitizer, Theme, escape_html, richtext};

pub const RENDER_CANVAS: &str = "render_canvas";
pub const CANVAS_KINDS: [&str; 4] = ["html", "svg", "mermaid", "markdown"];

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

/// A workspace file a canvas shows live.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LiveFile {
    pub path: String,
    pub root: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CanvasSource {
    Inline(String),
    LiveFile(LiveFile),
}

/// One version of a canvas, as the history describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanvasVersion {
    pub canvas_id: String,
    /// The tool call that made it.
    pub call_id: String,
    /// From 1, per canvas.
    pub version: usize,
    pub title: String,
    pub kind: String,
    pub source: CanvasSource,
}

/// One canvas as it was when it was shared. Never refers to a workspace.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CanvasSnapshot {
    pub id: String,
    pub title: String,
    pub kind: String,
    #[serde(default)]
    pub version: usize,
    pub content: String,
    #[serde(default)]
    pub theme: Theme,
    /// The drawn diagram of a `mermaid` canvas (data URL of a picture); without it a page shows
    /// the source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
}

impl CanvasVersion {
    /// Freezes the version. `live` is what a [`CanvasSource::LiveFile`] holds now.
    pub fn freeze(&self, live: Option<&str>, theme: Theme, clean: &Sanitizer) -> CanvasSnapshot {
        let content = match &self.source {
            CanvasSource::Inline(s) => s,
            CanvasSource::LiveFile(_) => live.unwrap_or_default(),
        };
        freeze(
            &self.canvas_id,
            &self.title,
            &self.kind,
            self.version,
            content,
            theme,
            clean,
        )
    }
}

/// A snapshot of `content`, cleaned.
pub fn freeze(
    id: &str,
    title: &str,
    kind: &str,
    version: usize,
    content: &str,
    theme: Theme,
    clean: &Sanitizer,
) -> CanvasSnapshot {
    CanvasSnapshot {
        id: id.to_string(),
        title: clean.text(title),
        kind: kind.to_string(),
        version,
        content: if kind == "markdown" {
            clean.text(content)
        } else {
            clean.source(content)
        },
        theme,
        image: None,
    }
}

fn apply_patches(base: &str, patches: &[(&str, &str)]) -> String {
    let mut content = base.to_string();
    for &(search, replace) in patches {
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

/// Replays every `render_canvas` call of a history, in order. Failed calls made no version.
pub fn derive_versions(messages: &[Message]) -> Vec<CanvasVersion> {
    let mut results: HashMap<&str, &ToolResult> = HashMap::new();
    for part in messages
        .iter()
        .filter(|m| m.role == Role::Tool)
        .flat_map(|m| &m.content)
    {
        if let ContentPart::ToolResult(r) = part {
            results.insert(r.tool_call_id.as_str(), r);
        }
    }

    let mut versions: Vec<CanvasVersion> = Vec::new();
    // Canvas id → its latest version.
    let mut latest: HashMap<String, usize> = HashMap::new();
    for part in messages
        .iter()
        .filter(|m| m.role == Role::Assistant)
        .flat_map(|m| &m.content)
    {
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
        let Some(canvas_id) = opt_nonempty(obj, "id") else {
            continue;
        };

        let prev = latest.get(canvas_id).map(|i| &versions[*i]);
        let title = opt_nonempty(obj, "title")
            .map(str::to_string)
            .or_else(|| prev.map(|p| p.title.clone()))
            .unwrap_or_else(|| canvas_id.to_string());
        let path = opt_nonempty(obj, "path").map(str::to_string);
        let root = opt_nonempty(obj, "root").map(str::to_string);
        let kind = opt_nonempty(obj, "kind")
            .filter(|k| CANVAS_KINDS.contains(k))
            .or_else(|| path.as_deref().and_then(kind_for_path))
            .map(str::to_string)
            .or_else(|| prev.map(|p| p.kind.clone()))
            .unwrap_or_else(|| "html".to_string());

        let content = obj.get("content").and_then(Value::as_str);
        let patches: Vec<(&str, &str)> = obj
            .get("patches")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|item| {
                let search = item.get("search")?.as_str()?;
                let replace = item.get("replace")?.as_str()?;
                (!search.is_empty()).then_some((search, replace))
            })
            .collect();

        let source = if let Some(c) = content {
            CanvasSource::Inline(c.to_string())
        } else if !patches.is_empty() {
            let base = match prev.map(|p| &p.source) {
                Some(CanvasSource::Inline(s)) => s.as_str(),
                _ => "",
            };
            CanvasSource::Inline(apply_patches(base, &patches))
        } else if let Some(path) = path {
            CanvasSource::LiveFile(LiveFile { path, root })
        } else {
            continue;
        };

        let version = prev.map_or(1, |p| p.version + 1);
        latest.insert(canvas_id.to_string(), versions.len());
        versions.push(CanvasVersion {
            canvas_id: canvas_id.to_string(),
            call_id: call.id.clone(),
            version,
            title,
            kind,
            source,
        });
    }
    versions
}

// ----- pages ---------------------------------------------------------------------------------

/// The theme variables a canvas is written against (the web client's defaults).
pub(crate) fn theme_variables(theme: Theme) -> &'static str {
    match theme {
        Theme::Light => {
            "--bg:#FFFFFF;--surface:#FAFAFB;--text:#18181B;--text-secondary:#52525B;\
             --text-muted:#71717A;--border:rgba(0,0,0,0.12);--accent:#2F6B52;--ok:#1F7A4C;\
             --warn:#B45309;--danger:#DC2626;color-scheme:light;"
        }
        Theme::Dark => {
            "--bg:#141416;--surface:#1A1A1D;--text:#F4F4F5;--text-secondary:#B4B4BC;\
             --text-muted:#8F8F98;--border:rgba(255,255,255,0.12);--accent:#5FA987;--ok:#6FCF97;\
             --warn:#F2C94C;--danger:#F87171;color-scheme:dark;"
        }
    }
}

/// Where [`standalone`]'s own script puts the state it saved.
const STATE_SLOT: &str = "/*oort-state*/null";

/// `window.oort` of a frozen page. `saveState` tells the page around it, which keeps the state in
/// `localStorage` where there is one; `ask` has nobody to ask and says so.
fn stub() -> String {
    format!(
        r##"<script data-oort-canvas-bridge>(function(){{
var state={STATE_SLOT},note=null;
function show(){{
  if(!note){{
    note=document.createElement("div");
    note.setAttribute("role","status");
    note.style.cssText="position:fixed;left:50%;bottom:16px;transform:translateX(-50%);z-index:2147483647;max-width:90%;padding:8px 14px;border-radius:10px;font:13px/1.5 system-ui,sans-serif;background:var(--text,#18181B);color:var(--bg,#fff);box-shadow:0 4px 16px rgba(0,0,0,.25)";
    note.textContent="This is a static snapshot: it cannot send messages to an assistant.";
  }}
  (document.body||document.documentElement).appendChild(note);
  clearTimeout(show.t);show.t=setTimeout(function(){{note.remove();}},4000);
}}
window.oort={{
  ask:function(){{show();}},
  saveState:function(d){{state=d;try{{window.parent.postMessage({{type:"oort:share:save-state",data:d}},"*");}}catch(_){{}}}},
  loadState:function(){{return state;}}
}};
}})();</script>"##
    )
}

fn head_snippet(theme: Theme) -> String {
    format!(
        "<style data-oort-canvas-theme>:root{{{}}}</style>{}",
        theme_variables(theme),
        stub()
    )
}

const SHELL_CSS: &str = "*{box-sizing:border-box}html,body{margin:0;background:var(--bg);color:var(--text);\
font-family:system-ui,-apple-system,\"Segoe UI\",sans-serif;line-height:1.6}";

/// The document a canvas runs in: its source with the theme and the `window.oort` stub. It is
/// meant for an `<iframe sandbox="allow-scripts">` or a response with the same policy.
pub fn document(canvas: &CanvasSnapshot) -> String {
    let snippet = head_snippet(canvas.theme);
    if canvas.kind == "html"
        && let Some(doc) = inject_into_document(&canvas.content, &snippet, canvas.theme)
    {
        return doc;
    }
    let (css, body) = match canvas.kind.as_str() {
        "html" => (
            "html,body{height:100%}body{padding:20px}",
            canvas.content.clone(),
        ),
        "svg" => (
            "body{min-height:100vh;display:flex;align-items:center;justify-content:center;padding:24px}\
             svg{display:block;max-width:100%;height:auto}",
            canvas.content.clone(),
        ),
        "mermaid" => (
            "body{min-height:100vh;display:flex;align-items:center;justify-content:center;padding:24px}\
             img{max-width:100%;height:auto}pre{white-space:pre-wrap}",
            match canvas
                .image
                .as_deref()
                .filter(|u| crate::is_image_data_url(u))
            {
                Some(url) => format!("<img src=\"{url}\" alt=\"{}\">", escape_html(&canvas.title)),
                None => format!(
                    "<pre data-canvas-kind=\"mermaid\">{}</pre>",
                    escape_html(&canvas.content)
                ),
            },
        ),
        _ => (
            "body{padding:28px 32px}article{max-width:740px;margin:0 auto}",
            format!(
                "<style>{}</style><article class=\"md\">{}</article>",
                richtext::CSS,
                richtext::to_html(&canvas.content, &Default::default())
            ),
        ),
    };
    format!(
        "<!doctype html><html data-mode=\"{}\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{}</title>\
         {snippet}<style>{SHELL_CSS}{css}</style></head><body>{body}</body></html>",
        canvas.theme.as_str(),
        escape_html(&canvas.title),
    )
}

/// Puts the snippet at the start of a full document's head; `None` for a fragment.
fn inject_into_document(content: &str, snippet: &str, theme: Theme) -> Option<String> {
    let lower = content.to_ascii_lowercase();
    if !lower.contains("<!doctype") && !lower.contains("<html") {
        return None;
    }
    let mut doc = content.to_string();
    // The end of the first `<tag …>`; `<header>` is not `<head>`.
    let open_end = |tag: &str| {
        lower.match_indices(tag).find_map(|(at, _)| {
            let after = at + tag.len();
            let next = lower[after..].chars().next()?;
            (next == '>' || next.is_ascii_whitespace())
                .then(|| lower[after..].find('>').map(|end| after + end + 1))?
        })
    };
    let html = open_end("<html");
    match (open_end("<head"), html) {
        (Some(at), _) => doc.insert_str(at, snippet),
        (None, Some(at)) => doc.insert_str(at, &format!("<head>{snippet}</head>")),
        // Only a doctype: whatever follows it is parsed into a head first.
        (None, None) => {
            let at = lower
                .find("<!doctype")
                .and_then(|d| lower[d..].find('>').map(|end| d + end + 1))?;
            doc.insert_str(at, snippet);
        }
    }
    if let Some(at) = html
        && !lower[..at].contains("data-mode=")
    {
        doc.insert_str(at - 1, &format!(" data-mode=\"{}\"", theme.as_str()));
    }
    Some(doc)
}

/// A string literal for an inline script; nothing in it can end the script.
fn script_string(s: &str) -> String {
    serde_json::to_string(s)
        .unwrap_or_else(|_| "\"\"".into())
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

/// A key that is the same for the same canvas, for its saved state.
fn state_key(canvas: &CanvasSnapshot) -> String {
    let hash = crc32fast::hash(canvas.content.as_bytes());
    format!("oort.share.canvas:{}:{hash:08x}", canvas.id)
}

/// One file that opens offline. The canvas itself runs in an `<iframe sandbox="allow-scripts">`,
/// so its scripts have an origin of their own wherever the file is opened; the page around it
/// only keeps what the canvas saves.
pub fn standalone(canvas: &CanvasSnapshot) -> String {
    let title = escape_html(&canvas.title);
    format!(
        r##"<!doctype html>
<html data-mode="{mode}">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta name="generator" content="Oort">
<title>{title}</title>
<style>:root{{{vars}}}html,body{{margin:0;height:100%;background:var(--bg)}}iframe{{display:block;width:100%;height:100%;border:0}}</style>
</head>
<body>
<iframe id="canvas" title="{title}" sandbox="allow-scripts"></iframe>
<script>
(function(){{
  var doc={doc},slot={slot},key={key},frame=document.getElementById("canvas"),state="null";
  try{{state=JSON.stringify(JSON.parse(localStorage.getItem(key)||"null"));}}catch(_){{}}
  state=state.replace(/</g,"\\u003c").replace(/\u2028/g,"\\u2028").replace(/\u2029/g,"\\u2029");
  window.addEventListener("message",function(e){{
    if(e.source!==frame.contentWindow||!e.data||e.data.type!=="oort:share:save-state")return;
    try{{localStorage.setItem(key,JSON.stringify(e.data.data===undefined?null:e.data.data));}}catch(_){{}}
  }});
  frame.srcdoc=doc.replace(slot,function(){{return state;}});
}})();
</script>
</body>
</html>
"##,
        mode = canvas.theme.as_str(),
        vars = theme_variables(canvas.theme),
        doc = script_string(&document(canvas)),
        slot = script_string(STATE_SLOT),
        key = script_string(&state_key(canvas)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use oort_llm::ToolCall;
    use serde_json::json;

    fn call(id: &str, args: Value) -> Message {
        Message::assistant_parts(vec![ContentPart::ToolCall(ToolCall::new(
            id,
            RENDER_CANVAS,
            args,
        ))])
    }

    fn html(content: &str) -> CanvasSnapshot {
        CanvasSnapshot {
            id: "c".into(),
            title: "A <b>".into(),
            kind: "html".into(),
            version: 1,
            content: content.into(),
            theme: Theme::Dark,
            image: None,
        }
    }

    #[test]
    fn replays_content_and_patches_and_skips_errors() {
        let msgs = vec![
            call(
                "c1",
                json!({"id": "demo", "title": "Demo", "kind": "html", "content": "<h1>v1</h1>"}),
            ),
            Message::tool_result("c1", Some(RENDER_CANVAS), "ok", false),
            call(
                "c2",
                json!({"id": "demo", "title": "Demo", "patches": [{"search": "v1", "replace": "bad"}]}),
            ),
            Message::tool_result("c2", Some(RENDER_CANVAS), "failed", true),
            call(
                "other",
                json!({"id": "chart", "title": "Chart", "kind": "svg", "content": "<svg/>"}),
            ),
            call(
                "c3",
                json!({"id": "demo", "title": "Demo v2", "patches": [{"search": "v1", "replace": "v2"}]}),
            ),
        ];
        let versions = derive_versions(&msgs);
        let shape: Vec<_> = versions
            .iter()
            .map(|v| (v.canvas_id.as_str(), v.call_id.as_str(), v.version))
            .collect();
        assert_eq!(
            shape,
            [("demo", "c1", 1), ("chart", "other", 1), ("demo", "c3", 2)]
        );
        assert_eq!(versions[2].title, "Demo v2");
        assert_eq!(
            versions[2].source,
            CanvasSource::Inline("<h1>v2</h1>".into())
        );
    }

    #[test]
    fn a_live_file_is_frozen_without_its_path() {
        let msgs = [call(
            "c1",
            json!({"id": "site", "title": "Site", "path": "secret-dir/index.html"}),
        )];
        let v = &derive_versions(&msgs)[0];
        assert_eq!(v.kind, "html");
        let clean = Sanitizer::new().folder("/work/acme", "<workspace>");
        let snap = v.freeze(
            Some("<p>now</p><!-- /work/acme/site -->"),
            Theme::Light,
            &clean,
        );
        assert_eq!(snap.content, "<p>now</p><!-- workspace/site -->");
        let page = standalone(&snap);
        assert!(!page.contains("secret-dir") && !page.contains("/work/acme"));
        assert!(page.contains("now"));
    }

    #[test]
    fn full_documents_get_theme_and_stub_in_their_head() {
        let doc = document(&html(
            "<!doctype html><html lang=\"en\"><head><title>T</title></head><body><header>Hi</header></body></html>",
        ));
        assert!(
            doc.contains(
                "<html lang=\"en\" data-mode=\"dark\"><head><style data-oort-canvas-theme>"
            )
        );
        assert!(doc.contains("data-oort-canvas-bridge"));
        assert!(doc.contains("<title>T</title>"));

        let doc = document(&html("<html><body><header>Hi</header></body></html>"));
        assert!(doc.starts_with("<html data-mode=\"dark\"><head><style"));
        assert!(document(&html("<p>x</p>")).contains("<body><p>x</p></body>"));
    }

    #[test]
    fn the_canvas_cannot_leave_its_sandbox() {
        let page = standalone(&html("<script>1</script></script><!--</iframe>"));
        assert!(page.contains("sandbox=\"allow-scripts\""));
        assert!(!page.contains("allow-same-origin"));
        // Only the page's own script is markup; the canvas is a string in it.
        assert_eq!(page.matches("<script>").count(), 1);
        assert_eq!(page.matches("</script>").count(), 1);
        assert!(page.contains("<title>A &lt;b&gt;</title>"));
        assert_eq!(document(&html("")).matches(STATE_SLOT).count(), 1);
    }

    #[test]
    fn diagrams_are_pictures_or_their_source() {
        let mut c = html("graph TD; A-->B");
        c.kind = "mermaid".into();
        assert!(
            document(&c).contains("<pre data-canvas-kind=\"mermaid\">graph TD; A--&gt;B</pre>")
        );
        c.image = Some("data:image/svg+xml;base64,PHN2Zy8+".into());
        assert!(document(&c).contains("<img src=\"data:image/svg+xml;base64,PHN2Zy8+\""));
        c.image = Some("data:text/html;base64,PHN2Zy8+".into());
        assert!(document(&c).contains("<pre"));
        c.kind = "markdown".into();
        c.content = "# Hi\n<script>x</script>".into();
        let doc = document(&c);
        assert!(doc.contains("<h1>Hi</h1>") && !doc.contains("<script>x"));
    }
}
