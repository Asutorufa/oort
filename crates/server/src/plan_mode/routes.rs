//! - `PATCH /api/sessions/{id}/mode`                           — switch between Plan and Act
//! - `POST  /api/sessions/{id}/plan-review/{call_id}/resolve`  — approve, revise or cancel a plan

use std::sync::Arc;

use axum::Router;
use axum::extract::{Json, Path, State};
use axum::routing::{patch, post};
use oort_agent::SessionMode;
use serde::Deserialize;

use super::ResolvePlanRequest;
use crate::api::{ApiError, SessionDetail};
use crate::manager::SessionManager;

type AppState = Arc<SessionManager>;

#[derive(Debug, Clone, Copy, Deserialize)]
pub struct SetModeRequest {
    pub mode: SessionMode,
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/sessions/{id}/mode", patch(set_mode))
        .route(
            "/sessions/{id}/plan-review/{call_id}/resolve",
            post(resolve_plan),
        )
}

async fn set_mode(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<SetModeRequest>,
) -> Result<Json<SessionDetail>, ApiError> {
    m.set_mode(&id, req.mode).await?;
    Ok(Json(m.detail(&id).await?))
}

async fn resolve_plan(
    State(m): State<AppState>,
    Path((id, call_id)): Path<(String, String)>,
    Json(req): Json<ResolvePlanRequest>,
) -> Result<Json<SessionDetail>, ApiError> {
    m.resolve_plan(&id, &call_id, req).await?;
    Ok(Json(m.detail(&id).await?))
}
