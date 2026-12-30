//! First-class Projects and their named multi-root workspaces (#62).

use async_trait::async_trait;
use chrono::{SecondsFormat, Utc};
use oort_agent::StoreError;
use serde::{Deserialize, Serialize};

use crate::{SqliteSessionStore, backend, classify, found};

/// Default instruction filenames discovered per root in priority order (#207).
pub const DEFAULT_INSTRUCTION_FILES: [&str; 3] = ["AGENTS.md", "AGENTS.override.md", "CLAUDE.md"];

pub fn default_instruction_files() -> Vec<String> {
    DEFAULT_INSTRUCTION_FILES
        .iter()
        .map(|s| (*s).to_string())
        .collect()
}

fn default_true() -> bool {
    true
}

/// Normalizes a project's configured instruction filenames (trimmed, non-empty, deduplicated,
/// single path segment only).
pub fn clean_instruction_files(files: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    for raw in files {
        let name = raw.trim();
        if name.is_empty()
            || name == "."
            || name == ".."
            || name.contains('/')
            || name.contains('\\')
        {
            continue;
        }
        if !out.iter().any(|existing| existing == name) {
            out.push(name.to_string());
        }
    }
    out
}

/// One named workspace root attached to a [`Project`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow)]
pub struct ProjectRoot {
    pub id: String,
    pub project_id: String,
    /// Short stable name (e.g. `backend`, `web`, `ref-lib`).
    pub alias: String,
    /// Canonical absolute directory path (remote when `ssh_host_id` or `remote_node_id` is set).
    pub path: String,
    pub is_primary: bool,
    pub read_only: bool,
    pub sort_order: i64,
    /// Optional SSH host target (`None` = local root, `Some` = remote SSH root, #100).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_host_id: Option<String>,
    /// Reverse-connected node the root lives on, never together with `ssh_host_id` (#322).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_node_id: Option<String>,
    /// Optional per-root override for instruction file discovery (`None` inherits
    /// `!read_only || project.load_from_read_only_roots`, #207).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions_enabled: Option<bool>,
}

impl ProjectRoot {
    /// Whether `path` is one of another machine.
    pub fn is_remote(&self) -> bool {
        self.ssh_host_id.is_some() || self.remote_node_id.is_some()
    }

    /// Whether instruction files in this root should be loaded given the project setting.
    pub fn effective_instructions_enabled(&self, load_from_read_only_roots: bool) -> bool {
        self.instructions_enabled
            .unwrap_or(!self.read_only || load_from_read_only_roots)
    }
}

/// First-class Project tying together named workspace roots, defaults, and instructions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow)]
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
    /// Auto-discover `AGENTS.md` / `CLAUDE.md` files from roots (#207).
    #[serde(default = "default_true")]
    pub auto_load_instructions: bool,
    /// Ordered filenames to check at each root and nested directory (#207).
    #[serde(default = "default_instruction_files")]
    #[sqlx(json)]
    pub instruction_files: Vec<String>,
    /// Whether read-only roots are included by default during instruction discovery (#207).
    #[serde(default)]
    pub load_from_read_only_roots: bool,
    /// User-defined display position (ascending); new projects get the smallest value (#197).
    #[serde(default)]
    pub sort_order: i64,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default)]
    #[sqlx(skip)]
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
    pub remote_node_id: Option<String>,
    pub instructions_enabled: Option<bool>,
}

#[derive(Debug, Clone, Default)]
pub struct UpdateProjectRoot {
    pub alias: Option<String>,
    pub path: Option<String>,
    pub is_primary: Option<bool>,
    pub read_only: Option<bool>,
    pub sort_order: Option<i64>,
    pub ssh_host_id: Option<Option<String>>,
    pub remote_node_id: Option<Option<String>>,
    pub instructions_enabled: Option<Option<bool>>,
}

#[derive(Debug, Clone, Default)]
pub struct NewProject {
    pub name: String,
    pub description: Option<String>,
    pub default_preset_id: Option<String>,
    pub default_provider_id: Option<String>,
    pub default_model: Option<String>,
    pub instructions: Option<String>,
    pub auto_load_instructions: Option<bool>,
    pub instruction_files: Option<Vec<String>>,
    pub load_from_read_only_roots: Option<bool>,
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
    pub auto_load_instructions: Option<bool>,
    pub instruction_files: Option<Vec<String>>,
    pub load_from_read_only_roots: Option<bool>,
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
    /// Persists a user-defined project order: listed ids first (in order), then any omitted
    /// projects in their current relative order. Unknown ids are ignored.
    async fn reorder_projects(&self, project_ids: &[String]) -> Result<Vec<Project>, StoreError>;
}

