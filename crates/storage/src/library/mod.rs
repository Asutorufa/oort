//! Persistent Notes & Artifacts Library storage (#318).

pub mod items;
pub mod patch;
pub mod types;

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use sqlx::Row;

use crate::SqliteSessionStore;

pub use patch::{PatchError, apply_patches_atomic, build_excerpt};
pub use types::*;

/// Persistence trait for the Notes & Artifacts Library (#318).
#[async_trait]
pub trait LibraryStore: Send + Sync {
    async fn library_tree(&self) -> Result<LibraryTree, LibraryError>;
    async fn create_library_notebook(
        &self,
        req: CreateNotebookRequest,
    ) -> Result<LibraryNotebookNode, LibraryError>;
    async fn update_library_notebook(
        &self,
        id: &str,
        req: UpdateNotebookRequest,
    ) -> Result<LibraryNotebook, LibraryError>;
    async fn delete_library_notebook(&self, id: &str) -> Result<(), LibraryError>;
    async fn create_library_section(
        &self,
        req: CreateSectionRequest,
    ) -> Result<LibrarySection, LibraryError>;
    async fn update_library_section(
        &self,
        id: &str,
        req: UpdateSectionRequest,
    ) -> Result<LibrarySection, LibraryError>;
    async fn delete_library_section(&self, id: &str) -> Result<(), LibraryError>;
    async fn ensure_notebook_and_section(
        &self,
        notebook_name: Option<&str>,
        section_name: Option<&str>,
    ) -> Result<String, LibraryError>;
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
    async fn restore_library_version(
        &self,
        item_id: &str,
        version: i64,
    ) -> Result<LibraryItemDetail, LibraryError>;
    async fn save_library_item_state(
        &self,
        item_id: &str,
        state_json: &str,
    ) -> Result<(), LibraryError>;
    async fn search_library_items(
        &self,
        query: &str,
        kind: Option<&str>,
        notebook_id: Option<&str>,
        section_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<LibrarySearchHit>, LibraryError>;
    async fn upsert_session_canvas_index(
        &self,
        entry: UpsertSessionCanvasIndex,
    ) -> Result<(), LibraryError>;
    async fn list_recent_canvases(
        &self,
        limit: usize,
    ) -> Result<Vec<RecentCanvasEntry>, LibraryError>;
}

#[async_trait]
impl LibraryStore for SqliteSessionStore {
    async fn library_tree(&self) -> Result<LibraryTree, LibraryError> {
        Self::library_tree(self).await
    }
    async fn create_library_notebook(
        &self,
        req: CreateNotebookRequest,
    ) -> Result<LibraryNotebookNode, LibraryError> {
        Self::create_library_notebook(self, req).await
    }
    async fn update_library_notebook(
        &self,
        id: &str,
        req: UpdateNotebookRequest,
    ) -> Result<LibraryNotebook, LibraryError> {
        Self::update_library_notebook(self, id, req).await
    }
    async fn delete_library_notebook(&self, id: &str) -> Result<(), LibraryError> {
        Self::delete_library_notebook(self, id).await
    }
    async fn create_library_section(
        &self,
        req: CreateSectionRequest,
    ) -> Result<LibrarySection, LibraryError> {
        Self::create_library_section(self, req).await
    }
    async fn update_library_section(
        &self,
        id: &str,
        req: UpdateSectionRequest,
    ) -> Result<LibrarySection, LibraryError> {
        Self::update_library_section(self, id, req).await
    }
    async fn delete_library_section(&self, id: &str) -> Result<(), LibraryError> {
        Self::delete_library_section(self, id).await
    }
    async fn ensure_notebook_and_section(
        &self,
        notebook_name: Option<&str>,
        section_name: Option<&str>,
    ) -> Result<String, LibraryError> {
        Self::ensure_notebook_and_section(self, notebook_name, section_name).await
    }
    async fn list_library_items(
        &self,
        query: LibraryListQuery,
    ) -> Result<LibraryItemPage, LibraryError> {
        Self::list_library_items(self, query).await
    }
    async fn get_library_item(&self, id: &str) -> Result<LibraryItemDetail, LibraryError> {
        Self::get_library_item(self, id).await
    }
    async fn get_library_item_by_source_canvas(
        &self,
        session_id: &str,
        canvas_id: &str,
    ) -> Result<Option<LibraryItemSummary>, LibraryError> {
        Self::get_library_item_by_source_canvas(self, session_id, canvas_id).await
    }
    async fn create_library_item(
        &self,
        req: CreateLibraryItemRequest,
    ) -> Result<LibraryItemDetail, LibraryError> {
        Self::create_library_item(self, req).await
    }
    async fn update_library_item(
        &self,
        id: &str,
        req: UpdateLibraryItemRequest,
    ) -> Result<LibraryItemDetail, LibraryError> {
        Self::update_library_item(self, id, req).await
    }
    async fn delete_library_item(&self, id: &str) -> Result<(), LibraryError> {
        Self::delete_library_item(self, id).await
    }
    async fn list_library_versions(
        &self,
        item_id: &str,
    ) -> Result<Vec<LibraryVersionMeta>, LibraryError> {
        Self::list_library_versions(self, item_id).await
    }
    async fn get_library_version(
        &self,
        item_id: &str,
        version: i64,
    ) -> Result<LibraryVersionDetail, LibraryError> {
        Self::get_library_version(self, item_id, version).await
    }
    async fn restore_library_version(
        &self,
        item_id: &str,
        version: i64,
    ) -> Result<LibraryItemDetail, LibraryError> {
        Self::restore_library_version(self, item_id, version).await
    }
    async fn save_library_item_state(
        &self,
        item_id: &str,
        state_json: &str,
    ) -> Result<(), LibraryError> {
        Self::save_library_item_state(self, item_id, state_json).await
    }
    async fn search_library_items(
        &self,
        query: &str,
        kind: Option<&str>,
        notebook_id: Option<&str>,
        section_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<LibrarySearchHit>, LibraryError> {
        Self::search_library_items(self, query, kind, notebook_id, section_id, limit).await
    }
    async fn upsert_session_canvas_index(
        &self,
        entry: UpsertSessionCanvasIndex,
    ) -> Result<(), LibraryError> {
        Self::upsert_session_canvas_index(self, entry).await
    }
    async fn list_recent_canvases(
        &self,
        limit: usize,
    ) -> Result<Vec<RecentCanvasEntry>, LibraryError> {
        Self::list_recent_canvases(self, limit).await
    }
}

#[derive(Debug)]
pub enum LibraryError {
    Invalid(String),
    NotFound(String),
    Conflict(String),
    Patch(PatchError),
    Storage(String),
}

impl fmt::Display for LibraryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(m) | Self::NotFound(m) | Self::Conflict(m) => f.write_str(m),
            Self::Patch(e) => fmt::Display::fmt(e, f),
            Self::Storage(m) => write!(f, "library storage error: {m}"),
        }
    }
}

