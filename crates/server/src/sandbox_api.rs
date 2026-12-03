//! `Settings → Sandbox` (#103): the command sandbox settings and every driver's probe status.
//!
//! - `GET  /api/sandbox`         — settings, active driver, all driver probes, defaults
//! - `PUT  /api/sandbox`         — save settings and re-resolve the active driver
//! - `POST /api/sandbox/probe`   — re-probe without changing settings

use std::sync::Arc;

use axum::Router;
use axum::extract::{Json, State};
use axum::routing::{get, post};
use oort_sandbox::detect::{DriverStatus, platform, probe_all};
use oort_sandbox::policy::{DEFAULT_DENY_READ, DEFAULT_DENY_WRITE};
use oort_sandbox::{Capabilities, SandboxAvailability, SandboxSettings};
use serde::Serialize;

use crate::api::ApiError;
use crate::manager::SessionManager;

#[derive(Debug, Serialize)]
pub struct ActiveStatus {
    /// Concrete driver id (`bwrap`, `seatbelt`, …, `none`).
    pub driver: String,
    /// Whether commands are actually wrapped.
    pub enforcing: bool,
    pub capabilities: Capabilities,
    pub availability: SandboxAvailability,
}

#[derive(Debug, Serialize)]
pub struct SandboxStatus {
    pub settings: SandboxSettings,
    pub active: ActiveStatus,
    pub drivers: Vec<DriverStatus>,
    pub platform: &'static str,
    /// Built-in `deny_read` entries (relative to `$HOME`).
    pub default_deny_read: Vec<String>,
    /// Built-in `deny_write` entries (relative to each writable root).
    pub default_deny_write: Vec<String>,
    pub temp_dir: String,
}

pub(crate) fn routes() -> Router<Arc<SessionManager>> {
    Router::new()
        .route("/sandbox", get(get_status).put(save_settings))
        .route("/sandbox/probe", post(reprobe))
}

async fn status(manager: &SessionManager) -> SandboxStatus {
    let active = manager.registry().sandbox.current();
    let drivers = probe_all(&active.settings).await;
    SandboxStatus {
        settings: active.settings.clone(),
        active: ActiveStatus {
            driver: active.selected.id().to_string(),
            enforcing: active.enforcing(),
            capabilities: active.selected.capabilities(),
            availability: active.availability.clone(),
        },
        drivers,
        platform: platform(),
        default_deny_read: DEFAULT_DENY_READ.iter().map(|p| format!("~/{p}")).collect(),
        default_deny_write: DEFAULT_DENY_WRITE.iter().map(|p| p.to_string()).collect(),
        temp_dir: std::env::temp_dir().display().to_string(),
    }
}

async fn get_status(State(m): State<Arc<SessionManager>>) -> Json<SandboxStatus> {
    Json(status(&m).await)
}

fn clean(list: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for s in list {
        let t = s.trim().to_string();
        if !t.is_empty() && !out.contains(&t) {
            out.push(t);
        }
    }
    out
}

async fn save_settings(
    State(m): State<Arc<SessionManager>>,
    Json(mut settings): Json<SandboxSettings>,
) -> Result<Json<SandboxStatus>, ApiError> {
    settings.extra_writable = clean(settings.extra_writable);
    settings.extra_deny_read = clean(settings.extra_deny_read);
    settings.extra_deny_write = clean(settings.extra_deny_write);
    settings.allowed_domains = clean(settings.allowed_domains)
        .into_iter()
        .map(|d| d.to_ascii_lowercase())
        .collect();
    if let Some(bad) = settings
        .allowed_domains
        .iter()
        .find(|d| d.contains('/') || d.contains(' ') || d.contains(':'))
    {
        return Err(ApiError::BadRequest(format!(
            "`{bad}` is not a domain (use e.g. `crates.io` or `*.github.com`)"
        )));
    }
    if let Some(bad) = settings
        .extra_writable
        .iter()
        .find(|p| !(p.starts_with('/') || p.starts_with('~')))
    {
        return Err(ApiError::BadRequest(format!(
            "writable path `{bad}` must be absolute or start with `~`"
        )));
    }
    let value = serde_json::to_value(&settings).map_err(|e| ApiError::BadRequest(e.to_string()))?;
    m.registry()
        .sandbox_settings
        .save_sandbox_settings(&value)
        .await?;
    m.registry().reload_sandbox().await;
    Ok(Json(status(&m).await))
}

async fn reprobe(State(m): State<Arc<SessionManager>>) -> Json<SandboxStatus> {
    m.registry().reload_sandbox().await;
    Json(status(&m).await)
}