fn now_rfc3339() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Micros, true)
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
        let mut projects = sqlx::query_as::<_, Project>(
            "SELECT * FROM projects ORDER BY sort_order ASC, updated_at DESC, name ASC",
        )
        .fetch_all(&self.read_pool)
        .await
        .map_err(backend)?;
        let roots = sqlx::query_as::<_, ProjectRoot>(
            "SELECT * FROM project_roots ORDER BY project_id ASC, sort_order ASC, alias ASC",
        )
        .fetch_all(&self.read_pool)
        .await
        .map_err(backend)?;
        let mut by_project: std::collections::HashMap<String, Vec<ProjectRoot>> =
            std::collections::HashMap::new();
        for root in roots {
            by_project
                .entry(root.project_id.clone())
                .or_default()
                .push(root);
        }
        for p in &mut projects {
            p.roots = by_project.remove(&p.id).unwrap_or_default();
        }
        Ok(projects)
    }

    async fn get_project(&self, id: &str) -> Result<Project, StoreError> {
        let mut project = sqlx::query_as::<_, Project>("SELECT * FROM projects WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.read_pool)
            .await
            .map_err(backend)?
            .ok_or_else(|| StoreError::NotFound(id.to_string()))?;
        project.roots = sqlx::query_as::<_, ProjectRoot>(
            "SELECT * FROM project_roots WHERE project_id = ? ORDER BY sort_order ASC, alias ASC",
        )
        .bind(id)
        .fetch_all(&self.read_pool)
        .await
        .map_err(backend)?;
        Ok(project)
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
        let auto_load_instructions = input.auto_load_instructions.unwrap_or(true);
        let instruction_files = input
            .instruction_files
            .map(clean_instruction_files)
            .unwrap_or_else(default_instruction_files);
        let instruction_files_json = serde_json::to_string(&instruction_files)
            .map_err(|e| StoreError::Backend(e.to_string()))?;
        let load_from_read_only_roots = input.load_from_read_only_roots.unwrap_or(false);

        let mut tx = self
            .write_pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(backend)?;
        // New projects appear at the top, matching the previous "most recent first" ordering.
        let sort_order: i64 =
            sqlx::query_scalar("SELECT COALESCE(MIN(sort_order), 1) - 1 FROM projects")
                .fetch_one(&mut *tx)
                .await
                .map_err(backend)?;
        sqlx::query(
            "INSERT INTO projects (id, name, description, default_preset_id, default_provider_id, \
             default_model, instructions, auto_load_instructions, instruction_files, \
             load_from_read_only_roots, sort_order, created_at, updated_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(&name)
        .bind(&description)
        .bind(&default_preset_id)
        .bind(&default_provider_id)
        .bind(&default_model)
        .bind(&instructions)
        .bind(i64::from(auto_load_instructions))
        .bind(&instruction_files_json)
        .bind(i64::from(load_from_read_only_roots))
        .bind(sort_order)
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
                "INSERT INTO project_roots (id, project_id, alias, path, is_primary, read_only, \
                 sort_order, ssh_host_id, remote_node_id, instructions_enabled) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(&root_id)
            .bind(&id)
            .bind(&alias)
            .bind(&path)
            .bind(i64::from(is_primary))
            .bind(i64::from(r.read_only))
            .bind(sort_order)
            .bind(&r.ssh_host_id)
            .bind(&r.remote_node_id)
            .bind(r.instructions_enabled.map(i64::from))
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
                remote_node_id: r.remote_node_id,
                instructions_enabled: r.instructions_enabled,
            });
        }
        tx.commit().await.map_err(backend)?;
        Ok(Project {
            id,
            name,
            description,
            default_preset_id,
            default_provider_id,
            default_model,
            instructions,
            auto_load_instructions,
            instruction_files,
            load_from_read_only_roots,
            sort_order,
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
        let auto_load_instructions = patch
            .auto_load_instructions
            .unwrap_or(cur.auto_load_instructions);
        let instruction_files = patch
            .instruction_files
            .map(clean_instruction_files)
            .unwrap_or(cur.instruction_files);
        let instruction_files_json = serde_json::to_string(&instruction_files)
            .map_err(|e| StoreError::Backend(e.to_string()))?;
        let load_from_read_only_roots = patch
            .load_from_read_only_roots
            .unwrap_or(cur.load_from_read_only_roots);
        let now = now_rfc3339();
        sqlx::query(
            "UPDATE projects SET name = ?, description = ?, default_preset_id = ?, \
             default_provider_id = ?, default_model = ?, instructions = ?, \
             auto_load_instructions = ?, instruction_files = ?, load_from_read_only_roots = ?, \
             updated_at = ? WHERE id = ?",
        )
        .bind(&name)
        .bind(&description)
        .bind(&default_preset_id)
        .bind(&default_provider_id)
        .bind(&default_model)
        .bind(&instructions)
        .bind(i64::from(auto_load_instructions))
        .bind(&instruction_files_json)
        .bind(i64::from(load_from_read_only_roots))
        .bind(&now)
        .bind(id)
        .execute(&self.write_pool)
        .await
        .map_err(classify)?;
        self.get_project(id).await
    }

    async fn delete_project(&self, id: &str) -> Result<(), StoreError> {
        let done = sqlx::query("DELETE FROM projects WHERE id = ?")
            .bind(id)
            .execute(&self.write_pool)
            .await
            .map_err(classify)?;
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

        let mut tx = self
            .write_pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(backend)?;
        if is_primary {
            sqlx::query("UPDATE project_roots SET is_primary = 0 WHERE project_id = ?")
                .bind(project_id)
                .execute(&mut *tx)
                .await
                .map_err(classify)?;
        }
        sqlx::query(
            "INSERT INTO project_roots (id, project_id, alias, path, is_primary, read_only, \
             sort_order, ssh_host_id, remote_node_id, instructions_enabled) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&root_id)
        .bind(project_id)
        .bind(&alias)
        .bind(&path)
        .bind(i64::from(is_primary))
        .bind(i64::from(input.read_only))
        .bind(sort_order)
        .bind(&input.ssh_host_id)
        .bind(&input.remote_node_id)
        .bind(input.instructions_enabled.map(i64::from))
        .execute(&mut *tx)
        .await
        .map_err(classify)?;
        sqlx::query("UPDATE projects SET updated_at = ? WHERE id = ?")
            .bind(&now)
            .bind(project_id)
            .execute(&mut *tx)
            .await
            .map_err(classify)?;
        tx.commit().await.map_err(backend)?;

        Ok(ProjectRoot {
            id: root_id,
            project_id: project_id.to_string(),
            alias,
            path,
            is_primary,
            read_only: input.read_only,
            sort_order,
            ssh_host_id: input.ssh_host_id,
            remote_node_id: input.remote_node_id,
            instructions_enabled: input.instructions_enabled,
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
        let remote_node_id = match patch.remote_node_id {
            Some(v) => v,
            None => cur.remote_node_id,
        };
        let instructions_enabled = match patch.instructions_enabled {
            Some(v) => v,
            None => cur.instructions_enabled,
        };
        let now = now_rfc3339();

        let mut tx = self
            .write_pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(backend)?;
        if is_primary {
            sqlx::query("UPDATE project_roots SET is_primary = 0 WHERE project_id = ?")
                .bind(project_id)
                .execute(&mut *tx)
                .await
                .map_err(classify)?;
        }
        sqlx::query(
            "UPDATE project_roots SET alias = ?, path = ?, is_primary = ?, read_only = ?, \
             sort_order = ?, ssh_host_id = ?, remote_node_id = ?, instructions_enabled = ? \
             WHERE id = ? AND project_id = ?",
        )
        .bind(&alias)
        .bind(&path)
        .bind(i64::from(is_primary))
        .bind(i64::from(read_only))
        .bind(sort_order)
        .bind(&ssh_host_id)
        .bind(&remote_node_id)
        .bind(instructions_enabled.map(i64::from))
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
        tx.commit().await.map_err(backend)?;

        Ok(ProjectRoot {
            id: root_id.to_string(),
            project_id: project_id.to_string(),
            alias,
            path,
            is_primary,
            read_only,
            sort_order,
            ssh_host_id,
            remote_node_id,
            instructions_enabled,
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

        let mut tx = self
            .write_pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(backend)?;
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
        tx.commit().await.map_err(backend)?;
        Ok(())
    }

    async fn reorder_project_roots(
        &self,
        project_id: &str,
        root_ids: &[String],
    ) -> Result<Vec<ProjectRoot>, StoreError> {
        let project = self.get_project(project_id).await?;
        let now = now_rfc3339();
        let mut tx = self
            .write_pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(backend)?;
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
        tx.commit().await.map_err(backend)?;
        Ok(self.get_project(project_id).await?.roots)
    }

    async fn reorder_projects(&self, project_ids: &[String]) -> Result<Vec<Project>, StoreError> {
        let mut tx = self
            .write_pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(backend)?;
        // Read the current order inside the write transaction so a concurrent create
        // cannot slip in between the read and the renumbering.
        let current: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM projects ORDER BY sort_order ASC, updated_at DESC, name ASC",
        )
        .fetch_all(&mut *tx)
        .await
        .map_err(backend)?;
        let known: std::collections::HashSet<&str> = current.iter().map(String::as_str).collect();
        let mut seen = std::collections::HashSet::new();
        let ordered = project_ids
            .iter()
            .map(String::as_str)
            .filter(|id| known.contains(id) && seen.insert(*id))
            .collect::<Vec<_>>();
        let rest = current
            .iter()
            .map(String::as_str)
            .filter(|id| !seen.contains(id));
        for (idx, pid) in ordered.into_iter().chain(rest).enumerate() {
            sqlx::query("UPDATE projects SET sort_order = ? WHERE id = ?")
                .bind(idx as i64)
                .bind(pid)
                .execute(&mut *tx)
                .await
                .map_err(classify)?;
        }
        tx.commit().await.map_err(backend)?;
        self.list_projects().await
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

    fn names(projects: &[Project]) -> Vec<&str> {
        projects.iter().map(|p| p.name.as_str()).collect()
    }

    async fn create_named(store: &SqliteSessionStore, name: &str) -> Project {
        store
            .create_project(NewProject {
                name: name.into(),
                ..Default::default()
            })
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn new_projects_are_listed_first() {
        let store = SqliteSessionStore::in_memory().await.unwrap();
        create_named(&store, "a").await;
        create_named(&store, "b").await;
        create_named(&store, "c").await;
        assert_eq!(
            names(&store.list_projects().await.unwrap()),
            ["c", "b", "a"]
        );
    }

    #[tokio::test]
    async fn reorder_projects_persists_and_appends_omitted() {
        let store = SqliteSessionStore::in_memory().await.unwrap();
        let a = create_named(&store, "a").await;
        let b = create_named(&store, "b").await;
        let c = create_named(&store, "c").await;
        let d = create_named(&store, "d").await;
        // Current order: d, c, b, a.

        let reordered = store
            .reorder_projects(&[a.id.clone(), c.id.clone()])
            .await
            .unwrap();
        // Listed ids first, then omitted ones in their previous relative order.
        assert_eq!(names(&reordered), ["a", "c", "d", "b"]);
        assert_eq!(
            reordered.iter().map(|p| p.sort_order).collect::<Vec<_>>(),
            [0, 1, 2, 3]
        );
        assert_eq!(
            names(&store.list_projects().await.unwrap()),
            ["a", "c", "d", "b"]
        );

        // Updating a project (bumping updated_at) must not move it.
        store
            .update_project(
                &b.id,
                UpdateProject {
                    description: Some(Some("touched".into())),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(
            names(&store.list_projects().await.unwrap()),
            ["a", "c", "d", "b"]
        );

        // Unknown and duplicate ids are ignored.
        let reordered = store
            .reorder_projects(&["missing".into(), b.id.clone(), d.id.clone(), b.id.clone()])
            .await
            .unwrap();
        assert_eq!(names(&reordered), ["b", "d", "a", "c"]);

        // A project created afterwards goes to the top.
        create_named(&store, "e").await;
        assert_eq!(
            names(&store.list_projects().await.unwrap()),
            ["e", "b", "d", "a", "c"]
        );
    }
}
