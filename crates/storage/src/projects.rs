//! First-class Projects and their named multi-root workspaces (#62).

use async_trait::async_trait;
use chrono::{SecondsFormat, Utc};
use oort_agent::StoreError;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use sqlx::sqlite::SqliteRow;

use crate::{SqliteSessionStore, backend, classify, found};

/// One named workspace root attached to a [`Project`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectRoot {
    pub id: String,
    pub project_id: String,
    /// Short stable name (e.g. `backend`, `web`, `ref-lib`).
    pub alias: String,
    /// Canonical absolute directory path (local or remote when `ssh_host_id` is set).
    pub path: String,
    pub is_primary: bool,
    pub read_only: bool,
    pub sort_order: i64,
    /// Optional SSH host target (`None` = local root, `Some` = remote SSH root, #100).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_host_id: Option<String>,
}

/// First-class Project tying together named workspace roots, defaults, and instructions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_preset_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_provider_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default)]
    pub roots: Vec<ProjectRoot>,
}

#[derive(Debug, Clone, Default)]
pub struct NewProjectRoot {
    pub alias: String,
    pub path: String,
    pub is_primary: bool,
    pub read_only: bool,
    pub sort_order: Option<i64>,
    pub ssh_host_id: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct UpdateProjectRoot {
    pub alias: Option<String>,
    pub path: Option<String>,
    pub is_primary: Option<bool>,
    pub read_only: Option<bool>,
    pub sort_order: Option<i64>,
    pub ssh_host_id: Option<Option<String>>,
}

#[derive(Debug, Clone, Default)]
pub struct NewProject {
    pub name: String,
    pub description: Option<String>,
    pub default_preset_id: Option<String>,
    pub default_provider_id: Option<String>,
    pub default_model: Option<String>,
    pub instructions: Option<String>,
    pub roots: Vec<NewProjectRoot>,
}

#[derive(Debug, Clone, Default)]
pub struct UpdateProject {
    pub name: Option<String>,
    pub description: Option<Option<String>>,
    pub default_preset_id: Option<Option<String>>,
    pub default_provider_id: Option<Option<String>>,
    pub default_model: Option<Option<String>>,
    pub instructions: Option<Option<String>>,
}

#[async_trait]
pub trait ProjectStore: Send + Sync {
    async fn list_projects(&self) -> Result<Vec<Project>, StoreError>;
    async fn get_project(&self, id: &str) -> Result<Project, StoreError>;
    async fn create_project(&self, input: NewProject) -> Result<Project, StoreError>;
    async fn update_project(&self, id: &str, patch: UpdateProject) -> Result<Project, StoreError>;
    async fn delete_project(&self, id: &str) -> Result<(), StoreError>;
    async fn add_project_root(
        &self,
        project_id: &str,
        input: NewProjectRoot,
    ) -> Result<ProjectRoot, StoreError>;
    async fn update_project_root(
        &self,
        project_id: &str,
        root_id: &str,
        patch: UpdateProjectRoot,
    ) -> Result<ProjectRoot, StoreError>;
    async fn delete_project_root(&self, project_id: &str, root_id: &str) -> Result<(), StoreError>;
    async fn reorder_project_roots(
        &self,
        project_id: &str,
        root_ids: &[String],
    ) -> Result<Vec<ProjectRoot>, StoreError>;
}

fn now_rfc3339() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Micros, true)
}

fn root_from_row(r: &SqliteRow) -> ProjectRoot {
    ProjectRoot {
        id: r.get("id"),
        project_id: r.get("project_id"),
        alias: r.get("alias"),
        path: r.get("path"),
        is_primary: r.get::<i64, _>("is_primary") != 0,
        read_only: r.get::<i64, _>("read_only") != 0,
        sort_order: r.get("sort_order"),
        ssh_host_id: r.get("ssh_host_id"),
    }
}

