//! Data types for the persistent Notes & Artifacts Library (#318).

use serde::{Deserialize, Serialize};

/// Default Inbox notebook id seeded by migration `0080_library.sql`.
pub const INBOX_NOTEBOOK_ID: &str = "inbox";
/// Default Inbox section id seeded by migration `0080_library.sql`.
pub const INBOX_SECTION_ID: &str = "inbox-general";
/// Maximum UTF-8 byte length of a single library item's body content (matches `canvas_file.rs`).
pub const MAX_LIBRARY_CONTENT_BYTES: usize = 2 * 1024 * 1024;
/// Maximum UTF-8 byte length of persisted micro-app JSON state (`window.oort.saveState`).
pub const MAX_LIBRARY_STATE_BYTES: usize = 512 * 1024;
/// Consecutive manual user edits within this window coalesce into the current version.
pub const USER_EDIT_COALESCE_WINDOW_SECS: i64 = 300;
/// Valid library item kinds (matching `oort_share::canvas::CANVAS_KINDS`).
pub const LIBRARY_KINDS: [&str; 4] = ["markdown", "html", "svg", "mermaid"];

pub fn is_valid_kind(kind: &str) -> bool {
    LIBRARY_KINDS.contains(&kind)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LibraryNotebook {
    pub id: String,
    pub name: String,
    pub icon: String,
    pub color: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    pub is_inbox: bool,
    pub sort_order: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LibrarySection {
    pub id: String,
    pub notebook_id: String,
    pub name: String,
    pub color: String,
    pub is_default: bool,
    pub sort_order: i64,
    pub item_count: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LibraryNotebookNode {
    #[serde(flatten)]
    pub notebook: LibraryNotebook,
    pub item_count: i64,
    pub sections: Vec<LibrarySection>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LibraryTree {
    pub notebooks: Vec<LibraryNotebookNode>,
    pub total_items: i64,
    pub pinned_items: i64,
    pub recent_canvases_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LibraryItemSummary {
    pub id: String,
    pub section_id: String,
    pub notebook_id: String,
    pub notebook_name: String,
    pub section_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    pub title: String,
    pub kind: String,
    pub excerpt: String,
    pub current_version: i64,
    pub pinned: bool,
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_canvas_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_bot_id: Option<String>,
    pub updated_by: String,
    pub sort_order: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LibraryItemDetail {
    #[serde(flatten)]
    pub summary: LibraryItemSummary,
    pub content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state_json: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LibraryVersionMeta {
    pub item_id: String,
    pub version: i64,
    pub summary: String,
    pub author_kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    pub content_bytes: i64,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LibraryVersionDetail {
    #[serde(flatten)]
    pub meta: LibraryVersionMeta,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LibrarySearchHit {
    #[serde(flatten)]
    pub item: LibraryItemSummary,
    pub snippet: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LibraryItemPage {
    pub items: Vec<LibraryItemSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    pub has_more: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RecentCanvasEntry {
    pub session_id: String,
    pub session_title: String,
    pub canvas_id: String,
    pub title: String,
    pub kind: String,
    pub latest_version: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<String>,
    pub updated_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub library_item_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub library_item_version: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LibraryPatch {
    pub search: String,
    pub replace: String,
}

#[derive(Debug, Clone, Default)]
pub struct LibraryListQuery {
    pub notebook_id: Option<String>,
    pub section_id: Option<String>,
    pub project_id: Option<String>,
    pub kind: Option<String>,
    pub pinned_only: bool,
    pub tag: Option<String>,
    pub bot_id: Option<String>,
    pub cursor: Option<String>,
    pub limit: usize,
}

#[derive(Debug, Clone)]
pub struct CreateNotebookRequest {
    pub name: String,
    pub icon: String,
    pub color: String,
    pub project_id: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct UpdateNotebookRequest {
    pub name: Option<String>,
    pub icon: Option<String>,
    pub color: Option<String>,
    pub project_id: Option<Option<String>>,
    pub sort_order: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct CreateSectionRequest {
    pub notebook_id: String,
    pub name: String,
    pub color: String,
}

#[derive(Debug, Clone, Default)]
pub struct UpdateSectionRequest {
    pub name: Option<String>,
    pub color: Option<String>,
    pub notebook_id: Option<String>,
    pub sort_order: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct CreateLibraryItemRequest {
    pub section_id: Option<String>,
    pub parent_id: Option<String>,
    pub title: String,
    pub kind: String,
    pub content: String,
    pub pinned: bool,
    pub tags: Vec<String>,
    pub source_session_id: Option<String>,
    pub source_canvas_id: Option<String>,
    pub source_bot_id: Option<String>,
    pub author_kind: String,
    pub summary: String,
    pub state_json: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct UpdateLibraryItemRequest {
    pub section_id: Option<String>,
    pub parent_id: Option<Option<String>>,
    pub title: Option<String>,
    pub kind: Option<String>,
    pub pinned: Option<bool>,
    pub tags: Option<Vec<String>>,
    pub sort_order: Option<i64>,
    /// Full content replacement. Mutually exclusive with `patches` / `append` / `prepend`.
    pub content: Option<String>,
    /// Atomic search/replace patches applied to current content.
    pub patches: Option<Vec<LibraryPatch>>,
    /// Text appended to the end of the current content.
    pub append: Option<String>,
    /// Text prepended to the start of the current content.
    pub prepend: Option<String>,
    /// Optimistic lock: fail if `current_version != base_version`.
    pub base_version: Option<i64>,
    /// `"user"` or `"agent"`.
    pub author_kind: String,
    /// When `author_kind == "agent"` and item was last edited by user, require `user_requested`.
    pub user_requested: bool,
    pub session_id: Option<String>,
    pub summary: String,
    /// Replaces the saved micro-app state.
    pub state_json: Option<String>,
    /// Force creating a new version even for consecutive user edits within the coalesce window.
    pub force_new_version: bool,
}

#[derive(Debug, Clone)]
pub struct UpsertSessionCanvasIndex {
    pub session_id: String,
    pub canvas_id: String,
    pub title: String,
    /// `None` when the call didn't say (a patch): an indexed canvas keeps its kind.
    pub kind: Option<String>,
    pub bot_id: Option<String>,
}
