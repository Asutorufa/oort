//! `@library:<id>` / `@note:<id>` Composer mentions for Library items (#318).

use oort_storage::library::LibraryStore;

use crate::api::ApiError;
use crate::mentions::{MAX_MENTION_BYTES, WorkspaceFileEntry};

/// Lists Library items matching `query` as `@` autocomplete candidates.
pub async fn library_mention_entries(
    store: &dyn LibraryStore,
    query: &str,
    limit: usize,
) -> Vec<WorkspaceFileEntry> {
    let trimmed = query.trim();
    let stripped = trimmed.strip_prefix('@').unwrap_or(trimmed);
    let q = stripped
        .strip_prefix("library:")
        .or_else(|| stripped.strip_prefix("note:"))
        .unwrap_or(stripped);

    let Ok(hits) = store
        .search_library_items(q, None, None, None, limit.clamp(1, 20))
        .await
    else {
        return Vec::new();
    };

    hits.into_iter()
        .map(|h| {
            let desc = format!(
                "{} / {} · {} (v{})",
                h.item.notebook_name, h.item.section_name, h.item.title, h.item.current_version
            );
            WorkspaceFileEntry {
                path: format!("library:{}", h.item.id),
                size_bytes: h.item.excerpt.len() as u64,
                kind: "library",
                root: None,
                server: None,
                uri: None,
                mime_type: Some(match h.item.kind.as_str() {
                    "html" => "text/html".into(),
                    "svg" => "image/svg+xml".into(),
                    "mermaid" => "text/vnd.mermaid".into(),
                    _ => "text/markdown".into(),
                }),
                description: Some(desc),
                session: None,
                chunk_count: None,
                context: None,
            }
        })
        .collect()
}

/// Renders a `@library:<id>` or `@note:<id>` mention into a `<referenced_library_item>` block.
pub async fn render_library_mention(
    store: &dyn LibraryStore,
    item_ref: &str,
) -> Result<String, ApiError> {
    let id = item_ref.trim();
    if id.is_empty() {
        return Err(ApiError::BadRequest(
            "empty @library mention reference".into(),
        ));
    }
    let detail = store.get_library_item(id).await?;
    let mut body = detail.content;
    let truncated = if body.len() > MAX_MENTION_BYTES {
        let mut end = MAX_MENTION_BYTES;
        while !body.is_char_boundary(end) && end > 0 {
            end -= 1;
        }
        body.truncate(end);
        true
    } else {
        false
    };
    let trunc_attr = if truncated { " truncated=\"true\"" } else { "" };
    Ok(format!(
        "<referenced_library_item id=\"{}\" title=\"{}\" kind=\"{}\" path=\"{} / {}\" version=\"v{}\"{trunc_attr}>\n{body}\n</referenced_library_item>",
        xml_escape(&detail.summary.id),
        xml_escape(&detail.summary.title),
        xml_escape(&detail.summary.kind),
        xml_escape(&detail.summary.notebook_name),
        xml_escape(&detail.summary.section_name),
        detail.summary.current_version,
    ))
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