impl std::error::Error for LibraryError {}

impl From<PatchError> for LibraryError {
    fn from(e: PatchError) -> Self {
        Self::Patch(e)
    }
}

pub(crate) fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub(crate) fn new_id(prefix: &str) -> String {
    format!("{prefix}_{}", uuid::Uuid::now_v7().simple())
}

pub(crate) fn db_err(e: sqlx::Error) -> LibraryError {
    LibraryError::Storage(e.to_string())
}

impl SqliteSessionStore {
    /// Returns the full two-level `Notebook -> Section` tree with indexed item counts.
    pub async fn library_tree(&self) -> Result<LibraryTree, LibraryError> {
        let nb_rows = sqlx::query(
            "SELECT id, name, icon, color, project_id, is_inbox, sort_order, created_at, updated_at \
             FROM library_notebooks \
             ORDER BY is_inbox DESC, sort_order ASC, created_at ASC",
        )
        .fetch_all(&self.read_pool)
        .await
        .map_err(db_err)?;

        let sec_rows = sqlx::query(
            "SELECT id, notebook_id, name, color, is_default, sort_order, created_at, updated_at \
             FROM library_sections \
             ORDER BY is_default DESC, sort_order ASC, created_at ASC",
        )
        .fetch_all(&self.read_pool)
        .await
        .map_err(db_err)?;

        let count_rows = sqlx::query(
            "SELECT section_id, COUNT(*) AS cnt FROM library_items GROUP BY section_id",
        )
        .fetch_all(&self.read_pool)
        .await
        .map_err(db_err)?;

        let mut counts: HashMap<String, i64> = HashMap::with_capacity(count_rows.len());
        let mut total_items = 0i64;
        for row in count_rows {
            let sid: String = row.get("section_id");
            let cnt: i64 = row.get("cnt");
            total_items += cnt;
            counts.insert(sid, cnt);
        }

        let pinned_items: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM library_items WHERE pinned = 1")
                .fetch_one(&self.read_pool)
                .await
                .map_err(db_err)?;

        let recent_canvases_count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM session_canvas_index")
                .fetch_one(&self.read_pool)
                .await
                .map_err(db_err)?;

        let mut sections_by_nb: HashMap<String, Vec<LibrarySection>> = HashMap::new();
        for row in sec_rows {
            let id: String = row.get("id");
            let notebook_id: String = row.get("notebook_id");
            let item_count = *counts.get(&id).unwrap_or(&0);
            sections_by_nb
                .entry(notebook_id.clone())
                .or_default()
                .push(LibrarySection {
                    id,
                    notebook_id,
                    name: row.get("name"),
                    color: row.get("color"),
                    is_default: row.get::<i64, _>("is_default") != 0,
                    sort_order: row.get("sort_order"),
                    item_count,
                    created_at: row.get("created_at"),
                    updated_at: row.get("updated_at"),
                });
        }

        let mut notebooks = Vec::with_capacity(nb_rows.len());
        for row in nb_rows {
            let id: String = row.get("id");
            let sections = sections_by_nb.remove(&id).unwrap_or_default();
            let item_count: i64 = sections.iter().map(|s| s.item_count).sum();
            notebooks.push(LibraryNotebookNode {
                notebook: LibraryNotebook {
                    id,
                    name: row.get("name"),
                    icon: row.get("icon"),
                    color: row.get("color"),
                    project_id: row.get("project_id"),
                    is_inbox: row.get::<i64, _>("is_inbox") != 0,
                    sort_order: row.get("sort_order"),
                    created_at: row.get("created_at"),
                    updated_at: row.get("updated_at"),
                },
                item_count,
                sections,
            });
        }

        Ok(LibraryTree {
            notebooks,
            total_items,
            pinned_items,
            recent_canvases_count,
        })
    }

