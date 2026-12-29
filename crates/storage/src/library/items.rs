//! Library items, versioned bodies, keyset pagination, FTS5 trigram search, and micro-app state.

use sqlx::sqlite::SqliteRow;
use sqlx::{QueryBuilder, Row, Sqlite, SqliteConnection};

use crate::SqliteSessionStore;

use super::patch::{apply_patches_atomic, build_excerpt};
use super::types::*;
use super::{LibraryError, db_err, new_id, now_secs};

const ITEM_SUMMARY_SELECT: &str = "\
SELECT i.id, i.section_id, s.notebook_id, n.name AS notebook_name, s.name AS section_name, \
       i.parent_id, i.title, i.kind, i.excerpt, i.current_version, i.pinned, i.tags_json, \
       i.source_session_id, i.source_canvas_id, i.source_bot_id, i.updated_by, \
       i.sort_order, i.created_at, i.updated_at \
FROM library_items i \
JOIN library_sections s ON s.id = i.section_id \
JOIN library_notebooks n ON n.id = s.notebook_id";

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

async fn sync_fts(
    conn: &mut SqliteConnection,
    item_id: &str,
    title: &str,
    tags: &[String],
    content: &str,
) -> Result<(), LibraryError> {
    sqlx::query("DELETE FROM library_items_fts WHERE item_id = ?")
        .bind(item_id)
        .execute(&mut *conn)
        .await
        .map_err(db_err)?;
    let tags_text = tags.join(" ");
    sqlx::query(
        "INSERT INTO library_items_fts (item_id, title, tags, content) VALUES (?, ?, ?, ?)",
    )
    .bind(item_id)
    .bind(title)
    .bind(&tags_text)
    .bind(content)
    .execute(&mut *conn)
    .await
    .map_err(db_err)?;
    Ok(())
}