fn project_from_row(r: &SqliteRow, roots: Vec<ProjectRoot>) -> Project {
    Project {
        id: r.get("id"),
        name: r.get("name"),
        description: r.get("description"),
        default_preset_id: r.get("default_preset_id"),
        default_provider_id: r.get("default_provider_id"),
        default_model: r.get("default_model"),
        instructions: r.get("instructions"),
        created_at: r.get("created_at"),
        updated_at: r.get("updated_at"),
        roots,
    }
}

fn clean_opt(v: Option<String>) -> Option<String> {
    v.and_then(|s| {
        let t = s.trim();
        if t.is_empty() {
            None
        } else {
            Some(t.to_string())
        }
    })
}

fn clean_opt_keep_newlines(v: Option<String>) -> Option<String> {
    v.filter(|s| !s.trim().is_empty())
}

#[async_trait]
impl ProjectStore for SqliteSessionStore {
    async fn list_projects(&self) -> Result<Vec<Project>, StoreError> {
        let rows = sqlx::query("SELECT * FROM projects ORDER BY updated_at DESC, name ASC")
            .fetch_all(&self.read_pool)
            .await
            .map_err(backend)?;
        let root_rows = sqlx::query(
            "SELECT * FROM project_roots ORDER BY project_id ASC, sort_order ASC, alias ASC",
        )
        .fetch_all(&self.read_pool)
        .await
        .map_err(backend)?;
        let mut by_project: std::collections::HashMap<String, Vec<ProjectRoot>> =
            std::collections::HashMap::new();
        for rr in &root_rows {
            let root = root_from_row(rr);
            by_project
                .entry(root.project_id.clone())
                .or_default()
                .push(root);
        }
        Ok(rows
            .iter()
            .map(|r| {
                let id: String = r.get("id");
                let roots = by_project.remove(&id).unwrap_or_default();
                project_from_row(r, roots)
            })
            .collect())
    }

