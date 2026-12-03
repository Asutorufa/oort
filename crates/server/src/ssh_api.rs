//! `Settings → SSH hosts` (#100): saved hosts for remote workspace roots.
//!
//! - `GET    /api/ssh/hosts`                — saved hosts
//! - `POST   /api/ssh/hosts`                — add a host
//! - `PATCH  /api/ssh/hosts/{id}`           — replace a host's settings
//! - `DELETE /api/ssh/hosts/{id}`           — remove a host (409 while a project root uses it)
//! - `POST   /api/ssh/hosts/test`           — probe unsaved settings
//! - `POST   /api/ssh/hosts/{id}/test`      — probe: connectivity, tools, latency, diagnostics
//! - `GET    /api/ssh/hosts/{id}/status`    — whether the multiplexed connection is open
//! - `POST   /api/ssh/hosts/{id}/reconnect` — drop the connection and probe again
//! - `GET    /api/ssh/config-hosts`         — non-wildcard `Host` entries of `~/.ssh/config`

use std::sync::Arc;

use axum::Router;
use axum::extract::{Json, Path, State};
use axum::http::StatusCode;
use axum::routing::{get, patch, post};
use oort_storage::ssh_hosts::{SshHost, SshHostInput};
use oort_tools::ssh::{ConfigHost, ProbeReport};
use oort_tools::{SshTarget, StrictHostKey};
use serde::Serialize;

use crate::api::ApiError;
use crate::manager::{SessionManager, remote_workspace_path};
use crate::registry::ssh_target;

type AppState = Arc<SessionManager>;
type ApiResult<T> = Result<Json<T>, ApiError>;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/ssh/hosts", get(list_hosts).post(create_host))
        .route("/ssh/hosts/test", post(test_draft))
        .route("/ssh/hosts/{id}", patch(update_host).delete(delete_host))
        .route("/ssh/hosts/{id}/test", post(test_host))
        .route("/ssh/hosts/{id}/status", get(host_status))
        .route("/ssh/hosts/{id}/reconnect", post(reconnect_host))
        .route("/ssh/config-hosts", get(config_hosts))
}

fn opt(v: Option<String>) -> Option<String> {
    v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Trims, validates and normalizes host settings.
fn clean(input: SshHostInput) -> Result<SshHostInput, ApiError> {
    let name = input.name.trim().to_string();
    if name.is_empty() {
        return Err(ApiError::BadRequest("host name must not be empty".into()));
    }
    if name.chars().count() > 64 || name.chars().any(char::is_control) {
        return Err(ApiError::BadRequest(
            "host name must be at most 64 printable characters".into(),
        ));
    }
    let strict = input
        .strict_host_key
        .as_deref()
        .map(str::trim)
        .unwrap_or("yes");
    let strict = StrictHostKey::parse(strict).ok_or_else(|| {
        ApiError::BadRequest("strict_host_key must be `yes` or `accept-new`".into())
    })?;
    let default_path = opt(input.default_path)
        .map(|p| remote_workspace_path(&p))
        .transpose()?;
    let cleaned = SshHostInput {
        name,
        host: input.host.trim().to_string(),
        port: input.port,
        username: opt(input.username),
        identity_file: opt(input.identity_file),
        proxy_jump: opt(input.proxy_jump),
        default_path,
        strict_host_key: Some(strict.as_str().to_string()),
    };
    draft_target(&cleaned)
        .validate()
        .map_err(ApiError::BadRequest)?;
    Ok(cleaned)
}

fn draft_target(input: &SshHostInput) -> SshTarget {
    SshTarget {
        id: String::new(),
        name: input.name.clone(),
        host: input.host.clone(),
        port: input.port,
        username: input.username.clone(),
        identity_file: input.identity_file.clone(),
        proxy_jump: input.proxy_jump.clone(),
        strict_host_key: input
            .strict_host_key
            .as_deref()
            .and_then(StrictHostKey::parse)
            .unwrap_or_default(),
    }
}

async fn list_hosts(State(m): State<AppState>) -> ApiResult<Vec<SshHost>> {
    Ok(Json(m.registry().ssh_hosts.list_ssh_hosts().await?))
}

async fn create_host(
    State(m): State<AppState>,
    Json(input): Json<SshHostInput>,
) -> Result<(StatusCode, Json<SshHost>), ApiError> {
    let host = m
        .registry()
        .ssh_hosts
        .create_ssh_host(clean(input)?)
        .await?;
    Ok((StatusCode::CREATED, Json(host)))
}

async fn update_host(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Json(input): Json<SshHostInput>,
) -> ApiResult<SshHost> {
    let before = m.registry().ssh_hosts.get_ssh_host(&id).await?;
    let host = m
        .registry()
        .ssh_hosts
        .update_ssh_host(&id, clean(input)?)
        .await?;
    // New settings need a new connection.
    ssh_target(&before).disconnect().await;
    Ok(Json(host))
}

async fn delete_host(
    State(m): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let host = m.registry().ssh_hosts.get_ssh_host(&id).await?;
    m.registry()
        .ssh_hosts
        .delete_ssh_host(&id)
        .await
        .map_err(|e| match ApiError::from(e) {
            ApiError::Conflict(_) => ApiError::Conflict(format!(
                "`{}` is still used by a project root; detach it first",
                host.name
            )),
            other => other,
        })?;
    ssh_target(&host).disconnect().await;
    Ok(StatusCode::NO_CONTENT)
}

async fn test_draft(Json(input): Json<SshHostInput>) -> ApiResult<ProbeReport> {
    let input = clean(input)?;
    let target = draft_target(&input);
    Ok(Json(
        oort_tools::ssh::probe(&target, input.default_path.as_deref()).await,
    ))
}

async fn test_host(State(m): State<AppState>, Path(id): Path<String>) -> ApiResult<ProbeReport> {
    let host = m.registry().ssh_hosts.get_ssh_host(&id).await?;
    Ok(Json(
        oort_tools::ssh::probe(&ssh_target(&host), host.default_path.as_deref()).await,
    ))
}

#[derive(Debug, Serialize)]
struct HostStatus {
    connected: bool,
}

async fn host_status(State(m): State<AppState>, Path(id): Path<String>) -> ApiResult<HostStatus> {
    let host = m.registry().ssh_hosts.get_ssh_host(&id).await?;
    Ok(Json(HostStatus {
        connected: ssh_target(&host).is_connected().await,
    }))
}

async fn reconnect_host(
    State(m): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<ProbeReport> {
    let host = m.registry().ssh_hosts.get_ssh_host(&id).await?;
    let target = ssh_target(&host);
    target.disconnect().await;
    Ok(Json(
        oort_tools::ssh::probe(&target, host.default_path.as_deref()).await,
    ))
}

async fn config_hosts() -> Result<Json<Vec<ConfigHost>>, ApiError> {
    let hosts = tokio::task::spawn_blocking(oort_tools::ssh::config_hosts)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(hosts))
}
