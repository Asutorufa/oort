//! REST API for first-class Projects and their named multi-root workspaces (#62).

use std::sync::Arc;

use axum::Router;
use axum::extract::{Json, Path, State};
use axum::http::StatusCode;
use axum::routing::{get, patch, post};
use oort_storage::projects::{
    NewProject, NewProjectRoot, Project, ProjectRoot, UpdateProject, UpdateProjectRoot,
};
use oort_tools::{
    DiscoveryOptions, DiscoveryReport, InstructionRootSpec, discover_project_instructions,
};
use serde::{Deserialize, Serialize};

use crate::api::ApiError;
use crate::manager::{SessionManager, canonical_workspace};

type AppState = Arc<SessionManager>;
type ApiResult<T> = Result<Json<T>, ApiError>;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/projects", get(list_projects).post(create_project))
        .route("/projects/reorder", post(reorder_projects))
        .route(
            "/projects/{id}",
            get(get_project)
                .patch(update_project)
                .delete(delete_project),
        )
        .route("/projects/{id}/instructions", get(preview_instructions))
        .route("/projects/{id}/roots", post(add_root))
        .route("/projects/{id}/roots/reorder", post(reorder_roots))
        .route(
            "/projects/{id}/roots/{root_id}",
            patch(update_root).delete(delete_root),
        )
}

#[derive(Debug, Deserialize)]
pub struct CreateProjectRootInput {
    pub alias: String,
    pub path: String,
    #[serde(default)]
    pub is_primary: bool,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub sort_order: Option<i64>,
    #[serde(default)]
    pub ssh_host_id: Option<String>,
    #[serde(default)]
    pub instructions_enabled: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct CreateProjectInput {
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub default_preset_id: Option<String>,
    #[serde(default)]
    pub default_provider_id: Option<String>,
    #[serde(default)]
    pub default_model: Option<String>,
    #[serde(default)]
    pub instructions: Option<String>,
    #[serde(default)]
    pub auto_load_instructions: Option<bool>,
    #[serde(default)]
    pub instruction_files: Option<Vec<String>>,
    #[serde(default)]
    pub load_from_read_only_roots: Option<bool>,
    #[serde(default)]
    pub roots: Vec<CreateProjectRootInput>,
}

#[derive(Debug, Deserialize)]
pub struct PatchProjectInput {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "double_option")]
    pub description: Option<Option<String>>,
    #[serde(default, deserialize_with = "double_option")]
    pub default_preset_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "double_option")]
    pub default_provider_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "double_option")]
    pub default_model: Option<Option<String>>,
    #[serde(default, deserialize_with = "double_option")]
    pub instructions: Option<Option<String>>,
    #[serde(default)]
    pub auto_load_instructions: Option<bool>,
    #[serde(default)]
    pub instruction_files: Option<Vec<String>>,
    #[serde(default)]
    pub load_from_read_only_roots: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct PatchProjectRootInput {
    #[serde(default)]
    pub alias: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub is_primary: Option<bool>,
    #[serde(default)]
    pub read_only: Option<bool>,
    #[serde(default)]
    pub sort_order: Option<i64>,
    #[serde(default, deserialize_with = "double_option")]
    pub ssh_host_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "double_option")]
    pub instructions_enabled: Option<Option<bool>>,
}

#[derive(Debug, Deserialize)]
pub struct ReorderRootsInput {
    pub root_ids: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct ReorderProjectsInput {
    pub project_ids: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct RootsResponse {
    pub roots: Vec<ProjectRoot>,
}

/// Tells a missing field (`None`) from an explicit `null` (`Some(None)`).
pub(crate) fn double_option<'de, T, D>(de: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Deserialize::deserialize(de).map(Some)
}

fn validate_alias(raw: &str) -> Result<String, ApiError> {
    let alias = raw.trim();
    if alias.is_empty() {
        return Err(ApiError::BadRequest("root alias must not be empty".into()));
    }
    if alias.len() > 64 {
        return Err(ApiError::BadRequest(
            "root alias must be at most 64 characters".into(),
        ));
    }
    if !alias
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err(ApiError::BadRequest(format!(
            "root alias `{alias}` may only contain letters, digits, `-`, `_`, and `.`"
        )));
    }
    Ok(alias.to_string())
}

