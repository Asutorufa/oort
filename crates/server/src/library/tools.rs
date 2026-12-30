//! Built-in agent tools for the Notes & Artifacts Library (#318):
//! - `list_library_notebooks` (read-only)
//! - `search_library` (read-only)
//! - `read_library_item` (read-only, supports line ranges and outline mode)
//! - `save_library_item` (write: Create / atomic Patch / Append / Prepend / Metadata-only / Replace)

use std::sync::Arc;

use async_trait::async_trait;
use oort_agent::{LocalTool, LocalToolExecutor, Tool, ToolContext, ToolError, ToolOutput};
use oort_llm::ToolDefinition;
use oort_storage::library::*;
use serde_json::{Value, json};

pub const LIST_LIBRARY_NOTEBOOKS: &str = "list_library_notebooks";
pub const SEARCH_LIBRARY: &str = "search_library";
pub const READ_LIBRARY_ITEM: &str = "read_library_item";
pub const SAVE_LIBRARY_ITEM: &str = "save_library_item";

/// The Library as one session sees it.
#[derive(Clone)]
pub struct LibraryScope {
    pub store: Arc<dyn LibraryStore>,
    pub session_id: Option<String>,
    pub bot_id: Option<String>,
    /// A private chat only reads: nothing about it may reach the disk.
    pub private: bool,
}

impl LibraryScope {
    /// Records a committed `render_canvas` for Recent Canvases.
    pub async fn index_canvas(&self, canvas_id: &str, title: &str, kind: Option<&str>) {
        let Some(session_id) = self.session_id.clone().filter(|_| !self.private) else {
            return;
        };
        let entry = UpsertSessionCanvasIndex {
            session_id,
            canvas_id: canvas_id.to_string(),
            title: title.to_string(),
            kind: kind.map(str::to_string),
            bot_id: self.bot_id.clone(),
        };
        if let Err(e) = self.store.upsert_session_canvas_index(entry).await {
            tracing::warn!(error = %e, "canvas not indexed");
        }
    }
}

/// Registers the Library tools on a session's local tool executor; a private scope gets no
/// `save_library_item`.
pub fn register_library_tools(ex: LocalToolExecutor, scope: LibraryScope) -> LocalToolExecutor {
    let store = &scope.store;
    let ex = ex
        .with_tool(Arc::new(ListLibraryNotebooks {
            store: store.clone(),
        }))
        .with_tool(Arc::new(SearchLibrary {
            store: store.clone(),
        }))
        .with_tool(Arc::new(ReadLibraryItem {
            store: store.clone(),
        }));
    if scope.private {
        return ex;
    }
    ex.with_tool(Arc::new(SaveLibraryItem(scope)))
}

/// The value of a text argument, trimmed; a blank one is missing.
fn text_arg<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// An untouched text argument: spaces and newlines may matter.
fn raw_arg(args: &Value, key: &str) -> Option<String> {
    args.get(key).and_then(Value::as_str).map(str::to_string)
}

fn item_id_arg(args: &Value) -> Option<&str> {
    text_arg(args, "id").or_else(|| text_arg(args, "item_id"))
}

fn failed(e: LibraryError) -> ToolError {
    ToolError::Failed(e.to_string())
}

// ----- list_library_notebooks ----------------------------------------------------------------

struct ListLibraryNotebooks {
    store: Arc<dyn LibraryStore>,
}

impl Tool for ListLibraryNotebooks {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::new(
            LIST_LIBRARY_NOTEBOOKS,
            "List the user's Library notebooks and sections (Two-level OneNote-style hierarchy) \
             with item counts. Call this before filing a new note or artifact so you can pick an \
             existing notebook and section.",
            json!({ "type": "object", "properties": {} }),
        )
    }

    fn is_read_only(&self) -> bool {
        true
    }
}