    /// Creates a new notebook together with a default `General` section.
    pub async fn create_library_notebook(
        &self,
        req: CreateNotebookRequest,
    ) -> Result<LibraryNotebookNode, LibraryError> {
        let name = req.name.trim().to_string();
        if name.is_empty() {
            return Err(LibraryError::Invalid(
                "notebook name must not be empty".into(),
            ));
        }
        let now = now_secs();
        let nb_id = new_id("nb");
        let sec_id = new_id("sec");
        let color = if req.color.trim().is_empty() {
            "#6366f1".to_string()
        } else {
            req.color.trim().to_string()
        };
        let icon = req.icon.trim().to_string();

        let mut tx = self.write_pool.begin().await.map_err(db_err)?;
        let next_order: i64 =
            sqlx::query_scalar("SELECT COALESCE(MAX(sort_order), 0) + 1 FROM library_notebooks")
                .fetch_one(&mut *tx)
                .await
                .map_err(db_err)?;

        sqlx::query(
            "INSERT INTO library_notebooks \
             (id, name, icon, color, project_id, is_inbox, sort_order, created_at, updated_at) \
             VALUES (?, ?, ?, ?, ?, 0, ?, ?, ?)",
        )
        .bind(&nb_id)
        .bind(&name)
        .bind(&icon)
        .bind(&color)
        .bind(&req.project_id)
        .bind(next_order)
        .bind(now)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;

        sqlx::query(
            "INSERT INTO library_sections \
             (id, notebook_id, name, color, is_default, sort_order, created_at, updated_at) \
             VALUES (?, ?, 'General', ?, 1, 0, ?, ?)",
        )
        .bind(&sec_id)
        .bind(&nb_id)
        .bind(&color)
        .bind(now)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;

        tx.commit().await.map_err(db_err)?;

        Ok(LibraryNotebookNode {
            notebook: LibraryNotebook {
                id: nb_id.clone(),
                name,
                icon,
                color: color.clone(),
                project_id: req.project_id,
                is_inbox: false,
                sort_order: next_order,
                created_at: now,
                updated_at: now,
            },
            item_count: 0,
            sections: vec![LibrarySection {
                id: sec_id,
                notebook_id: nb_id,
                name: "General".into(),
                color,
                is_default: true,
                sort_order: 0,
                item_count: 0,
                created_at: now,
                updated_at: now,
            }],
        })
    }

