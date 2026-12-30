//! Library items, versioned bodies, keyset pagination, FTS5 trigram search, and micro-app state.

use async_trait::async_trait;
use sqlx::sqlite::SqliteRow;
use sqlx::{QueryBuilder, Row, Sqlite, SqliteConnection};

use crate::SqliteSessionStore;

use super::patch::{apply_patches_atomic, build_excerpt};
use super::types::*;
use super::{LibraryError, db_err, new_id, now_secs};

const ITEM_COLUMNS: &str = "\
i.id, i.section_id, s.notebook_id, n.name AS notebook_name, s.name AS section_name, \
i.parent_id, i.title, i.kind, i.excerpt, i.current_version, i.pinned, i.tags_json, \
i.source_session_id, i.source_canvas_id, i.source_bot_id, i.updated_by, \
i.sort_order, i.created_at, i.updated_at";
const ITEM_JOINS: &str = "\
JOIN library_sections s ON s.id = i.section_id \
JOIN library_notebooks n ON n.id = s.notebook_id";
const VERSION_COLUMNS: &str = "\
item_id, version, summary, author_kind, session_id, octet_length(content) AS content_bytes, \
created_at";

fn item_summary_select() -> String {
    format!("SELECT {ITEM_COLUMNS} FROM library_items i {ITEM_JOINS}")
}

fn row_to_summary(r: &SqliteRow) -> LibraryItemSummary {
    let tags_json: String = r.get("tags_json");
    let tags: Vec<String> = serde_json::from_str(&tags_json).unwrap_or_default();
    LibraryItemSummary {
        id: r.get("id"),
        section_id: r.get("section_id"),
        notebook_id: r.get("notebook_id"),
        notebook_name: r.get("notebook_name"),
        section_name: r.get("section_name"),
        parent_id: r.get("parent_id"),
        title: r.get("title"),
        kind: r.get("kind"),
        excerpt: r.get("excerpt"),
        current_version: r.get("current_version"),
        pinned: r.get::<i64, _>("pinned") != 0,
        tags,
        source_session_id: r.get("source_session_id"),
        source_canvas_id: r.get("source_canvas_id"),
        source_bot_id: r.get("source_bot_id"),
        updated_by: r.get("updated_by"),
        sort_order: r.get("sort_order"),
        created_at: r.get("created_at"),
        updated_at: r.get("updated_at"),
    }
}

fn row_to_version_meta(r: &SqliteRow) -> LibraryVersionMeta {
    LibraryVersionMeta {
        item_id: r.get("item_id"),
        version: r.get("version"),
        summary: r.get("summary"),
        author_kind: r.get("author_kind"),
        session_id: r.get("session_id"),
        content_bytes: r.get("content_bytes"),
        created_at: r.get("created_at"),
    }
}

fn excerpt_hit(item: LibraryItemSummary) -> LibrarySearchHit {
    let snippet = item.excerpt.clone();
    LibrarySearchHit { item, snippet }
}

/// Narrows an item query to a kind, a notebook and a section; blank values mean "any".
fn push_scope(
    qb: &mut QueryBuilder<'_, Sqlite>,
    kind: Option<&str>,
    notebook_id: Option<&str>,
    section_id: Option<&str>,
) {
    for (column, value) in [
        ("i.kind", kind),
        ("s.notebook_id", notebook_id),
        ("i.section_id", section_id),
    ] {
        if let Some(value) = value.filter(|v| !v.is_empty()) {
            qb.push(format!(" AND {column} = "))
                .push_bind(value.to_string());
        }
    }
}

/// Wraps `raw` for a substring `LIKE … ESCAPE '\\'`, so `%` and `_` match themselves.
fn like_pattern(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 2);
    out.push('%');
    for c in raw.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('%');
    out
}

fn normalize_author(kind: &str) -> &'static str {
    if kind == "agent" { "agent" } else { "user" }
}