#[async_trait]
impl LocalTool for ListLibraryNotebooks {
    async fn run(&self, _args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let tree = self.store.library_tree().await.map_err(failed)?;
        let mut lines = vec![format!(
            "Library ({} items, {} pinned):",
            tree.total_items, tree.pinned_items
        )];
        for nb in &tree.notebooks {
            lines.push(format!(
                "- Notebook \"{}\" (id={}, {} items)",
                nb.notebook.name, nb.notebook.id, nb.item_count
            ));
            for sec in &nb.sections {
                lines.push(format!(
                    "  - Section \"{}\" (id={}, {} items)",
                    sec.name, sec.id, sec.item_count
                ));
            }
        }
        Ok(ToolOutput::ok(lines.join("\n")))
    }
}

// ----- search_library ------------------------------------------------------------------------

struct SearchLibrary {
    store: Arc<dyn LibraryStore>,
}

impl Tool for SearchLibrary {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::new(
            SEARCH_LIBRARY,
            "Search the user's Library (notes, Markdown docs, HTML apps, SVG/Mermaid diagrams) \
             by keyword, kind, notebook, or section. Returns matching titles, paths, versions, \
             and excerpts without loading full bodies.",
            json!({
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Search keywords (substring/trigram match across title, tags, and content). Omit or leave empty to list recent items."
                    },
                    "kind": {
                        "type": "string",
                        "enum": LIBRARY_KINDS,
                        "description": "Optional filter by artifact kind."
                    },
                    "notebook_id": {
                        "type": "string",
                        "description": "Optional notebook id filter."
                    },
                    "section_id": {
                        "type": "string",
                        "description": "Optional section id filter."
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 50,
                        "description": "Maximum results to return (default 10)."
                    }
                }
            }),
        )
    }

    fn is_read_only(&self) -> bool {
        true
    }
}

#[async_trait]
impl LocalTool for SearchLibrary {
    async fn run(&self, args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let query = args.get("query").and_then(Value::as_str).unwrap_or("");
        let kind = args.get("kind").and_then(Value::as_str);
        let notebook_id = args.get("notebook_id").and_then(Value::as_str);
        let section_id = args.get("section_id").and_then(Value::as_str);
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .map(|n| n as usize)
            .unwrap_or(10);

        let hits = self
            .store
            .search_library_items(query, kind, notebook_id, section_id, limit)
            .await
            .map_err(failed)?;

        if hits.is_empty() {
            return Ok(ToolOutput::ok("No matching items found in Library."));
        }
        let mut lines = Vec::with_capacity(hits.len() + 1);
        lines.push(format!("Found {} library item(s):", hits.len()));
        for h in hits {
            let tags = if h.item.tags.is_empty() {
                String::new()
            } else {
                format!(" [{}]", h.item.tags.join(", "))
            };
            lines.push(format!(
                "- id={} | {} / {} | \"{}\" ({}, v{}, updated_by={}){}\n  {}",
                h.item.id,
                h.item.notebook_name,
                h.item.section_name,
                h.item.title,
                h.item.kind,
                h.item.current_version,
                h.item.updated_by,
                tags,
                h.snippet
            ));
        }
        Ok(ToolOutput::ok(lines.join("\n")))
    }
}

// ----- read_library_item ---------------------------------------------------------------------

struct ReadLibraryItem {
    store: Arc<dyn LibraryStore>,
}