    pub async fn update_library_notebook(
        &self,
        id: &str,
        req: UpdateNotebookRequest,
    ) -> Result<LibraryNotebook, LibraryError> {
        let row = sqlx::query(
            "SELECT id, name, icon, color, project_id, is_inbox, sort_order, created_at, updated_at \
             FROM library_notebooks WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(&self.read_pool)
        .await
        .map_err(db_err)?
        .ok_or_else(|| LibraryError::NotFound(format!("notebook `{id}` not found")))?;

        let mut nb = LibraryNotebook {
            id: row.get("id"),
            name: row.get("name"),
            icon: row.get("icon"),
            color: row.get("color"),
            project_id: row.get("project_id"),
            is_inbox: row.get::<i64, _>("is_inbox") != 0,
            sort_order: row.get("sort_order"),
            created_at: row.get("created_at"),
            updated_at: now_secs(),
        };

        if let Some(name) = req.name {
            let trimmed = name.trim();
            if trimmed.is_empty() {
                return Err(LibraryError::Invalid(
                    "notebook name must not be empty".into(),
                ));
            }
            nb.name = trimmed.to_string();
        }
        if let Some(icon) = req.icon {
            nb.icon = icon.trim().to_string();
        }
        if let Some(color) = req.color {
            nb.color = color.trim().to_string();
        }
        if let Some(project_id) = req.project_id {
            nb.project_id = project_id;
        }
        if let Some(sort_order) = req.sort_order {
            nb.sort_order = sort_order;
        }

        sqlx::query(
            "UPDATE library_notebooks \
             SET name = ?, icon = ?, color = ?, project_id = ?, sort_order = ?, updated_at = ? \
             WHERE id = ?",
        )
        .bind(&nb.name)
        .bind(&nb.icon)
        .bind(&nb.color)
        .bind(&nb.project_id)
        .bind(nb.sort_order)
        .bind(nb.updated_at)
        .bind(id)
        .execute(&self.write_pool)
        .await
        .map_err(db_err)?;

        Ok(nb)
    }

    /// Deletes a notebook and moves any orphaned items to Inbox (or cascades when empty).
    pub async fn delete_library_notebook(&self, id: &str) -> Result<(), LibraryError> {
        if id == INBOX_NOTEBOOK_ID {
            return Err(LibraryError::Invalid(
                "the default Inbox notebook cannot be deleted".into(),
            ));
        }
        let mut tx = self.write_pool.begin().await.map_err(db_err)?;
        // Remove FTS rows for items in this notebook before cascade delete.
        sqlx::query(
            "DELETE FROM library_items_fts WHERE item_id IN (\
                SELECT i.id FROM library_items i \
                JOIN library_sections s ON s.id = i.section_id \
                WHERE s.notebook_id = ?\
            )",
        )
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;

        let res = sqlx::query("DELETE FROM library_notebooks WHERE id = ? AND is_inbox = 0")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        tx.commit().await.map_err(db_err)?;
        if res.rows_affected() == 0 {
            return Err(LibraryError::NotFound(format!("notebook `{id}` not found")));
        }
        Ok(())
    }

    pub async fn create_library_section(
        &self,
        req: CreateSectionRequest,
    ) -> Result<LibrarySection, LibraryError> {
        let name = req.name.trim().to_string();
        if name.is_empty() {
            return Err(LibraryError::Invalid(
                "section name must not be empty".into(),
            ));
        }
        let exists: Option<i64> =
            sqlx::query_scalar("SELECT 1 FROM library_notebooks WHERE id = ?")
                .bind(&req.notebook_id)
                .fetch_optional(&self.read_pool)
                .await
                .map_err(db_err)?;
        if exists.is_none() {
            return Err(LibraryError::NotFound(format!(
                "notebook `{}` not found",
                req.notebook_id
            )));
        }

        let now = now_secs();
        let id = new_id("sec");
        let color = req.color.trim().to_string();
        let mut tx = self.write_pool.begin().await.map_err(db_err)?;
        let next_order: i64 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(sort_order), 0) + 1 FROM library_sections WHERE notebook_id = ?",
        )
        .bind(&req.notebook_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(db_err)?;

        sqlx::query(
            "INSERT INTO library_sections \
             (id, notebook_id, name, color, is_default, sort_order, created_at, updated_at) \
             VALUES (?, ?, ?, ?, 0, ?, ?, ?)",
        )
        .bind(&id)
        .bind(&req.notebook_id)
        .bind(&name)
        .bind(&color)
        .bind(next_order)
        .bind(now)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;
        tx.commit().await.map_err(db_err)?;

        Ok(LibrarySection {
            id,
            notebook_id: req.notebook_id,
            name,
            color,
            is_default: false,
            sort_order: next_order,
            item_count: 0,
            created_at: now,
            updated_at: now,
        })
    }