fn validate_kind(kind: &str) -> Result<(), LibraryError> {
    if is_valid_kind(kind) {
        return Ok(());
    }
    Err(LibraryError::Invalid(format!(
        "kind must be one of {}",
        LIBRARY_KINDS.join(", ")
    )))
}

fn validate_state_size(state: &str) -> Result<(), LibraryError> {
    if state.len() > MAX_LIBRARY_STATE_BYTES {
        return Err(LibraryError::Invalid(format!(
            "state exceeds {MAX_LIBRARY_STATE_BYTES} bytes"
        )));
    }
    Ok(())
}

async fn require_section(conn: &mut SqliteConnection, id: &str) -> Result<(), LibraryError> {
    sqlx::query_scalar::<_, i64>("SELECT 1 FROM library_sections WHERE id = ?")
        .bind(id)
        .fetch_optional(conn)
        .await
        .map_err(db_err)?
        .map(|_| ())
        .ok_or_else(|| LibraryError::NotFound(format!("section `{id}` not found")))
}

fn normalize_tags(tags: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for raw in tags {
        let t = raw.trim();
        if !t.is_empty() && !out.iter().any(|x: &String| x.eq_ignore_ascii_case(t)) {
            out.push(t.to_string());
        }
    }
    out
}

fn validate_content_size(content: &str) -> Result<(), LibraryError> {
    if content.len() > MAX_LIBRARY_CONTENT_BYTES {
        return Err(LibraryError::Invalid(format!(
            "content exceeds maximum size of {} bytes",
            MAX_LIBRARY_CONTENT_BYTES
        )));
    }
    Ok(())
}

/// Encodes `(pinned, updated_at, id)` as an opaque keyset pagination cursor.
fn encode_cursor(pinned: bool, updated_at: i64, id: &str) -> String {
    format!("{}:{}:{}", i64::from(pinned), updated_at, id)
}

fn decode_cursor(raw: &str) -> Result<(i64, i64, String), LibraryError> {
    let mut parts = raw.splitn(3, ':');
    let pinned: i64 = parts
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| LibraryError::Invalid("invalid pagination cursor".into()))?;
    let updated_at: i64 = parts
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| LibraryError::Invalid("invalid pagination cursor".into()))?;
    let id = parts
        .next()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| LibraryError::Invalid("invalid pagination cursor".into()))?;
    Ok((pinned, updated_at, id.to_string()))
}

async fn validate_parent(
    conn: &mut SqliteConnection,
    item_id: Option<&str>,
    section_id: &str,
    parent_id: &str,
) -> Result<(), LibraryError> {
    if item_id == Some(parent_id) {
        return Err(LibraryError::Invalid(
            "a page cannot be its own parent".into(),
        ));
    }
    let row = sqlx::query("SELECT section_id, parent_id FROM library_items WHERE id = ?")
        .bind(parent_id)
        .fetch_optional(&mut *conn)
        .await
        .map_err(db_err)?
        .ok_or_else(|| LibraryError::NotFound(format!("parent page `{parent_id}` not found")))?;

    let p_sec: String = row.get("section_id");
    let p_parent: Option<String> = row.get("parent_id");
    if p_sec != section_id {
        return Err(LibraryError::Invalid(
            "parent page must be in the same section".into(),
        ));
    }
    if p_parent.is_some() {
        return Err(LibraryError::Invalid(
            "sub-pages are limited to one level deep".into(),
        ));
    }
    if let Some(self_id) = item_id {
        let has_children: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM library_items WHERE parent_id = ?")
                .bind(self_id)
                .fetch_one(&mut *conn)
                .await
                .map_err(db_err)?;
        if has_children > 0 {
            return Err(LibraryError::Invalid(
                "a page that already has sub-pages cannot become a sub-page".into(),
            ));
        }
    }
    Ok(())
}