impl Tool for ReadLibraryItem {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::new(
            READ_LIBRARY_ITEM,
            "Read a Library item's content and metadata (`version`, `updated_by`, path). \
             Supports optional `start_line` / `end_line` (1-based) or `outline: true` for long \
             Markdown documents. Always read before applying `save_library_item` patches. \
             When referencing a Library item or section in Markdown replies or notes, use \
             standard links `[label](library:<id>)`, `[label](library:<id>#Heading)`, or \
             `[label](library:<id>#L10-L25)` (percent-encode spaces in `#Heading`) so the UI \
             renders live hover previews and click-to-jump navigation.",
            json!({
                "type": "object",
                "properties": {
                    "id": {
                        "type": "string",
                        "description": "Library item id."
                    },
                    "start_line": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "Optional 1-based start line."
                    },
                    "end_line": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "Optional 1-based inclusive end line."
                    },
                    "outline": {
                        "type": "boolean",
                        "description": "If true, return only Markdown headings with line numbers instead of full text."
                    }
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
impl LocalTool for ReadLibraryItem {
    async fn run(&self, args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let id = item_id_arg(&args)
            .ok_or_else(|| ToolError::InvalidArguments("`id` is required".into()))?;
        let outline = args
            .get("outline")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let start_line = args
            .get("start_line")
            .and_then(Value::as_u64)
            .map(|n| n as usize);
        let end_line = args
            .get("end_line")
            .and_then(Value::as_u64)
            .map(|n| n as usize);

        let detail = self.store.get_library_item(id).await.map_err(failed)?;

        let all_lines: Vec<&str> = detail.content.lines().collect();
        let header = format!(
            "Library Item: \"{}\" (id={}, kind={}, path={} / {}, version=v{}, updated_by={}, total_lines={})",
            detail.summary.title,
            detail.summary.id,
            detail.summary.kind,
            detail.summary.notebook_name,
            detail.summary.section_name,
            detail.summary.current_version,
            detail.summary.updated_by,
            all_lines.len()
        );

        if outline {
            let headings: Vec<String> = all_lines
                .iter()
                .enumerate()
                .filter(|(_, line)| line.trim_start().starts_with('#'))
                .map(|(idx, line)| format!("L{}: {}", idx + 1, line.trim()))
                .collect();
            let body = if headings.is_empty() {
                "(no Markdown headings found)".to_string()
            } else {
                headings.join("\n")
            };
            return Ok(ToolOutput::ok(format!("{header}\n\n{body}")));
        }

        let body = if start_line.is_some() || end_line.is_some() {
            let s = start_line.unwrap_or(1).max(1);
            let e = end_line.unwrap_or(all_lines.len()).min(all_lines.len());
            if s > e || s > all_lines.len() {
                String::new()
            } else {
                all_lines[s - 1..e]
                    .iter()
                    .enumerate()
                    .map(|(i, line)| format!("{} | {line}", s + i))
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        } else {
            detail.content
        };

        Ok(ToolOutput::ok(format!("{header}\n\n{body}")))
    }
}

// ----- save_library_item ---------------------------------------------------------------------

struct SaveLibraryItem(LibraryScope);

impl SaveLibraryItem {
    /// The section named by `section_id`, or by `notebook` / `section`, which are created if new:
    /// only ask once the rest of the call is known to be valid.
    async fn target_section(&self, args: &Value) -> Result<Option<String>, ToolError> {
        self.0
            .store
            .resolve_section(
                text_arg(args, "section_id"),
                text_arg(args, "notebook"),
                text_arg(args, "section"),
            )
            .await
            .map_err(failed)
    }
}

const SAVE_DESCRIPTION: &str = r#"Create or incrementally update a persistent note or artifact in the user's Library.

Five modes:
1. Create: omit `id`; provide `title`, `kind` (`markdown` | `html` | `svg` | `mermaid`), `content`, and optional `notebook` / `section` (by name, auto-created if needed) or `section_id`.
2. Incremental Patch (preferred for edits): provide `id`, `base_version`, and `patches: [{"search": "...", "replace": "..."}]`. Patches are applied atomically — each `search` must match uniquely; call `read_library_item` first if unsure.
3. Append / Prepend (ideal for adding entries to logs/notes): provide `id` and `append` (or `prepend`).
4. Metadata-only (rename, move section, tag, pin, set sub-page): provide `id` and metadata fields without content changes.
5. Full Replace: provide `id`, `base_version`, and `content` (only for major rewrites).

If an item was last edited by the user (`updated_by: user`), set `user_requested: true` only when the user explicitly asked to modify it.

Cross-references: When citing another Library item or a specific section inside Markdown notes (or chat replies), write standard Markdown links `[label](library:<id>)`, `[label](library:<id>#Heading)`, or `[label](library:<id>#L10-L25)` (percent-encode spaces/parentheses in `#Heading`). The UI automatically shows a live hover preview card and jumps directly to the referenced section on click."#;

impl Tool for SaveLibraryItem {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::new(
            SAVE_LIBRARY_ITEM,
            SAVE_DESCRIPTION,
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Existing library item id (omit to create a new item)." },
                    "title": { "type": "string", "description": "Item title (required on create)." },
                    "kind": { "type": "string", "enum": LIBRARY_KINDS, "description": "Item format (default `markdown` on create)." },
                    "notebook": { "type": "string", "description": "Target notebook name (case-insensitive; created if absent)." },
                    "section": { "type": "string", "description": "Target section name inside the notebook (created if absent)." },
                    "section_id": { "type": "string", "description": "Exact target section id (overrides `notebook`/`section`)." },
                    "parent_id": { "type": ["string", "null"], "description": "Optional parent page id in the same section (max 1 sub-page level)." },
                    "tags": { "type": "array", "items": { "type": "string" }, "description": "Optional tags." },
                    "pinned": { "type": "boolean", "description": "Pin/unpin the item." },
                    "content": { "type": "string", "description": "Full content (create or full replace)." },
                    "patches": {
                        "type": "array",
                        "description": "Atomic ordered search-and-replace patches applied to the current content.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "search": { "type": "string" },
                                "replace": { "type": "string" }
                            },
                            "required": ["search", "replace"]
                        }
                    },
                    "append": { "type": "string", "description": "Text to append to the end of the item." },
                    "prepend": { "type": "string", "description": "Text to prepend to the start of the item." },
                    "base_version": { "type": "integer", "minimum": 1, "description": "Optimistic lock against current_version." },
                    "summary": { "type": "string", "description": "Short changelog note for this version." },
                    "user_requested": { "type": "boolean", "description": "Must be true to modify an item whose last edit was by the user." }
                }
            }),
        )
    }

    fn is_read_only(&self) -> bool {
        false
    }
}

