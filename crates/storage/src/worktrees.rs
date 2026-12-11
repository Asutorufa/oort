//! Git worktrees of isolated sessions (#106). A row outlives its session: deleting the session
//! leaves the worktree as `orphaned` until it is cleaned up.

use async_trait::async_trait;
use chrono::{SecondsFormat, Utc};
use oort_agent::StoreError;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use sqlx::sqlite::SqliteRow;

use crate::{SqliteSessionStore, backend, classify, found};

/// `active` (in use), `merged` / `removed` (cleaned up) or `orphaned` (its session or directory
/// is gone).
pub const WORKTREE_STATUSES: &[&str] = &["active", "merged", "removed", "orphaned"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionWorktree {
    pub id: String,
    pub session_id: String,
    /// Alias of the isolated Project root (`""` for a standalone session).
    pub root_alias: String,
    pub project_id: Option<String>,
    pub source_repo_path: String,
    pub worktree_path: String,
    pub branch_name: String,
    pub base_ref: String,
    pub base_commit_sha: String,
    pub ssh_host_id: Option<String>,
    pub status: String,
    /// RFC 3339.
    pub created_at: String,
    pub cleaned_at: Option<String>,
}

impl SessionWorktree {
    pub fn binding(&self) -> oort_agent::WorktreeBinding {
        oort_agent::WorktreeBinding {
            id: self.id.clone(),
            root_alias: self.root_alias.clone(),
            source_path: self.source_repo_path.clone(),
            path: self.worktree_path.clone(),
            branch: self.branch_name.clone(),
            base_ref: self.base_ref.clone(),
            base_commit: self.base_commit_sha.clone(),
        }
    }
}

/// A worktree to record (always `active`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NewSessionWorktree {
    pub id: String,
    pub session_id: String,
    pub root_alias: String,
    pub project_id: Option<String>,
    pub source_repo_path: String,
    pub worktree_path: String,
    pub branch_name: String,
    pub base_ref: String,
    pub base_commit_sha: String,
    pub ssh_host_id: Option<String>,
}

#[async_trait]
pub trait WorktreeStore: Send + Sync {
    async fn create_worktree(&self, w: NewSessionWorktree) -> Result<SessionWorktree, StoreError>;
    async fn get_worktree(&self, id: &str) -> Result<SessionWorktree, StoreError>;
    /// Newest first.
    async fn list_worktrees(&self) -> Result<Vec<SessionWorktree>, StoreError>;
    /// Sets the status; `merged` / `removed` also stamp `cleaned_at` and detach every session
    /// from the worktree (they work in the source repository again).
    async fn set_worktree_status(&self, id: &str, status: &str) -> Result<(), StoreError>;
    /// Removes the record (only for worktrees that are no longer active).
    async fn delete_worktree(&self, id: &str) -> Result<(), StoreError>;
    /// The sessions that work in the worktree (its creator, forks and subagents).
    async fn worktree_sessions(&self, id: &str) -> Result<Vec<String>, StoreError>;
}

fn from_row(r: &SqliteRow) -> SessionWorktree {
    SessionWorktree {
        id: r.get("id"),
        session_id: r.get("session_id"),
        root_alias: r.get("root_alias"),
        project_id: r.get("project_id"),
        source_repo_path: r.get("source_repo_path"),
        worktree_path: r.get("worktree_path"),
        branch_name: r.get("branch_name"),
        base_ref: r.get("base_ref"),
        base_commit_sha: r.get("base_commit_sha"),
        ssh_host_id: r.get("ssh_host_id"),
        status: r.get("status"),
        created_at: r.get("created_at"),
        cleaned_at: r.get("cleaned_at"),
    }
}

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Micros, true)
}

#[async_trait]
impl WorktreeStore for SqliteSessionStore {
    async fn create_worktree(&self, w: NewSessionWorktree) -> Result<SessionWorktree, StoreError> {
        let row = self
            .run_write("create_worktree", || async {
                sqlx::query(
                    "INSERT INTO session_worktrees (id, session_id, root_alias, project_id, \
             source_repo_path, worktree_path, branch_name, base_ref, base_commit_sha, \
             ssh_host_id, status, created_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'active', ?) RETURNING *",
                )
                .bind(&w.id)
                .bind(&w.session_id)
                .bind(&w.root_alias)
                .bind(&w.project_id)
                .bind(&w.source_repo_path)
                .bind(&w.worktree_path)
                .bind(&w.branch_name)
                .bind(&w.base_ref)
                .bind(&w.base_commit_sha)
                .bind(&w.ssh_host_id)
                .bind(now())
                .fetch_one(&self.write_pool)
                .await
                .map_err(classify)
            })
            .await?;
        Ok(from_row(&row))
    }

