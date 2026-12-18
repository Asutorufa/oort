//! `Settings → Desktop & tray` (#115): system tray preferences, runtime status, and desktop probe.
//!
//! - `GET  /api/desktop`       — saved settings, runtime tray state, desktop probe, live snapshot
//! - `PUT  /api/desktop`       — save settings (and apply OS login item when toggled)
//! - `POST /api/desktop/probe` — re-run `detect_desktop_environment()` live
//! - `PUT  /api/desktop/ui-mode` — save only the web UI's view mode (#255)

use std::sync::Arc;

use axum::Router;
use axum::extract::{Json, State};
use axum::routing::{get, post};
use oort_tray::{
    DesktopProbeResult, DesktopSettings, TraySnapshot, UiMode, autostart,
    detect_desktop_environment,
};
use serde::{Deserialize, Serialize};

use crate::api::ApiError;
use crate::manager::SessionManager;
use crate::registry::DesktopRuntimeState;

#[derive(Debug, Serialize)]
pub struct DesktopStatus {
    pub settings: DesktopSettings,
    pub runtime: DesktopRuntimeState,
    pub probe: DesktopProbeResult,
    pub snapshot: TraySnapshot,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

pub(crate) fn routes() -> Router<Arc<SessionManager>> {
    Router::new()
        .route("/desktop", get(get_status).put(save_settings))
        .route("/desktop/probe", post(reprobe))
        .route("/desktop/ui-mode", axum::routing::put(save_ui_mode))
}

#[derive(Debug, Deserialize)]
struct UiModeBody {
    ui_mode: UiMode,
}

/// Saves the view mode alone, so a tab switching modes never races the tray page's form.
async fn save_ui_mode(
    State(m): State<Arc<SessionManager>>,
    Json(body): Json<UiModeBody>,
) -> Result<Json<DesktopSettings>, ApiError> {
    let mut settings = m.registry().desktop_settings().await;
    settings.ui_mode = Some(body.ui_mode);
    let value = serde_json::to_value(&settings).map_err(|e| ApiError::Internal(e.to_string()))?;
    m.registry()
        .desktop_settings
        .save_desktop_settings(&value)
        .await?;
    Ok(Json(settings))
}

async fn build_status(manager: &SessionManager, warning: Option<String>) -> DesktopStatus {
    let settings = manager.registry().desktop_settings().await;
    let mut runtime = manager
        .registry()
        .desktop_runtime
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    if runtime.server_url.is_empty() {
        runtime.server_url = manager.registry().loopback_url.clone();
    }
    runtime.tray_feature_compiled = cfg!(feature = "tray");
    if runtime.cli_override.is_none() {
        runtime.effective_mode = settings.tray_mode;
    }

    let probe = tokio::task::spawn_blocking(detect_desktop_environment)
        .await
        .unwrap_or_else(|_| detect_desktop_environment());
    let snapshot = manager.tray_snapshot(&runtime.server_url).await;

    DesktopStatus {
        settings,
        runtime,
        probe,
        snapshot,
        warning,
    }
}

async fn get_status(State(m): State<Arc<SessionManager>>) -> Json<DesktopStatus> {
    Json(build_status(&m, None).await)
}

async fn reprobe(State(m): State<Arc<SessionManager>>) -> Json<DesktopStatus> {
    Json(build_status(&m, None).await)
}

async fn save_settings(
    State(m): State<Arc<SessionManager>>,
    Json(mut settings): Json<DesktopSettings>,
) -> Result<Json<DesktopStatus>, ApiError> {
    let prev = m.registry().desktop_settings().await;
    // The tray form does not carry the view mode: keep the saved one.
    if settings.ui_mode.is_none() {
        settings.ui_mode = prev.ui_mode;
    }
    let value = serde_json::to_value(&settings).map_err(|e| ApiError::BadRequest(e.to_string()))?;
    m.registry()
        .desktop_settings
        .save_desktop_settings(&value)
        .await?;

    let mut warning = None;
    if settings.launch_at_login != prev.launch_at_login {
        let enabled = settings.launch_at_login;
        let res = tokio::task::spawn_blocking(move || autostart::apply_launch_at_login(enabled))
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
        if let Err(e) = res {
            tracing::warn!(error = %e, enabled, "failed to update OS login item");
            warning = Some(format!(
                "Saved preference, but OS login item update failed: {e}"
            ));
        }
    }

    Ok(Json(build_status(&m, warning).await))
}