    async fn get_project(&self, id: &str) -> Result<Project, StoreError> {
        let row = sqlx::query("SELECT * FROM projects WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.read_pool)
            .await
            .map_err(backend)?
            .ok_or_else(|| StoreError::NotFound(id.to_string()))?;
        let root_rows = sqlx::query(
            "SELECT * FROM project_roots WHERE project_id = ? ORDER BY sort_order ASC, alias ASC",
        )
        .bind(id)
        .fetch_all(&self.read_pool)
        .await
        .map_err(backend)?;
        let roots = root_rows.iter().map(root_from_row).collect();
        Ok(project_from_row(&row, roots))
    }

    async fn create_project(&self, input: NewProject) -> Result<Project, StoreError> {
        let id = uuid::Uuid::now_v7().to_string();
        let now = now_rfc3339();
        let name = input.name.trim().to_string();
        let description = clean_opt(input.description);
        let default_preset_id = clean_opt(input.default_preset_id);
        let default_provider_id = clean_opt(input.default_provider_id);
        let default_model = clean_opt(input.default_model);
        let instructions = clean_opt_keep_newlines(input.instructions);

        let mut tx = self.begin_write("create_project").await?;
        sqlx::query(
            "INSERT INTO projects (id, name, description, default_preset_id, default_provider_id, \
             default_model, instructions, created_at, updated_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(&name)
        .bind(&description)
        .bind(&default_preset_id)
        .bind(&default_provider_id)
        .bind(&default_model)
        .bind(&instructions)
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await
        .map_err(classify)?;

        let has_explicit_primary = input.roots.iter().any(|r| r.is_primary);
        let mut roots = Vec::with_capacity(input.roots.len());
        let mut primary_assigned = false;
        for (idx, r) in input.roots.into_iter().enumerate() {
            let root_id = uuid::Uuid::now_v7().to_string();
            let is_primary = if has_explicit_primary {
                if r.is_primary && !primary_assigned {
                    primary_assigned = true;
                    true
                } else {
                    false
                }
            } else {
                idx == 0
            };
            let sort_order = r.sort_order.unwrap_or(idx as i64);
            let alias = r.alias.trim().to_string();
            let path = r.path.trim().to_string();
            sqlx::query(
                "INSERT INTO project_roots (id, project_id, alias, path, is_primary, read_only, sort_order, ssh_host_id) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(&root_id)
            .bind(&id)
            .bind(&alias)
            .bind(&path)
            .bind(i64::from(is_primary))
            .bind(i64::from(r.read_only))
            .bind(sort_order)
            .bind(&r.ssh_host_id)
            .execute(&mut *tx)
            .await
            .map_err(classify)?;
            roots.push(ProjectRoot {
                id: root_id,
                project_id: id.clone(),
                alias,
                path,
                is_primary,
                read_only: r.read_only,
                sort_order,
                ssh_host_id: r.ssh_host_id,
            });
        }
        tx.commit().await?;
        Ok(Project {
            id,
            name,
            description,
            default_preset_id,
            default_provider_id,
            default_model,
            instructions,
            created_at: now.clone(),
            updated_at: now,
            roots,
        })
    }

    async fn update_project(&self, id: &str, patch: UpdateProject) -> Result<Project, StoreError> {
        let cur = self.get_project(id).await?;
        let name = patch.name.map(|s| s.trim().to_string()).unwrap_or(cur.name);
        let description = match patch.description {
            Some(v) => clean_opt(v),
            None => cur.description,
        };
        let default_preset_id = match patch.default_preset_id {
            Some(v) => clean_opt(v),
            None => cur.default_preset_id,
        };
        let default_provider_id = match patch.default_provider_id {
            Some(v) => clean_opt(v),
            None => cur.default_provider_id,
        };
        let default_model = match patch.default_model {
            Some(v) => clean_opt(v),
            None => cur.default_model,
        };
        let instructions = match patch.instructions {
            Some(v) => clean_opt_keep_newlines(v),
            None => cur.instructions,
        };
        let now = now_rfc3339();
        self.run_write("update_project", || async {
            sqlx::query(
                "UPDATE projects SET name = ?, description = ?, default_preset_id = ?, \
             default_provider_id = ?, default_model = ?, instructions = ?, updated_at = ? \
             WHERE id = ?",
            )
            .bind(&name)
            .bind(&description)
            .bind(&default_preset_id)
            .bind(&default_provider_id)
            .bind(&default_model)
            .bind(&instructions)
            .bind(&now)
            .bind(id)
            .execute(&self.write_pool)
            .await
            .map_err(classify)
        })
        .await?;
        self.get_project(id).await
    }

    async fn delete_project(&self, id: &str) -> Result<(), StoreError> {
        let done = self
            .run_write("delete_project", || async {
                sqlx::query("DELETE FROM projects WHERE id = ?")
                    .bind(id)
                    .execute(&self.write_pool)
                    .await
                    .map_err(classify)
            })
            .await?;
        found(done.rows_affected(), id)
    }

    async fn add_project_root(
        &self,
        project_id: &str,
        input: NewProjectRoot,
    ) -> Result<ProjectRoot, StoreError> {
        let existing = self.get_project(project_id).await?;
        let root_id = uuid::Uuid::now_v7().to_string();
        let has_primary = existing.roots.iter().any(|r| r.is_primary);
        let is_primary = input.is_primary || !has_primary;
        let sort_order = input.sort_order.unwrap_or_else(|| {
            existing
                .roots
                .iter()
                .map(|r| r.sort_order + 1)
                .max()
                .unwrap_or(0)
        });
        let alias = input.alias.trim().to_string();
        let path = input.path.trim().to_string();
        let now = now_rfc3339();

        let mut tx = self.begin_write("add_project_root").await?;
        if is_primary {
            sqlx::query("UPDATE project_roots SET is_primary = 0 WHERE project_id = ?")
                .bind(project_id)
                .execute(&mut *tx)
                .await
                .map_err(classify)?;
        }
        sqlx::query(
            "INSERT INTO project_roots (id, project_id, alias, path, is_primary, read_only, sort_order, ssh_host_id) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&root_id)
        .bind(project_id)
        .bind(&alias)
        .bind(&path)
        .bind(i64::from(is_primary))
        .bind(i64::from(input.read_only))
        .bind(sort_order)
        .bind(&input.ssh_host_id)
        .execute(&mut *tx)
        .await
        .map_err(classify)?;
        sqlx::query("UPDATE projects SET updated_at = ? WHERE id = ?")
            .bind(&now)
            .bind(project_id)
            .execute(&mut *tx)
            .await
            .map_err(classify)?;
        tx.commit().await?;

        Ok(ProjectRoot {
            id: root_id,
            project_id: project_id.to_string(),
            alias,
            path,
            is_primary,
            read_only: input.read_only,
            sort_order,
            ssh_host_id: input.ssh_host_id,
        })
    }

    async fn update_project_root(
        &self,
        project_id: &str,
        root_id: &str,
        patch: UpdateProjectRoot,
    ) -> Result<ProjectRoot, StoreError> {
        let project = self.get_project(project_id).await?;
        let cur = project
            .roots
            .into_iter()
            .find(|r| r.id == root_id)
            .ok_or_else(|| StoreError::NotFound(root_id.to_string()))?;

        let alias = patch
            .alias
            .map(|s| s.trim().to_string())
            .unwrap_or(cur.alias);
        let path = patch.path.map(|s| s.trim().to_string()).unwrap_or(cur.path);
        let is_primary = patch.is_primary.unwrap_or(cur.is_primary);
        let read_only = patch.read_only.unwrap_or(cur.read_only);
        let sort_order = patch.sort_order.unwrap_or(cur.sort_order);
        let ssh_host_id = match patch.ssh_host_id {
            Some(v) => v,
            None => cur.ssh_host_id,
        };
        let now = now_rfc3339();

        let mut tx = self.begin_write("update_project_root").await?;
        if is_primary {
            sqlx::query("UPDATE project_roots SET is_primary = 0 WHERE project_id = ?")
                .bind(project_id)
                .execute(&mut *tx)
                .await
                .map_err(classify)?;
        }
        sqlx::query(
            "UPDATE project_roots SET alias = ?, path = ?, is_primary = ?, read_only = ?, \
             sort_order = ?, ssh_host_id = ? WHERE id = ? AND project_id = ?",
        )
        .bind(&alias)
        .bind(&path)
        .bind(i64::from(is_primary))
        .bind(i64::from(read_only))
        .bind(sort_order)
        .bind(&ssh_host_id)
        .bind(root_id)
        .bind(project_id)
        .execute(&mut *tx)
        .await
        .map_err(classify)?;
        sqlx::query("UPDATE projects SET updated_at = ? WHERE id = ?")
            .bind(&now)
            .bind(project_id)
            .execute(&mut *tx)
            .await
            .map_err(classify)?;
        tx.commit().await?;

        Ok(ProjectRoot {
            id: root_id.to_string(),
            project_id: project_id.to_string(),
            alias,
            path,
            is_primary,
            read_only,
            sort_order,
            ssh_host_id,
        })
    }

    async fn delete_project_root(&self, project_id: &str, root_id: &str) -> Result<(), StoreError> {
        let project = self.get_project(project_id).await?;
        let target = project
            .roots
            .iter()
            .find(|r| r.id == root_id)
            .ok_or_else(|| StoreError::NotFound(root_id.to_string()))?;
        let was_primary = target.is_primary;
        let next_primary = project
            .roots
            .iter()
            .find(|r| r.id != root_id)
            .map(|r| r.id.clone());
        let now = now_rfc3339();

        let mut tx = self.begin_write("delete_project_root").await?;
        let done = sqlx::query("DELETE FROM project_roots WHERE id = ? AND project_id = ?")
            .bind(root_id)
            .bind(project_id)
            .execute(&mut *tx)
            .await
            .map_err(classify)?;
        found(done.rows_affected(), root_id)?;
        if was_primary && let Some(next_id) = next_primary {
            sqlx::query("UPDATE project_roots SET is_primary = 1 WHERE id = ?")
                .bind(&next_id)
                .execute(&mut *tx)
                .await
                .map_err(classify)?;
        }
        sqlx::query("UPDATE projects SET updated_at = ? WHERE id = ?")
            .bind(&now)
            .bind(project_id)
            .execute(&mut *tx)
            .await
            .map_err(classify)?;
        tx.commit().await?;
        Ok(())
    }

    async fn reorder_project_roots(
        &self,
        project_id: &str,
        root_ids: &[String],
    ) -> Result<Vec<ProjectRoot>, StoreError> {
        let project = self.get_project(project_id).await?;
        let now = now_rfc3339();
        let mut tx = self.begin_write("reorder_project_roots").await?;
        for (idx, rid) in root_ids.iter().enumerate() {
            sqlx::query("UPDATE project_roots SET sort_order = ? WHERE id = ? AND project_id = ?")
                .bind(idx as i64)
                .bind(rid)
                .bind(project_id)
                .execute(&mut *tx)
                .await
                .map_err(classify)?;
        }
        let mut next = root_ids.len() as i64;
        for r in &project.roots {
            if !root_ids.contains(&r.id) {
                sqlx::query(
                    "UPDATE project_roots SET sort_order = ? WHERE id = ? AND project_id = ?",
                )
                .bind(next)
                .bind(&r.id)
                .bind(project_id)
                .execute(&mut *tx)
                .await
                .map_err(classify)?;
                next += 1;
            }
        }
        sqlx::query("UPDATE projects SET updated_at = ? WHERE id = ?")
            .bind(&now)
            .bind(project_id)
            .execute(&mut *tx)
            .await
            .map_err(classify)?;
        tx.commit().await?;
        Ok(self.get_project(project_id).await?.roots)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn project_crud_and_primary_root_invariants() {
        let store = SqliteSessionStore::in_memory().await.unwrap();
        let p = store
            .create_project(NewProject {
                name: "Oort Core".into(),
                description: Some("Main workspace".into()),
                instructions: Some("Never touch @ref".into()),
                roots: vec![
                    NewProjectRoot {
                        alias: "backend".into(),
                        path: "/repo/crates".into(),
                        is_primary: true,
                        read_only: false,
                        ..Default::default()
                    },
                    NewProjectRoot {
                        alias: "ref".into(),
                        path: "/repo/ref".into(),
                        is_primary: false,
                        read_only: true,
                        ..Default::default()
                    },
                ],
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(p.roots.len(), 2);
        assert!(p.roots[0].is_primary);
        assert!(!p.roots[1].is_primary);
        assert!(p.roots[1].read_only);

        let web = store
            .add_project_root(
                &p.id,
                NewProjectRoot {
                    alias: "web".into(),
                    path: "/repo/web".into(),
                    is_primary: true,
                    read_only: false,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert!(web.is_primary);
        let refreshed = store.get_project(&p.id).await.unwrap();
        assert_eq!(refreshed.roots.iter().filter(|r| r.is_primary).count(), 1);
        assert_eq!(
            refreshed.roots.iter().find(|r| r.is_primary).unwrap().alias,
            "web"
        );

        let reordered = store
            .reorder_project_roots(
                &p.id,
                &[web.id.clone(), p.roots[1].id.clone(), p.roots[0].id.clone()],
            )
            .await
            .unwrap();
        assert_eq!(
            reordered
                .iter()
                .map(|r| r.alias.as_str())
                .collect::<Vec<_>>(),
            vec!["web", "ref", "backend"]
        );

        store.delete_project_root(&p.id, &web.id).await.unwrap();
        let after_del = store.get_project(&p.id).await.unwrap();
        assert_eq!(after_del.roots.len(), 2);
        assert_eq!(after_del.roots.iter().filter(|r| r.is_primary).count(), 1);

        store.delete_project(&p.id).await.unwrap();
        assert!(store.list_projects().await.unwrap().is_empty());
    }
}