    async fn get_worktree(&self, id: &str) -> Result<SessionWorktree, StoreError> {
        let row = sqlx::query("SELECT * FROM session_worktrees WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.read_pool)
            .await
            .map_err(backend)?
            .ok_or_else(|| StoreError::NotFound(id.to_string()))?;
        Ok(from_row(&row))
    }

    async fn list_worktrees(&self) -> Result<Vec<SessionWorktree>, StoreError> {
        let rows = sqlx::query("SELECT * FROM session_worktrees ORDER BY created_at DESC, id DESC")
            .fetch_all(&self.read_pool)
            .await
            .map_err(backend)?;
        Ok(rows.iter().map(from_row).collect())
    }

    async fn set_worktree_status(&self, id: &str, status: &str) -> Result<(), StoreError> {
        if !WORKTREE_STATUSES.contains(&status) {
            return Err(StoreError::Corrupt(format!(
                "unknown worktree status `{status}`"
            )));
        }
        let cleaned = matches!(status, "merged" | "removed");
        let mut tx = self.begin_write("set_worktree_status").await?;
        let done = sqlx::query(
            "UPDATE session_worktrees SET status = ?, \
             cleaned_at = CASE WHEN ? THEN ? ELSE cleaned_at END WHERE id = ?",
        )
        .bind(status)
        .bind(cleaned)
        .bind(now())
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(classify)?;
        found(done.rows_affected(), id)?;
        if cleaned {
            // `workspace_root` keeps the source repository (it is immutable), so a detached
            // session simply works there again.
            sqlx::query("UPDATE sessions SET worktree_id = NULL WHERE worktree_id = ?")
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(classify)?;
        }
        tx.commit().await?;
        Ok(())
    }

    async fn delete_worktree(&self, id: &str) -> Result<(), StoreError> {
        let done = self
            .run_write("delete_worktree", || async {
                sqlx::query("DELETE FROM session_worktrees WHERE id = ? AND status != 'active'")
                    .bind(id)
                    .execute(&self.write_pool)
                    .await
                    .map_err(classify)
            })
            .await?;
        found(done.rows_affected(), id)
    }

    async fn worktree_sessions(&self, id: &str) -> Result<Vec<String>, StoreError> {
        sqlx::query_scalar("SELECT id FROM sessions WHERE worktree_id = ? ORDER BY depth DESC, id")
            .bind(id)
            .fetch_all(&self.read_pool)
            .await
            .map_err(backend)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new(id: &str, session: &str) -> NewSessionWorktree {
        NewSessionWorktree {
            id: id.into(),
            session_id: session.into(),
            source_repo_path: "/repo".into(),
            worktree_path: format!("/wt/{id}"),
            branch_name: format!("oort/{id}"),
            base_ref: "main".into(),
            base_commit_sha: "abc".into(),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn lifecycle_and_listing() {
        let s = SqliteSessionStore::in_memory().await.unwrap();
        let a = s.create_worktree(new("a", "s1")).await.unwrap();
        assert_eq!(a.status, "active");
        assert!(a.cleaned_at.is_none());
        s.create_worktree(new("b", "s2")).await.unwrap();
        assert_eq!(s.list_worktrees().await.unwrap().len(), 2);
        // Paths are unique.
        let mut dup = new("c", "s3");
        dup.worktree_path = "/wt/a".into();
        assert!(s.create_worktree(dup).await.is_err());

        assert!(s.delete_worktree("a").await.is_err(), "active rows stay");
        s.set_worktree_status("a", "removed").await.unwrap();
        let a = s.get_worktree("a").await.unwrap();
        assert_eq!(a.status, "removed");
        assert!(a.cleaned_at.is_some());
        assert!(s.set_worktree_status("a", "bogus").await.is_err());
        assert!(s.worktree_sessions("a").await.unwrap().is_empty());
        s.delete_worktree("a").await.unwrap();
        assert!(matches!(
            s.get_worktree("a").await,
            Err(StoreError::NotFound(_))
        ));
    }
}