#[async_trait]
impl LocalTool for SaveLibraryItem {
    async fn run(&self, args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        if !args.is_object() {
            return Err(ToolError::InvalidArguments(
                "arguments must be an object".into(),
            ));
        }
        let given = |key: &str| args.get(key).is_some_and(|v| !v.is_null());
        let store = &self.0.store;
        let tags = args.get("tags").and_then(Value::as_array).map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect::<Vec<_>>()
        });
        let pinned = args.get("pinned").and_then(Value::as_bool);
        let summary = raw_arg(&args, "summary").unwrap_or_default();

        if let Some(item_id) = item_id_arg(&args) {
            let patches = given("patches")
                .then(|| serde_json::from_value::<Vec<LibraryPatch>>(args["patches"].clone()))
                .transpose()
                .map_err(|e| ToolError::InvalidArguments(format!("invalid patches: {e}")))?;
            let parent_id = match args.get("parent_id") {
                None => None,
                Some(Value::Null) => Some(None),
                Some(Value::String(s)) => Some(Some(s.clone())),
                Some(_) => {
                    return Err(ToolError::InvalidArguments(
                        "`parent_id` must be a string or null".into(),
                    ));
                }
            };
            let updated = store
                .update_library_item(
                    item_id,
                    UpdateLibraryItemRequest {
                        section_id: self.target_section(&args).await?,
                        parent_id,
                        title: raw_arg(&args, "title"),
                        pinned,
                        tags,
                        content: raw_arg(&args, "content"),
                        patches,
                        append: raw_arg(&args, "append"),
                        prepend: raw_arg(&args, "prepend"),
                        base_version: args.get("base_version").and_then(Value::as_i64),
                        author_kind: "agent".into(),
                        user_requested: args
                            .get("user_requested")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                        session_id: self.0.session_id.clone(),
                        summary,
                        ..Default::default()
                    },
                )
                .await
                .map_err(failed)?
                .summary;

            return Ok(ToolOutput::ok(format!(
                "Updated Library item \"{}\" (id={}, path={} / {}, version=v{}).",
                updated.title,
                updated.id,
                updated.notebook_name,
                updated.section_name,
                updated.current_version
            )));
        }

        // Create mode: never fall through when update-only fields were provided without `id`.
        if ["patches", "append", "prepend", "base_version"]
            .into_iter()
            .any(given)
        {
            return Err(ToolError::InvalidArguments(
                "`id` is required when using `patches`, `append`, `prepend`, or `base_version` \
                 (pass the existing item's `id` to update it in place)"
                    .into(),
            ));
        }

        let title = text_arg(&args, "title")
            .ok_or_else(|| ToolError::InvalidArguments("`title` is required when creating".into()))?
            .to_string();
        let kind = text_arg(&args, "kind").unwrap_or("markdown").to_string();
        if !is_valid_kind(&kind) {
            return Err(ToolError::InvalidArguments(format!(
                "`kind` must be one of {}",
                LIBRARY_KINDS.join(", ")
            )));
        }
        let content = raw_arg(&args, "content").ok_or_else(|| {
            ToolError::InvalidArguments("`content` is required when creating".into())
        })?;

        let created = store
            .create_library_item(CreateLibraryItemRequest {
                section_id: self.target_section(&args).await?,
                parent_id: raw_arg(&args, "parent_id"),
                title,
                kind,
                content,
                pinned: pinned.unwrap_or(false),
                tags: tags.unwrap_or_default(),
                source_session_id: self.0.session_id.clone(),
                source_canvas_id: None,
                source_bot_id: self.0.bot_id.clone(),
                author_kind: "agent".into(),
                summary,
                state_json: None,
            })
            .await
            .map_err(failed)?
            .summary;

        Ok(ToolOutput::ok(format!(
            "Created Library item \"{}\" (id={}, kind={}, path={} / {}, version=v1).",
            created.title, created.id, created.kind, created.notebook_name, created.section_name
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oort_storage::SqliteSessionStore;

    fn test_ctx() -> ToolContext {
        ToolContext {
            call_id: "call_test".into(),
            cancel: tokio_util::sync::CancellationToken::new(),
            output: None,
            prompter: None,
        }
    }

    #[tokio::test]
    async fn save_library_item_patch_updates_in_place_without_title_or_content() {
        let store: Arc<dyn LibraryStore> = Arc::new(
            SqliteSessionStore::connect("sqlite::memory:")
                .await
                .unwrap(),
        );
        let tool = SaveLibraryItem(LibraryScope {
            store: store.clone(),
            session_id: Some("sess_1".into()),
            bot_id: None,
            private: false,
        });

        // 1. Create
        let created = store
            .create_library_item(CreateLibraryItemRequest {
                section_id: None,
                parent_id: None,
                title: "Notes".into(),
                kind: "markdown".into(),
                content: "line 1\nline 2".into(),
                pinned: false,
                tags: vec![],
                source_session_id: None,
                source_canvas_id: None,
                source_bot_id: None,
                author_kind: "agent".into(),
                summary: String::new(),
                state_json: None,
            })
            .await
            .unwrap();
        let id = created.summary.id.clone();

        // 2. Patch with id + base_version + patches (no title, no content)
        let out = tool
            .run(
                json!({
                    "id": id,
                    "base_version": 1,
                    "patches": [{ "search": "line 2", "replace": "line 2 (patched)" }]
                }),
                test_ctx(),
            )
            .await
            .unwrap();
        assert!(out.content.contains("version=v2"));

        let loaded = store.get_library_item(&id).await.unwrap();
        assert_eq!(loaded.summary.current_version, 2);
        assert_eq!(loaded.content, "line 1\nline 2 (patched)");

        // 3. Patch with `item_id` alias also updates in place (v2 -> v3)
        let out2 = tool
            .run(
                json!({
                    "item_id": id,
                    "base_version": 2,
                    "patches": [{ "search": "line 1", "replace": "LINE 1" }]
                }),
                test_ctx(),
            )
            .await
            .unwrap();
        assert!(out2.content.contains("version=v3"));

        // 4. Patch without id must fail with InvalidArguments instead of falling into Create
        let err = tool
            .run(
                json!({
                    "base_version": 3,
                    "patches": [{ "search": "LINE 1", "replace": "x" }]
                }),
                test_ctx(),
            )
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("`id` is required"),
            "unexpected error: {err}"
        );

        // 5. An invalid call leaves no notebook behind
        let err = tool
            .run(json!({ "title": "Trip", "notebook": "Travel" }), test_ctx())
            .await
            .unwrap_err();
        assert!(err.to_string().contains("`content` is required"));
        assert_eq!(store.library_tree().await.unwrap().notebooks.len(), 1);
    }
}