/// `prepend` + `current` + `append`, each starting on a line of its own.
fn join_content(prepend: Option<&str>, current: &str, append: Option<&str>) -> String {
    let mut buf = String::new();
    if let Some(pre) = prepend.filter(|s| !s.is_empty()) {
        buf.push_str(pre);
        if !pre.ends_with('\n') && !current.is_empty() {
            buf.push('\n');
        }
    }
    buf.push_str(current);
    if let Some(app) = append.filter(|s| !s.is_empty()) {
        if !buf.is_empty() && !buf.ends_with('\n') && !app.starts_with('\n') {
            buf.push('\n');
        }
        buf.push_str(app);
    }
    buf
}

/// Pages: metadata, versioned bodies, search, and micro-app state.
#[async_trait]
pub trait LibraryItemStore: Send + Sync {
    /// Lists library items using keyset cursor pagination (metadata only, no full bodies).
    async fn list_library_items(
        &self,
        query: LibraryListQuery,
    ) -> Result<LibraryItemPage, LibraryError>;
    async fn get_library_item(&self, id: &str) -> Result<LibraryItemDetail, LibraryError>;
    async fn get_library_item_by_source_canvas(
        &self,
        session_id: &str,
        canvas_id: &str,
    ) -> Result<Option<LibraryItemSummary>, LibraryError>;
    async fn create_library_item(
        &self,
        req: CreateLibraryItemRequest,
    ) -> Result<LibraryItemDetail, LibraryError>;
    async fn update_library_item(
        &self,
        id: &str,
        req: UpdateLibraryItemRequest,
    ) -> Result<LibraryItemDetail, LibraryError>;
    async fn delete_library_item(&self, id: &str) -> Result<(), LibraryError>;
    async fn list_library_versions(
        &self,
        item_id: &str,
    ) -> Result<Vec<LibraryVersionMeta>, LibraryError>;
    async fn get_library_version(
        &self,
        item_id: &str,
        version: i64,
    ) -> Result<LibraryVersionDetail, LibraryError>;
    /// Restores an older version by appending a new latest version with that version's content.
    async fn restore_library_version(
        &self,
        item_id: &str,
        version: i64,
    ) -> Result<LibraryItemDetail, LibraryError>;
    /// Persists JSON micro-app state (`window.oort.saveState`) for a saved HTML artifact.
    async fn save_library_item_state(
        &self,
        item_id: &str,
        state_json: &str,
    ) -> Result<(), LibraryError>;
    /// Searches library items via FTS5 trigram (falling back to `LIKE` for queries < 3 chars).
    async fn search_library_items(
        &self,
        query: &str,
        kind: Option<&str>,
        notebook_id: Option<&str>,
        section_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<LibrarySearchHit>, LibraryError>;
}

#[async_trait]
impl LibraryItemStore for SqliteSessionStore {
    async fn list_library_items(
        &self,
        query: LibraryListQuery,
    ) -> Result<LibraryItemPage, LibraryError> {
        let limit = if query.limit == 0 {
            50
        } else {
            query.limit.clamp(1, 200)
        };
        let fetch_limit = (limit + 1) as i64;

        let mut qb: QueryBuilder<Sqlite> = QueryBuilder::new(item_summary_select());
        qb.push(" WHERE 1=1");

        push_scope(
            &mut qb,
            query.kind.as_deref(),
            query.notebook_id.as_deref(),
            query.section_id.as_deref(),
        );
        if let Some(project_id) = query.project_id.as_deref().filter(|s| !s.is_empty()) {
            qb.push(" AND n.project_id = ").push_bind(project_id);
        }
        if query.pinned_only {
            qb.push(" AND i.pinned = 1");
        }
        if let Some(bot_id) = query.bot_id.as_deref().filter(|s| !s.is_empty()) {
            qb.push(" AND i.source_bot_id = ").push_bind(bot_id);
        }
        if let Some(tag) = query.tag.as_deref().filter(|s| !s.is_empty()) {
            qb.push(
                " AND EXISTS (SELECT 1 FROM json_each(i.tags_json) WHERE lower(value) = lower(",
            )
            .push_bind(tag)
            .push("))");
        }
        if let Some(cursor_raw) = query.cursor.as_deref().filter(|s| !s.is_empty()) {
            let (c_pinned, c_updated, c_id) = decode_cursor(cursor_raw)?;
            qb.push(" AND (i.pinned < ")
                .push_bind(c_pinned)
                .push(" OR (i.pinned = ")
                .push_bind(c_pinned)
                .push(" AND i.updated_at < ")
                .push_bind(c_updated)
                .push(") OR (i.pinned = ")
                .push_bind(c_pinned)
                .push(" AND i.updated_at = ")
                .push_bind(c_updated)
                .push(" AND i.id > ")
                .push_bind(c_id)
                .push("))");
        }

        qb.push(" ORDER BY i.pinned DESC, i.updated_at DESC, i.id ASC LIMIT ")
            .push_bind(fetch_limit);

        let rows = qb
            .build()
            .fetch_all(&self.read_pool)
            .await
            .map_err(db_err)?;

        let mut items: Vec<LibraryItemSummary> = rows.iter().map(row_to_summary).collect();
        let has_more = items.len() > limit;
        if has_more {
            items.truncate(limit);
        }
        let next_cursor = if has_more {
            items
                .last()
                .map(|last| encode_cursor(last.pinned, last.updated_at, &last.id))
        } else {
            None
        };

        Ok(LibraryItemPage {
            items,
            next_cursor,
            has_more,
        })
    }