fn normalize_root_path(path: &str, ssh_host_id: Option<&str>) -> Result<String, ApiError> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err(ApiError::BadRequest("root path must not be empty".into()));
    }
    if ssh_host_id.is_some() {
        crate::manager::remote_workspace_path(trimmed)
    } else {
        canonical_workspace(trimmed)
    }
}

fn opt_id(v: Option<String>) -> Option<String> {
    v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Rejects roots that point at an unknown SSH host.
async fn check_host(mgr: &SessionManager, id: Option<&str>) -> Result<(), ApiError> {
    if let Some(id) = id {
        mgr.registry().ssh_target(id).await?;
    }
    Ok(())
}

async fn list_projects(State(mgr): State<AppState>) -> ApiResult<Vec<Project>> {
    let items = mgr.registry().projects.list_projects().await?;
    Ok(Json(items))
}

async fn reorder_projects(
    State(mgr): State<AppState>,
    Json(req): Json<ReorderProjectsInput>,
) -> ApiResult<Vec<Project>> {
    let items = mgr
        .registry()
        .projects
        .reorder_projects(&req.project_ids)
        .await?;
    Ok(Json(items))
}

async fn get_project(State(mgr): State<AppState>, Path(id): Path<String>) -> ApiResult<Project> {
    let item = mgr.registry().projects.get_project(&id).await?;
    Ok(Json(item))
}

async fn create_project(
    State(mgr): State<AppState>,
    Json(req): Json<CreateProjectInput>,
) -> Result<(StatusCode, Json<Project>), ApiError> {
    let name = req.name.trim();
    if name.is_empty() {
        return Err(ApiError::BadRequest(
            "project name must not be empty".into(),
        ));
    }
    let mut roots = Vec::with_capacity(req.roots.len());
    let mut seen = std::collections::HashSet::new();
    for r in req.roots {
        let alias = validate_alias(&r.alias)?;
        if !seen.insert(alias.clone()) {
            return Err(ApiError::BadRequest(format!(
                "duplicate root alias `{alias}`"
            )));
        }
        let ssh_host_id = opt_id(r.ssh_host_id);
        check_host(&mgr, ssh_host_id.as_deref()).await?;
        let path = normalize_root_path(&r.path, ssh_host_id.as_deref())?;
        if ssh_host_id.is_none() {
            let _ = mgr.registry().workspaces.record_workspace(&path).await;
        }
        roots.push(NewProjectRoot {
            alias,
            path,
            is_primary: r.is_primary,
            read_only: r.read_only,
            sort_order: r.sort_order,
            ssh_host_id,
            instructions_enabled: r.instructions_enabled,
        });
    }
    let created = mgr
        .registry()
        .projects
        .create_project(NewProject {
            name: name.to_string(),
            description: req.description,
            default_preset_id: req.default_preset_id,
            default_provider_id: req.default_provider_id,
            default_model: req.default_model,
            instructions: req.instructions,
            auto_load_instructions: req.auto_load_instructions,
            instruction_files: req.instruction_files,
            load_from_read_only_roots: req.load_from_read_only_roots,
            roots,
        })
        .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

async fn update_project(
    State(mgr): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<PatchProjectInput>,
) -> ApiResult<Project> {
    if let Some(name) = &req.name
        && name.trim().is_empty()
    {
        return Err(ApiError::BadRequest(
            "project name must not be empty".into(),
        ));
    }
    let updated = mgr
        .registry()
        .projects
        .update_project(
            &id,
            UpdateProject {
                name: req.name,
                description: req.description,
                default_preset_id: req.default_preset_id,
                default_provider_id: req.default_provider_id,
                default_model: req.default_model,
                instructions: req.instructions,
                auto_load_instructions: req.auto_load_instructions,
                instruction_files: req.instruction_files,
                load_from_read_only_roots: req.load_from_read_only_roots,
            },
        )
        .await?;
    Ok(Json(updated))
}

async fn delete_project(
    State(mgr): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    mgr.registry().projects.delete_project(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn add_root(
    State(mgr): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<CreateProjectRootInput>,
) -> Result<(StatusCode, Json<ProjectRoot>), ApiError> {
    let alias = validate_alias(&req.alias)?;
    let ssh_host_id = opt_id(req.ssh_host_id);
    check_host(&mgr, ssh_host_id.as_deref()).await?;
    let path = normalize_root_path(&req.path, ssh_host_id.as_deref())?;
    if ssh_host_id.is_none() {
        let _ = mgr.registry().workspaces.record_workspace(&path).await;
    }
    let root = mgr
        .registry()
        .projects
        .add_project_root(
            &id,
            NewProjectRoot {
                alias,
                path,
                is_primary: req.is_primary,
                read_only: req.read_only,
                sort_order: req.sort_order,
                ssh_host_id,
                instructions_enabled: req.instructions_enabled,
            },
        )
        .await?;
    Ok((StatusCode::CREATED, Json(root)))
}

async fn update_root(
    State(mgr): State<AppState>,
    Path((id, root_id)): Path<(String, String)>,
    Json(req): Json<PatchProjectRootInput>,
) -> ApiResult<ProjectRoot> {
    let alias = match req.alias {
        Some(a) => Some(validate_alias(&a)?),
        None => None,
    };
    let project = mgr.registry().projects.get_project(&id).await?;
    let existing = project
        .roots
        .iter()
        .find(|r| r.id == root_id)
        .ok_or_else(|| ApiError::NotFound(format!("project root `{root_id}` not found")))?;
    let ssh_patch = req.ssh_host_id.map(opt_id);
    let effective_ssh = match &ssh_patch {
        Some(v) => v.as_deref(),
        None => existing.ssh_host_id.as_deref(),
    };
    check_host(&mgr, effective_ssh).await?;
    // Moving a root between hosts (or to/from local) needs its path re-checked.
    let path_input = match (&req.path, &ssh_patch) {
        (None, Some(_)) => Some(existing.path.clone()),
        (p, _) => p.clone(),
    };
    let path = match path_input {
        Some(p) => {
            let norm = normalize_root_path(&p, effective_ssh)?;
            if effective_ssh.is_none() {
                let _ = mgr.registry().workspaces.record_workspace(&norm).await;
            }
            Some(norm)
        }
        None => None,
    };
    let updated = mgr
        .registry()
        .projects
        .update_project_root(
            &id,
            &root_id,
            UpdateProjectRoot {
                alias,
                path,
                is_primary: req.is_primary,
                read_only: req.read_only,
                sort_order: req.sort_order,
                ssh_host_id: ssh_patch,
                instructions_enabled: req.instructions_enabled,
            },
        )
        .await?;
    Ok(Json(updated))
}

async fn delete_root(
    State(mgr): State<AppState>,
    Path((id, root_id)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    mgr.registry()
        .projects
        .delete_project_root(&id, &root_id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn reorder_roots(
    State(mgr): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<ReorderRootsInput>,
) -> ApiResult<RootsResponse> {
    let roots = mgr
        .registry()
        .projects
        .reorder_project_roots(&id, &req.root_ids)
        .await?;
    Ok(Json(RootsResponse { roots }))
}

/// Runs multi-root instruction discovery for `project` (#207).
pub(crate) fn discover_for_project(
    project: &Project,
    skip_primary_root_files: bool,
) -> DiscoveryReport {
    let specs: Vec<InstructionRootSpec> = project
        .roots
        .iter()
        .map(|r| InstructionRootSpec {
            alias: r.alias.clone(),
            path: r.path.clone().into(),
            is_primary: r.is_primary,
            read_only: r.read_only,
            sort_order: r.sort_order,
            is_remote: r.ssh_host_id.is_some(),
            enabled: r.effective_instructions_enabled(project.load_from_read_only_roots),
        })
        .collect();
    let opts = DiscoveryOptions {
        auto_load: project.auto_load_instructions,
        instruction_files: project.instruction_files.clone(),
        skip_primary_root_files,
        ..Default::default()
    };
    discover_project_instructions(&specs, &opts)
}

async fn preview_instructions(
    State(mgr): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<DiscoveryReport> {
    let project = mgr.registry().projects.get_project(&id).await?;
    let report = tokio::task::spawn_blocking(move || discover_for_project(&project, false))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(report))
}