impl SqliteSessionStore {
    /// Lists library items using keyset cursor pagination (metadata only, no full bodies).
    pub async fn list_library_items(
        &self,
        query: LibraryListQuery,
    ) -> Result<LibraryItemPage, LibraryError> {
        let limit = if query.limit == 0 {
            50
        } else {
            query.limit.clamp(1, 200)
        };
        let fetch_limit = (limit + 1) as i64;

        let mut qb: QueryBuilder<Sqlite> = QueryBuilder::new(ITEM_SUMMARY_SELECT);
        qb.push(" WHERE 1=1");

        if let Some(section_id) = query.section_id.as_deref().filter(|s| !s.is_empty()) {
            qb.push(" AND i.section_id = ").push_bind(section_id);
        }
        if let Some(notebook_id) = query.notebook_id.as_deref().filter(|s| !s.is_empty()) {
            qb.push(" AND s.notebook_id = ").push_bind(notebook_id);
        }
        if let Some(project_id) = query.project_id.as_deref().filter(|s| !s.is_empty()) {
            qb.push(" AND n.project_id = ").push_bind(project_id);
        }
        if let Some(kind) = query.kind.as_deref().filter(|s| !s.is_empty()) {
            qb.push(" AND i.kind = ").push_bind(kind);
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

    pub async fn get_library_item(&self, id: &str) -> Result<LibraryItemDetail, LibraryError> {
        let row = sqlx::query(&format!("{ITEM_SUMMARY_SELECT} WHERE i.id = ?"))
            .bind(id)
            .fetch_optional(&self.read_pool)
            .await
            .map_err(db_err)?
            .ok_or_else(|| LibraryError::NotFound(format!("library item `{id}` not found")))?;

        let summary = row_to_summary(&row);
        let content: String = sqlx::query_scalar(
            "SELECT content FROM library_versions WHERE item_id = ? AND version = ?",
        )
        .bind(id)
        .bind(summary.current_version)
        .fetch_optional(&self.read_pool)
        .await
        .map_err(db_err)?
        .unwrap_or_default();

        let state_json: Option<String> =
            sqlx::query_scalar("SELECT state_json FROM library_items WHERE id = ?")
                .bind(id)
                .fetch_one(&self.read_pool)
                .await
                .map_err(db_err)?;

        Ok(LibraryItemDetail {
            summary,
            content,
            state_json,
        })
    }

    pub async fn get_library_item_by_source_canvas(
        &self,
        session_id: &str,
        canvas_id: &str,
    ) -> Result<Option<LibraryItemSummary>, LibraryError> {
        let row = sqlx::query(&format!(
            "{ITEM_SUMMARY_SELECT} \
             WHERE i.source_session_id = ? AND i.source_canvas_id = ? \
             ORDER BY i.updated_at DESC LIMIT 1"
        ))
        .bind(session_id)
        .bind(canvas_id)
        .fetch_optional(&self.read_pool)
        .await
        .map_err(db_err)?;
        Ok(row.as_ref().map(row_to_summary))
    }

    pub async fn create_library_item(
        &self,
        req: CreateLibraryItemRequest,
    ) -> Result<LibraryItemDetail, LibraryError> {
        let title = req.title.trim().to_string();
        if title.is_empty() {
            return Err(LibraryError::Invalid("title must not be empty".into()));
        }
        if !is_valid_kind(&req.kind) {
            return Err(LibraryError::Invalid(format!(
                "kind must be one of {}",
                LIBRARY_KINDS.join(", ")
            )));
        }
        validate_content_size(&req.content)?;
        if let Some(state) = &req.state_json
            && state.len() > MAX_LIBRARY_STATE_BYTES
        {
            return Err(LibraryError::Invalid(format!(
                "state_json exceeds {} bytes",
                MAX_LIBRARY_STATE_BYTES
            )));
        }

        let section_id = req
            .section_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(INBOX_SECTION_ID)
            .to_string();
        let author_kind = if req.author_kind == "agent" {
            "agent"
        } else {
            "user"
        };
        let tags = normalize_tags(&req.tags);
        let tags_json = serde_json::to_string(&tags).unwrap_or_else(|_| "[]".into());
        let excerpt = build_excerpt(&req.kind, &req.content);
        let now = now_secs();
        let id = new_id("lib");

        let mut tx = self.write_pool.begin().await.map_err(db_err)?;
        let sec_exists: Option<i64> =
            sqlx::query_scalar("SELECT 1 FROM library_sections WHERE id = ?")
                .bind(&section_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(db_err)?;
        if sec_exists.is_none() {
            return Err(LibraryError::NotFound(format!(
                "section `{section_id}` not found"
            )));
        }
        if let Some(parent_id) = req.parent_id.as_deref().filter(|s| !s.is_empty()) {
            validate_parent(&mut tx, None, &section_id, parent_id).await?;
        }

        sqlx::query(
            "INSERT INTO library_items \
             (id, section_id, parent_id, title, kind, excerpt, current_version, pinned, tags_json, \
              source_session_id, source_canvas_id, source_bot_id, updated_by, state_json, \
              sort_order, created_at, updated_at) \
             VALUES (?, ?, ?, ?, ?, ?, 1, ?, ?, ?, ?, ?, ?, ?, 0, ?, ?)",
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

        sync_fts(&mut tx, &id, &title, &tags, &req.content).await?;
        tx.commit().await.map_err(db_err)?;

        self.get_library_item(&id).await
    }

    pub async fn update_library_item(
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

        let author_kind = if req.author_kind == "agent" {
            "agent"
        } else {
            "user"
        };
        let now = now_secs();

        let mut tx = self.write_pool.begin().await.map_err(db_err)?;
        let cur_row = sqlx::query(
            "SELECT section_id, parent_id, title, kind, current_version, pinned, tags_json, \
                    updated_by, sort_order, updated_at \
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
        let kind: String = cur_row.get("kind");
        let cur_version: i64 = cur_row.get("current_version");
        let cur_pinned: bool = cur_row.get::<i64, _>("pinned") != 0;
        let cur_tags_json: String = cur_row.get("tags_json");
        let cur_updated_by: String = cur_row.get("updated_by");
        let cur_sort_order: i64 = cur_row.get("sort_order");
        let cur_updated_at: i64 = cur_row.get("updated_at");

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
                let exists: Option<i64> =
                    sqlx::query_scalar("SELECT 1 FROM library_sections WHERE id = ?")
                        .bind(s)
                        .fetch_optional(&mut *tx)
                        .await
                        .map_err(db_err)?;
                if exists.is_none() {
                    return Err(LibraryError::NotFound(format!("section `{s}` not found")));
                }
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
            None => cur_title,
        };
        let next_pinned = req.pinned.unwrap_or(cur_pinned);
        let next_tags = match req.tags {
            Some(t) => normalize_tags(&t),
            None => serde_json::from_str(&cur_tags_json).unwrap_or_default(),
        };
        let next_tags_json = serde_json::to_string(&next_tags).unwrap_or_else(|_| "[]".into());
        let next_sort_order = req.sort_order.unwrap_or(cur_sort_order);

        let cur_content: String = sqlx::query_scalar(
            "SELECT content FROM library_versions WHERE item_id = ? AND version = ?",
        )
        .bind(id)
        .bind(cur_version)
        .fetch_optional(&mut *tx)
        .await
        .map_err(db_err)?
        .unwrap_or_default();

        let (next_version, next_content, next_updated_by) = if has_content_change {
            let computed = if let Some(full) = req.content {
                full
            } else if let Some(patches) = req.patches {
                apply_patches_atomic(&cur_content, &patches)?
            } else {
                let mut buf = String::new();
                if let Some(pre) = req.prepend.as_deref().filter(|s| !s.is_empty()) {
                    buf.push_str(pre);
                    if !pre.ends_with('\n') && !cur_content.is_empty() {
                        buf.push('\n');
                    }
                }
                buf.push_str(&cur_content);
                if let Some(app) = req.append.as_deref().filter(|s| !s.is_empty()) {
                    if !buf.is_empty() && !buf.ends_with('\n') && !app.starts_with('\n') {
                        buf.push('\n');
                    }
                    buf.push_str(app);
                }
                buf
            };
            validate_content_size(&computed)?;

            // Coalesce consecutive manual user edits within USER_EDIT_COALESCE_WINDOW_SECS.
            let can_coalesce = !req.force_new_version
                && author_kind == "user"
                && cur_updated_by == "user"
                && (now - cur_updated_at).abs() <= USER_EDIT_COALESCE_WINDOW_SECS;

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
                (cur_version, computed, "user".to_string())
            } else {
                let ver = cur_version + 1;
                sqlx::query(
                    "INSERT INTO library_versions \
                     (item_id, version, content, summary, author_kind, session_id, created_at) \
                     VALUES (?, ?, ?, ?, ?, ?, ?)",
                )
                .bind(id)
                .bind(ver)
                .bind(&computed)
                .bind(req.summary.trim())
                .bind(author_kind)
                .bind(&req.session_id)
                .bind(now)
                .execute(&mut *tx)
                .await
                .map_err(db_err)?;
                (ver, computed, author_kind.to_string())
            }
        } else {
            (cur_version, cur_content, cur_updated_by)
        };

        let excerpt = build_excerpt(&kind, &next_content);
        sqlx::query(
            "UPDATE library_items \
             SET section_id = ?, parent_id = ?, title = ?, excerpt = ?, current_version = ?, \
                 pinned = ?, tags_json = ?, updated_by = ?, sort_order = ?, updated_at = ? \
             WHERE id = ?",
        )
        .bind(&next_section_id)
        .bind(&next_parent_id)
        .bind(&next_title)
        .bind(&excerpt)
        .bind(next_version)
        .bind(i64::from(next_pinned))
        .bind(&next_tags_json)
        .bind(&next_updated_by)
        .bind(next_sort_order)
        .bind(now)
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

        sync_fts(&mut tx, id, &next_title, &next_tags, &next_content).await?;
        tx.commit().await.map_err(db_err)?;

        self.get_library_item(id).await
    }

    pub async fn delete_library_item(&self, id: &str) -> Result<(), LibraryError> {
        let mut tx = self.write_pool.begin().await.map_err(db_err)?;
        sqlx::query("DELETE FROM library_items_fts WHERE item_id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        let res = sqlx::query("DELETE FROM library_items WHERE id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        tx.commit().await.map_err(db_err)?;
        if res.rows_affected() == 0 {
            return Err(LibraryError::NotFound(format!(
                "library item `{id}` not found"
            )));
        }
        Ok(())
    }

    pub async fn list_library_versions(
        &self,
        item_id: &str,
    ) -> Result<Vec<LibraryVersionMeta>, LibraryError> {
        let rows = sqlx::query(
            "SELECT item_id, version, summary, author_kind, session_id, \
                    length(CAST(content AS BLOB)) AS content_bytes, created_at \
             FROM library_versions WHERE item_id = ? ORDER BY version DESC",
        )
        .bind(item_id)
        .fetch_all(&self.read_pool)
        .await
        .map_err(db_err)?;

        Ok(rows
            .into_iter()
            .map(|r| LibraryVersionMeta {
                item_id: r.get("item_id"),
                version: r.get("version"),
                summary: r.get("summary"),
                author_kind: r.get("author_kind"),
                session_id: r.get("session_id"),
                content_bytes: r.get("content_bytes"),
                created_at: r.get("created_at"),
            })
            .collect())
    }

    pub async fn get_library_version(
        &self,
        item_id: &str,
        version: i64,
    ) -> Result<LibraryVersionDetail, LibraryError> {
        let row = sqlx::query(
            "SELECT item_id, version, content, summary, author_kind, session_id, \
                    length(CAST(content AS BLOB)) AS content_bytes, created_at \
             FROM library_versions WHERE item_id = ? AND version = ?",
        )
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
            meta: LibraryVersionMeta {
                item_id: row.get("item_id"),
                version: row.get("version"),
                summary: row.get("summary"),
                author_kind: row.get("author_kind"),
                session_id: row.get("session_id"),
                content_bytes: row.get("content_bytes"),
                created_at: row.get("created_at"),
            },
            content: row.get("content"),
        })
    }

    /// Restores an older version by appending a new latest version with that version's content.
    pub async fn restore_library_version(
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

    /// Persists JSON micro-app state (`window.oort.saveState`) for a saved HTML artifact.
    pub async fn save_library_item_state(
        &self,
        item_id: &str,
        state_json: &str,
    ) -> Result<(), LibraryError> {
        if state_json.len() > MAX_LIBRARY_STATE_BYTES {
            return Err(LibraryError::Invalid(format!(
                "state exceeds {} bytes",
                MAX_LIBRARY_STATE_BYTES
            )));
        }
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

    /// Searches library items via FTS5 trigram (falling back to `LIKE` for queries < 3 chars).
    pub async fn search_library_items(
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
            return Ok(page
                .items
                .into_iter()
                .map(|item| {
                    let snippet = item.excerpt.clone();
                    LibrarySearchHit { item, snippet }
                })
                .collect());
        }

        let char_len = q.chars().count();
        if char_len >= 3 {
            let fts_query = format!("\"{}\"", q.replace('"', "\"\""));
            let mut qb: QueryBuilder<Sqlite> = QueryBuilder::new(
                "SELECT i.id, i.section_id, s.notebook_id, n.name AS notebook_name, \
                        s.name AS section_name, i.parent_id, i.title, i.kind, i.excerpt, \
                        i.current_version, i.pinned, i.tags_json, i.source_session_id, \
                        i.source_canvas_id, i.source_bot_id, i.updated_by, i.sort_order, \
                        i.created_at, i.updated_at, \
                        snippet(library_items_fts, 3, '', '', '…', 24) AS match_snippet \
                 FROM library_items_fts f \
                 JOIN library_items i ON i.id = f.item_id \
                 JOIN library_sections s ON s.id = i.section_id \
                 JOIN library_notebooks n ON n.id = s.notebook_id \
                 WHERE library_items_fts MATCH ",
            );
            qb.push_bind(fts_query);
            if let Some(k) = kind.filter(|s| !s.is_empty()) {
                qb.push(" AND i.kind = ").push_bind(k);
            }
            if let Some(nb) = notebook_id.filter(|s| !s.is_empty()) {
                qb.push(" AND s.notebook_id = ").push_bind(nb);
            }
            if let Some(sec) = section_id.filter(|s| !s.is_empty()) {
                qb.push(" AND i.section_id = ").push_bind(sec);
            }
            qb.push(" ORDER BY bm25(library_items_fts, 4.0, 2.0, 1.0), i.updated_at DESC LIMIT ")
                .push_bind(limit);

            let rows = qb
                .build()
                .fetch_all(&self.read_pool)
                .await
                .map_err(db_err)?;

            return Ok(rows
                .iter()
                .map(|r| {
                    let item = row_to_summary(r);
                    let sn: String = r.get("match_snippet");
                    let snippet = if sn.trim().is_empty() {
                        item.excerpt.clone()
                    } else {
                        sn
                    };
                    LibrarySearchHit { item, snippet }
                })
                .collect());
        }

        // Short queries (< 3 chars) fall back to case-insensitive LIKE on title/tags/excerpt.
        let pattern = format!("%{}%", q.to_lowercase());
        let mut qb: QueryBuilder<Sqlite> = QueryBuilder::new(ITEM_SUMMARY_SELECT);
        qb.push(" WHERE (lower(i.title) LIKE ")
            .push_bind(pattern.clone())
            .push(" OR lower(i.tags_json) LIKE ")
            .push_bind(pattern.clone())
            .push(" OR lower(i.excerpt) LIKE ")
            .push_bind(pattern)
            .push(")");
        if let Some(k) = kind.filter(|s| !s.is_empty()) {
            qb.push(" AND i.kind = ").push_bind(k);
        }
        if let Some(nb) = notebook_id.filter(|s| !s.is_empty()) {
            qb.push(" AND s.notebook_id = ").push_bind(nb);
        }
        if let Some(sec) = section_id.filter(|s| !s.is_empty()) {
            qb.push(" AND i.section_id = ").push_bind(sec);
        }
        qb.push(" ORDER BY i.pinned DESC, i.updated_at DESC LIMIT ")
            .push_bind(limit);

        let rows = qb
            .build()
            .fetch_all(&self.read_pool)
            .await
            .map_err(db_err)?;

        Ok(rows
            .iter()
            .map(|r| {
                let item = row_to_summary(r);
                let snippet = item.excerpt.clone();
                LibrarySearchHit { item, snippet }
            })
            .collect())
    }
}