    async fn get_library_item(&self, id: &str) -> Result<LibraryItemDetail, LibraryError> {
        let row = sqlx::query(&format!(
            "SELECT {ITEM_COLUMNS}, i.state_json, v.content \
             FROM library_items i {ITEM_JOINS} \
             JOIN library_versions v ON v.item_id = i.id AND v.version = i.current_version \
             WHERE i.id = ?"
        ))
        .bind(id)
        .fetch_optional(&self.read_pool)
        .await
        .map_err(db_err)?
        .ok_or_else(|| LibraryError::NotFound(format!("library item `{id}` not found")))?;

        Ok(LibraryItemDetail {
            summary: row_to_summary(&row),
            content: row.get("content"),
            state_json: row.get("state_json"),
        })
    }

    async fn get_library_item_by_source_canvas(
        &self,
        session_id: &str,
        canvas_id: &str,
    ) -> Result<Option<LibraryItemSummary>, LibraryError> {
        let row = sqlx::query(&format!(
            "{} WHERE i.source_session_id = ? AND i.source_canvas_id = ? \
             ORDER BY i.updated_at DESC, i.id ASC LIMIT 1",
            item_summary_select()
        ))
        .bind(session_id)
        .bind(canvas_id)
        .fetch_optional(&self.read_pool)
        .await
        .map_err(db_err)?;
        Ok(row.as_ref().map(row_to_summary))
    }