    pub async fn update_library_section(
        &self,
        id: &str,
        req: UpdateSectionRequest,
    ) -> Result<LibrarySection, LibraryError> {
        let row = sqlx::query(
            "SELECT id, notebook_id, name, color, is_default, sort_order, created_at, updated_at \
             FROM library_sections WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(&self.read_pool)
        .await
        .map_err(db_err)?
        .ok_or_else(|| LibraryError::NotFound(format!("section `{id}` not found")))?;

        let mut sec = LibrarySection {
            id: row.get("id"),
            notebook_id: row.get("notebook_id"),
            name: row.get("name"),
            color: row.get("color"),
            is_default: row.get::<i64, _>("is_default") != 0,
            sort_order: row.get("sort_order"),
            item_count: 0,
            created_at: row.get("created_at"),
            updated_at: now_secs(),
        };

        if let Some(name) = req.name {
            let trimmed = name.trim();
            if trimmed.is_empty() {
                return Err(LibraryError::Invalid(
                    "section name must not be empty".into(),
                ));
            }
            sec.name = trimmed.to_string();
        }
        if let Some(color) = req.color {
            sec.color = color.trim().to_string();
        }
        if let Some(nb_id) = req.notebook_id {
            if sec.id == INBOX_SECTION_ID && nb_id != INBOX_NOTEBOOK_ID {
                return Err(LibraryError::Invalid(
                    "the default Inbox section cannot be moved".into(),
                ));
            }
            let exists: Option<i64> =
                sqlx::query_scalar("SELECT 1 FROM library_notebooks WHERE id = ?")
                    .bind(&nb_id)
                    .fetch_optional(&self.read_pool)
                    .await
                    .map_err(db_err)?;
            if exists.is_none() {
                return Err(LibraryError::NotFound(format!(
                    "notebook `{nb_id}` not found"
                )));
            }
            sec.notebook_id = nb_id;
        }
        if let Some(sort_order) = req.sort_order {
            sec.sort_order = sort_order;
        }

        sqlx::query(
            "UPDATE library_sections \
             SET notebook_id = ?, name = ?, color = ?, sort_order = ?, updated_at = ? \
             WHERE id = ?",
        )
        .bind(&sec.notebook_id)
        .bind(&sec.name)
        .bind(&sec.color)
        .bind(sec.sort_order)
        .bind(sec.updated_at)
        .bind(id)
        .execute(&self.write_pool)
        .await
        .map_err(db_err)?;

        sec.item_count =
            sqlx::query_scalar("SELECT COUNT(*) FROM library_items WHERE section_id = ?")
                .bind(id)
                .fetch_one(&self.read_pool)
                .await
                .map_err(db_err)?;

        Ok(sec)
    }

    pub async fn delete_library_section(&self, id: &str) -> Result<(), LibraryError> {
        if id == INBOX_SECTION_ID {
            return Err(LibraryError::Invalid(
                "the default Inbox section cannot be deleted".into(),
            ));
        }
        let mut tx = self.write_pool.begin().await.map_err(db_err)?;
        sqlx::query(
            "DELETE FROM library_items_fts WHERE item_id IN (\
                SELECT id FROM library_items WHERE section_id = ?\
            )",
        )
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;

        let res = sqlx::query("DELETE FROM library_sections WHERE id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        tx.commit().await.map_err(db_err)?;
        if res.rows_affected() == 0 {
            return Err(LibraryError::NotFound(format!("section `{id}` not found")));
        }
        Ok(())
    }

    /// Resolves (or creates) a notebook and section by case-insensitive name, returning the
    /// target `section_id`. Used by agent filing (`save_library_item`).
    pub async fn ensure_notebook_and_section(
        &self,
        notebook_name: Option<&str>,
        section_name: Option<&str>,
    ) -> Result<String, LibraryError> {
        let nb_name = notebook_name.map(str::trim).filter(|s| !s.is_empty());
        let sec_name = section_name.map(str::trim).filter(|s| !s.is_empty());
        if nb_name.is_none() && sec_name.is_none() {
            return Ok(INBOX_SECTION_ID.to_string());
        }

        let notebook_id = match nb_name {
            None => INBOX_NOTEBOOK_ID.to_string(),
            Some(name) => {
                let existing: Option<String> = sqlx::query_scalar(
                    "SELECT id FROM library_notebooks WHERE lower(name) = lower(?) LIMIT 1",
                )
                .bind(name)
                .fetch_optional(&self.read_pool)
                .await
                .map_err(db_err)?;
                if let Some(id) = existing {
                    id
                } else {
                    self.create_library_notebook(CreateNotebookRequest {
                        name: name.to_string(),
                        icon: String::new(),
                        color: "#6366f1".into(),
                        project_id: None,
                    })
                    .await?
                    .notebook
                    .id
                }
            }
        };

        match sec_name {
            None => {
                let default_sec: Option<String> = sqlx::query_scalar(
                    "SELECT id FROM library_sections \
                     WHERE notebook_id = ? \
                     ORDER BY is_default DESC, sort_order ASC, created_at ASC LIMIT 1",
                )
                .bind(&notebook_id)
                .fetch_optional(&self.read_pool)
                .await
                .map_err(db_err)?;
                if let Some(sid) = default_sec {
                    Ok(sid)
                } else {
                    Ok(self
                        .create_library_section(CreateSectionRequest {
                            notebook_id,
                            name: "General".into(),
                            color: String::new(),
                        })
                        .await?
                        .id)
                }
            }
            Some(name) => {
                let existing: Option<String> = sqlx::query_scalar(
                    "SELECT id FROM library_sections \
                     WHERE notebook_id = ? AND lower(name) = lower(?) LIMIT 1",
                )
                .bind(&notebook_id)
                .bind(name)
                .fetch_optional(&self.read_pool)
                .await
                .map_err(db_err)?;
                if let Some(id) = existing {
                    Ok(id)
                } else {
                    Ok(self
                        .create_library_section(CreateSectionRequest {
                            notebook_id,
                            name: name.to_string(),
                            color: String::new(),
                        })
                        .await?
                        .id)
                }
            }
        }
    }

    /// Upserts a lightweight index entry when `render_canvas` commits so Recent Canvases is O(1).
    pub async fn upsert_session_canvas_index(
        &self,
        entry: UpsertSessionCanvasIndex,
    ) -> Result<(), LibraryError> {
        if !is_valid_kind(&entry.kind) {
            return Err(LibraryError::Invalid(format!(
                "invalid canvas kind `{}`",
                entry.kind
            )));
        }
        let now = now_secs();
        sqlx::query(
            "INSERT INTO session_canvas_index \
             (session_id, canvas_id, title, kind, latest_version, bot_id, updated_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT(session_id, canvas_id) DO UPDATE SET \
               title = excluded.title, \
               kind = excluded.kind, \
               latest_version = MAX(session_canvas_index.latest_version, excluded.latest_version), \
               bot_id = COALESCE(excluded.bot_id, session_canvas_index.bot_id), \
               updated_at = excluded.updated_at",
        )
        .bind(&entry.session_id)
        .bind(&entry.canvas_id)
        .bind(&entry.title)
        .bind(&entry.kind)
        .bind(entry.latest_version.max(1))
        .bind(&entry.bot_id)
        .bind(now)
        .execute(&self.write_pool)
        .await
        .map_err(db_err)?;
        Ok(())
    }

    /// Lists recent canvases across all non-deleted sessions with saved-in-library status.
    pub async fn list_recent_canvases(
        &self,
        limit: usize,
    ) -> Result<Vec<RecentCanvasEntry>, LibraryError> {
        let limit = limit.clamp(1, 100) as i64;
        let rows = sqlx::query(
            "SELECT c.session_id, COALESCE(s.title, '') AS session_title, \
                    c.canvas_id, c.title, c.kind, c.latest_version, c.bot_id, c.updated_at, \
                    li.id AS library_item_id, li.current_version AS library_item_version \
             FROM session_canvas_index c \
             JOIN sessions s ON s.id = c.session_id \
             LEFT JOIN library_items li \
               ON li.source_session_id = c.session_id AND li.source_canvas_id = c.canvas_id \
             ORDER BY c.updated_at DESC \
             LIMIT ?",
        )
        .bind(limit)
        .fetch_all(&self.read_pool)
        .await
        .map_err(db_err)?;

        Ok(rows
            .into_iter()
            .map(|r| RecentCanvasEntry {
                session_id: r.get("session_id"),
                session_title: r.get("session_title"),
                canvas_id: r.get("canvas_id"),
                title: r.get("title"),
                kind: r.get("kind"),
                latest_version: r.get("latest_version"),
                bot_id: r.get("bot_id"),
                updated_at: r.get("updated_at"),
                library_item_id: r.get("library_item_id"),
                library_item_version: r.get("library_item_version"),
            })
            .collect())
    }
}
