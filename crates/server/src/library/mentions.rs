//! `@library:<id>` / `@note:<id>` Composer mentions for Library items (#318).

use oort_storage::library::LibraryStore;

use crate::api::ApiError;
use crate::mentions::{MAX_MENTION_BYTES, WorkspaceFileEntry};
use crate::session_mentions::escape_attr;

/// Lists Library items matching `query` as `@` autocomplete candidates.
pub async fn library_mention_entries(
    store: &dyn LibraryStore,
    query: &str,
    limit: usize,
) -> Vec<WorkspaceFileEntry> {
    let query = query.trim();
    let query = query.strip_prefix('@').unwrap_or(query);
    let q = query
        .strip_prefix("library:")
        .or_else(|| query.strip_prefix("note:"))
        .unwrap_or(query);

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
    let mut end = detail.content.len().min(MAX_MENTION_BYTES);
    while !detail.content.is_char_boundary(end) {
        end -= 1;
    }
    let body = &detail.content[..end];
    let trunc_attr = if body.len() < detail.content.len() {
        " truncated=\"true\""
    } else {
        ""
    };
    Ok(format!(
        "<referenced_library_item id=\"{}\" title=\"{}\" kind=\"{}\" path=\"{} / {}\" version=\"v{}\"{trunc_attr}>\n{body}\n</referenced_library_item>",
        escape_attr(&detail.summary.id),
        escape_attr(&detail.summary.title),
        escape_attr(&detail.summary.kind),
        escape_attr(&detail.summary.notebook_name),
        escape_attr(&detail.summary.section_name),
        detail.summary.current_version,
    ))
}