    async fn create_library_item(
        &self,
        req: CreateLibraryItemRequest,
    ) -> Result<LibraryItemDetail, LibraryError> {
        let title = req.title.trim().to_string();
        if title.is_empty() {
            return Err(LibraryError::Invalid("title must not be empty".into()));
        }
        validate_kind(&req.kind)?;
        validate_content_size(&req.content)?;
        if let Some(state) = &req.state_json {
            validate_state_size(state)?;
        }

        let section_id = req
            .section_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(INBOX_SECTION_ID)
            .to_string();
        let author_kind = normalize_author(&req.author_kind);
        let tags = normalize_tags(&req.tags);
        let tags_json = serde_json::to_string(&tags).unwrap_or_else(|_| "[]".into());
        let excerpt = build_excerpt(&req.kind, &req.content);
        let now = now_secs();
        let id = new_id("lib");

        let mut tx = self.write_pool.begin().await.map_err(db_err)?;
        require_section(&mut tx, &section_id).await?;
        if let Some(parent_id) = req.parent_id.as_deref().filter(|s| !s.is_empty()) {
            validate_parent(&mut tx, None, &section_id, parent_id).await?;
        }

        let fts_rowid = sqlx::query(
            "INSERT INTO library_items_fts (item_id, title, tags, content) VALUES (?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(&title)
        .bind(tags.join(" "))
        .bind(&req.content)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?
        .last_insert_rowid();

        sqlx::query(
            "INSERT INTO library_items \
             (id, section_id, parent_id, title, kind, excerpt, current_version, pinned, tags_json, \
              source_session_id, source_canvas_id, source_bot_id, updated_by, state_json, \
              sort_order, created_at, updated_at, fts_rowid) \
             VALUES (?, ?, ?, ?, ?, ?, 1, ?, ?, ?, ?, ?, ?, ?, 0, ?, ?, ?)",
        )
        .bind(&id)
        .bind(&section_id)
        .bind(req.parent_id.as_deref().filter(|s| !s.is_empty()))
        .bind(&title)
        .bind(&req.kind)
        .bind(&excerpt)
        .bind(i64::from(req.pinned))
        .bind(&tags_json)
        .bind(&req.source_session_id)
        .bind(&req.source_canvas_id)
        .bind(&req.source_bot_id)
        .bind(author_kind)
        .bind(&req.state_json)
        .bind(now)
        .bind(now)
        .bind(fts_rowid)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;

        sqlx::query(
            "INSERT INTO library_versions \
             (item_id, version, content, summary, author_kind, session_id, created_at) \
             VALUES (?, 1, ?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(&req.content)
        .bind(req.summary.trim())
        .bind(author_kind)
        .bind(&req.source_session_id)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;

        tx.commit().await.map_err(db_err)?;

        self.get_library_item(&id).await
    }

    async fn update_library_item(
        &self,
        id: &str,
        req: UpdateLibraryItemRequest,
    ) -> Result<LibraryItemDetail, LibraryError> {
        let content_modes = usize::from(req.content.is_some())
            + usize::from(req.patches.is_some())
            + usize::from(req.append.is_some() || req.prepend.is_some());
        if content_modes > 1 {
            return Err(LibraryError::Invalid(
                "provide at most one of `content`, `patches`, or `append`/`prepend`".into(),
            ));
        }
        if let Some(kind) = &req.kind {
            validate_kind(kind)?;
        }
        if let Some(state) = &req.state_json {
            validate_state_size(state)?;
        }

        let author_kind = normalize_author(&req.author_kind);
        let now = now_secs();

        let mut tx = self.write_pool.begin().await.map_err(db_err)?;
        let cur_row = sqlx::query(
            "SELECT section_id, parent_id, title, kind, excerpt, current_version, pinned, \
                    tags_json, updated_by, sort_order, fts_rowid \
             FROM library_items WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(db_err)?
        .ok_or_else(|| LibraryError::NotFound(format!("library item `{id}` not found")))?;

        let cur_section_id: String = cur_row.get("section_id");
        let cur_parent_id: Option<String> = cur_row.get("parent_id");
        let cur_title: String = cur_row.get("title");
        let cur_kind: String = cur_row.get("kind");
        let cur_version: i64 = cur_row.get("current_version");
        let cur_pinned: bool = cur_row.get::<i64, _>("pinned") != 0;
        let cur_tags_json: String = cur_row.get("tags_json");
        let cur_updated_by: String = cur_row.get("updated_by");
        let cur_sort_order: i64 = cur_row.get("sort_order");
        let fts_rowid: Option<i64> = cur_row.get("fts_rowid");

        if let Some(expected) = req.base_version
            && expected != cur_version
        {
            return Err(LibraryError::Conflict(format!(
                "version conflict: expected v{expected}, current is v{cur_version}; read the latest version first"
            )));
        }

        let has_content_change = content_modes > 0;
        if author_kind == "agent"
            && has_content_change
            && cur_updated_by == "user"
            && !req.user_requested
        {
            return Err(LibraryError::Conflict(
                "this item was last edited by the user; pass user_requested=true only when the user explicitly asked to modify it".into(),
            ));
        }

        let next_section_id = match req.section_id.as_deref().map(str::trim) {
            Some(s) if !s.is_empty() => {
                require_section(&mut tx, s).await?;
                s.to_string()
            }
            _ => cur_section_id.clone(),
        };

        let next_parent_id = match req.parent_id {
            Some(Some(ref pid)) if !pid.trim().is_empty() => {
                validate_parent(&mut tx, Some(id), &next_section_id, pid.trim()).await?;
                Some(pid.trim().to_string())
            }
            Some(_) => None,
            None if next_section_id != cur_section_id => None,
            None => cur_parent_id,
        };

        let next_title = match req.title {
            Some(t) => {
                let trimmed = t.trim();
                if trimmed.is_empty() {
                    return Err(LibraryError::Invalid("title must not be empty".into()));
                }
                trimmed.to_string()
            }
            None => cur_title.clone(),
        };
        let next_pinned = req.pinned.unwrap_or(cur_pinned);
        let next_tags = match req.tags {
            Some(t) => normalize_tags(&t),
            None => serde_json::from_str(&cur_tags_json).unwrap_or_default(),
        };
        let next_tags_json = serde_json::to_string(&next_tags).unwrap_or_else(|_| "[]".into());
        let next_sort_order = req.sort_order.unwrap_or(cur_sort_order);
        let next_kind = req.kind.unwrap_or_else(|| cur_kind.clone());

        let mut next_version = cur_version;
        let mut next_updated_by = cur_updated_by.as_str();
        // `Some` only when the body really changes: pinning, moving or renaming a page never reads
        // or rewrites it.
        let mut new_content: Option<String> = None;
        let mut next_excerpt: String = cur_row.get("excerpt");

        if has_content_change || next_kind != cur_kind {
            let cur = sqlx::query(
                "SELECT content, created_at FROM library_versions WHERE item_id = ? AND version = ?",
            )
            .bind(id)
            .bind(cur_version)
            .fetch_one(&mut *tx)
            .await
            .map_err(db_err)?;
            let cur_content: String = cur.get("content");
            let cur_saved_at: i64 = cur.get("created_at");

            let computed = if let Some(full) = req.content {
                full
            } else if let Some(patches) = req.patches {
                apply_patches_atomic(&cur_content, &patches)?
            } else {
                join_content(req.prepend.as_deref(), &cur_content, req.append.as_deref())
            };
            validate_content_size(&computed)?;
            next_excerpt = build_excerpt(&next_kind, &computed);

            if has_content_change && (req.force_new_version || computed != cur_content) {
                // Consecutive manual edits within the window coalesce into the current version.
                let can_coalesce = !req.force_new_version
                    && author_kind == "user"
                    && cur_updated_by == "user"
                    && (now - cur_saved_at).abs() <= USER_EDIT_COALESCE_WINDOW_SECS;
                if can_coalesce {
                    sqlx::query(
                        "UPDATE library_versions SET content = ?, created_at = ? \
                         WHERE item_id = ? AND version = ?",
                    )
                    .bind(&computed)
                    .bind(now)
                    .bind(id)
                    .bind(cur_version)
                    .execute(&mut *tx)
                    .await
                    .map_err(db_err)?;
                } else {
                    next_version = cur_version + 1;
                    sqlx::query(
                        "INSERT INTO library_versions \
                         (item_id, version, content, summary, author_kind, session_id, created_at) \
                         VALUES (?, ?, ?, ?, ?, ?, ?)",
                    )
                    .bind(id)
                    .bind(next_version)
                    .bind(&computed)
                    .bind(req.summary.trim())
                    .bind(author_kind)
                    .bind(&req.session_id)
                    .bind(now)
                    .execute(&mut *tx)
                    .await
                    .map_err(db_err)?;
                }
                next_updated_by = author_kind;
                new_content = Some(computed);
            }
        }

        sqlx::query(
            "UPDATE library_items \
             SET section_id = ?, parent_id = ?, title = ?, kind = ?, excerpt = ?, \
                 current_version = ?, pinned = ?, tags_json = ?, updated_by = ?, sort_order = ?, \
                 updated_at = ?, state_json = COALESCE(?, state_json) \
             WHERE id = ?",
        )
        .bind(&next_section_id)
        .bind(&next_parent_id)
        .bind(&next_title)
        .bind(&next_kind)
        .bind(&next_excerpt)
        .bind(next_version)
        .bind(i64::from(next_pinned))
        .bind(&next_tags_json)
        .bind(next_updated_by)
        .bind(next_sort_order)
        .bind(now)
        .bind(&req.state_json)
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;

        // If the item moved to a different section, detach any sub-pages so parent/child stay co-located.
        if next_section_id != cur_section_id {
            sqlx::query("UPDATE library_items SET parent_id = NULL WHERE parent_id = ?")
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(db_err)?;
        }

        if new_content.is_some() || next_title != cur_title || next_tags_json != cur_tags_json {
            let mut qb: QueryBuilder<Sqlite> =
                QueryBuilder::new("UPDATE library_items_fts SET title = ");
            qb.push_bind(&next_title)
                .push(", tags = ")
                .push_bind(next_tags.join(" "));
            if let Some(content) = &new_content {
                qb.push(", content = ").push_bind(content);
            }
            qb.push(" WHERE rowid = ").push_bind(fts_rowid);
            qb.build().execute(&mut *tx).await.map_err(db_err)?;
        }
        tx.commit().await.map_err(db_err)?;

        self.get_library_item(id).await
    }

    async fn delete_library_item(&self, id: &str) -> Result<(), LibraryError> {
        let res = sqlx::query("DELETE FROM library_items WHERE id = ?")
            .bind(id)
            .execute(&self.write_pool)
            .await
            .map_err(db_err)?;
        if res.rows_affected() == 0 {
            return Err(LibraryError::NotFound(format!(
                "library item `{id}` not found"
            )));
        }
        Ok(())
    }

    async fn list_library_versions(
        &self,
        item_id: &str,
    ) -> Result<Vec<LibraryVersionMeta>, LibraryError> {
        let rows = sqlx::query(&format!(
            "SELECT {VERSION_COLUMNS} FROM library_versions WHERE item_id = ? ORDER BY version DESC"
        ))
        .bind(item_id)
        .fetch_all(&self.read_pool)
        .await
        .map_err(db_err)?;
        Ok(rows.iter().map(row_to_version_meta).collect())
    }

    async fn get_library_version(
        &self,
        item_id: &str,
        version: i64,
    ) -> Result<LibraryVersionDetail, LibraryError> {
        let row = sqlx::query(&format!(
            "SELECT {VERSION_COLUMNS}, content FROM library_versions \
             WHERE item_id = ? AND version = ?"
        ))
        .bind(item_id)
        .bind(version)
        .fetch_optional(&self.read_pool)
        .await
        .map_err(db_err)?
        .ok_or_else(|| {
            LibraryError::NotFound(format!(
                "library item `{item_id}` version v{version} not found"
            ))
        })?;

        Ok(LibraryVersionDetail {
            meta: row_to_version_meta(&row),
            content: row.get("content"),
        })
    }

    async fn restore_library_version(
        &self,
        item_id: &str,
        version: i64,
    ) -> Result<LibraryItemDetail, LibraryError> {
        let old = self.get_library_version(item_id, version).await?;
        self.update_library_item(
            item_id,
            UpdateLibraryItemRequest {
                content: Some(old.content),
                author_kind: "user".into(),
                summary: format!("Restored from v{version}"),
                force_new_version: true,
                ..Default::default()
            },
        )
        .await
    }

    async fn save_library_item_state(
        &self,
        item_id: &str,
        state_json: &str,
    ) -> Result<(), LibraryError> {
        validate_state_size(state_json)?;
        let res = sqlx::query("UPDATE library_items SET state_json = ? WHERE id = ?")
            .bind(state_json)
            .bind(item_id)
            .execute(&self.write_pool)
            .await
            .map_err(db_err)?;
        if res.rows_affected() == 0 {
            return Err(LibraryError::NotFound(format!(
                "library item `{item_id}` not found"
            )));
        }
        Ok(())
    }

    async fn search_library_items(
        &self,
        query: &str,
        kind: Option<&str>,
        notebook_id: Option<&str>,
        section_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<LibrarySearchHit>, LibraryError> {
        let q = query.trim();
        let limit = limit.clamp(1, 50) as i64;
        if q.is_empty() {
            let page = self
                .list_library_items(LibraryListQuery {
                    notebook_id: notebook_id.map(str::to_string),
                    section_id: section_id.map(str::to_string),
                    kind: kind.map(str::to_string),
                    limit: limit as usize,
                    ..Default::default()
                })
                .await?;
            return Ok(page.items.into_iter().map(excerpt_hit).collect());
        }

        if q.chars().count() >= 3 {
            let mut qb: QueryBuilder<Sqlite> = QueryBuilder::new(format!(
                "SELECT {ITEM_COLUMNS}, \
                        snippet(library_items_fts, 3, '', '', '…', 24) AS match_snippet \
                 FROM library_items_fts f \
                 JOIN library_items i ON i.id = f.item_id {ITEM_JOINS} \
                 WHERE library_items_fts MATCH "
            ));
            qb.push_bind(format!("\"{}\"", q.replace('"', "\"\"")));
            push_scope(&mut qb, kind, notebook_id, section_id);
            // One weight per column, the unindexed `item_id` included.
            qb.push(
                " ORDER BY bm25(library_items_fts, 0.0, 4.0, 2.0, 1.0), i.updated_at DESC LIMIT ",
            )
            .push_bind(limit);

            let rows = qb
                .build()
                .fetch_all(&self.read_pool)
                .await
                .map_err(db_err)?;
            return Ok(rows
                .iter()
                .map(|r| {
                    let mut hit = excerpt_hit(row_to_summary(r));
                    let matched: String = r.get("match_snippet");
                    if !matched.trim().is_empty() {
                        hit.snippet = matched;
                    }
                    hit
                })
                .collect());
        }

        // The trigram index needs 3 chars; shorter queries scan title, tags and excerpt (`LIKE`
        // already ignores ASCII case).
        let pattern = like_pattern(q);
        let mut qb: QueryBuilder<Sqlite> = QueryBuilder::new(item_summary_select());
        qb.push(" WHERE (i.title LIKE ")
            .push_bind(pattern.clone())
            .push(" ESCAPE '\\' OR i.tags_json LIKE ")
            .push_bind(pattern.clone())
            .push(" ESCAPE '\\' OR i.excerpt LIKE ")
            .push_bind(pattern)
            .push(" ESCAPE '\\')");
        push_scope(&mut qb, kind, notebook_id, section_id);
        qb.push(" ORDER BY i.pinned DESC, i.updated_at DESC LIMIT ")
            .push_bind(limit);

        let rows = qb
            .build()
            .fetch_all(&self.read_pool)
            .await
            .map_err(db_err)?;
        Ok(rows
            .iter()
            .map(|r| excerpt_hit(row_to_summary(r)))
            .collect())
    }
}
