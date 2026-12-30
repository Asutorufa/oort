//! Read-only links to frozen snapshots.
//!
//! - `GET /api/shares`, `POST /api/shares` — the links, newest first; a new one
//! - `PATCH /api/shares/{id}` — when it ends (`null`: when it is revoked)
//! - `POST /api/shares/{id}/revoke`, `DELETE /api/shares/{id}`
//! - `GET /s/{token}` — the page, for anyone who has the link
//!
//! The page is made from the stored snapshot alone. It is served with a policy that gives it an
//! origin of its own, so nothing in it can reach the app or its API.

use axum::Router;
use axum::extract::{Json, Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use oort_share::Snapshot;
use oort_storage::shares::{NewSharedSnapshot, SharedSnapshot};
use serde::Deserialize;

use super::{AppState, Source, reject_private};
use crate::api::ApiError;

/// Never `allow-same-origin`: the page would act as the app.
pub(crate) const SANDBOX_CSP: &str = "sandbox allow-scripts; frame-ancestors 'none'";
/// Largest snapshot kept.
const MAX_SNAPSHOT_BYTES: usize = 24 * 1024 * 1024;

/// Mounted next to `/api`, not below it.
pub(crate) fn public_routes() -> Router<AppState> {
    Router::new().route("/s/{token}", get(page))
}

pub(super) async fn list(State(m): State<AppState>) -> Result<Json<Vec<SharedSnapshot>>, ApiError> {
    Ok(Json(m.registry().shares.list_shares().await?))
}

#[derive(Debug, Deserialize)]
pub(super) struct CreateShare {
    source: Source,
    /// Unix milliseconds.
    #[serde(default)]
    expires_at: Option<i64>,
}

fn check_expiry(expires_at: Option<i64>) -> Result<(), ApiError> {
    if expires_at.is_some_and(|t| t <= crate::now_ms()) {
        return Err(ApiError::BadRequest(
            "`expires_at` must be in the future".into(),
        ));
    }
    Ok(())
}

pub(super) async fn create(
    State(m): State<AppState>,
    Json(req): Json<CreateShare>,
) -> Result<Json<SharedSnapshot>, ApiError> {
    if let Some(id) = req.source.session_id() {
        reject_private(id, "sharing by link")?;
    }
    check_expiry(req.expires_at)?;
    let snapshot = req.source.snapshot(&m, true).await?;
    let payload =
        serde_json::to_string(&snapshot).map_err(|e| ApiError::Internal(e.to_string()))?;
    if payload.len() > MAX_SNAPSHOT_BYTES {
        return Err(ApiError::BadRequest(format!(
            "the snapshot is too large to share by link ({} MB; at most {} MB): select fewer messages",
            payload.len() / (1024 * 1024),
            MAX_SNAPSHOT_BYTES / (1024 * 1024),
        )));
    }
    let share = SharedSnapshot {
        id: crate::new_id(),
        token: oort_mcp::oauth::random_token(32),
        kind: snapshot.kind().into(),
        title: snapshot.title().into(),
        size_bytes: payload.len() as i64,
        created_at: crate::now_ms(),
        expires_at: req.expires_at,
        revoked_at: None,
    };
    m.registry()
        .shares
        .insert_share(NewSharedSnapshot {
            id: &share.id,
            token: &share.token,
            kind: &share.kind,
            title: &share.title,
            payload_json: &payload,
            created_at: share.created_at,
            expires_at: share.expires_at,
        })
        .await?;
    Ok(Json(share))
}

fn found(changed: bool) -> Result<StatusCode, ApiError> {
    if changed {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::NotFound("shared link".into()))
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct UpdateShare {
    expires_at: Option<i64>,
}

pub(super) async fn update(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<UpdateShare>,
) -> Result<StatusCode, ApiError> {
    check_expiry(req.expires_at)?;
    let shares = &m.registry().shares;
    found(shares.set_share_expiry(&id, req.expires_at).await?)
}

pub(super) async fn revoke(
    State(m): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    found(
        m.registry()
            .shares
            .revoke_share(&id, crate::now_ms())
            .await?,
    )
}

pub(super) async fn delete(
    State(m): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    found(m.registry().shares.delete_share(&id).await?)
}

/// The same answer whether a link never existed, ended or was withdrawn.
const GONE: &str = "<!doctype html><html><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>Not available</title><style>body{font:16px/1.6 system-ui,sans-serif;color-scheme:light dark;display:grid;place-items:center;min-height:90vh;margin:0;padding:24px;text-align:center}</style></head><body><p>This link does not exist, or it is no longer available.</p></body></html>";

async fn page(State(m): State<AppState>, Path(token): Path<String>) -> Response {
    let found = m
        .registry()
        .shares
        .open_share(&token, crate::now_ms())
        .await;
    let (status, body) = match found
        .map(|p| p.map(|json| serde_json::from_str::<Snapshot>(&json).map(|s| s.to_html())))
    {
        Ok(Some(Ok(html))) => (StatusCode::OK, html),
        Ok(None) => (StatusCode::NOT_FOUND, GONE.to_string()),
        Ok(Some(Err(e))) => {
            tracing::error!(error = %e, "a shared snapshot cannot be read");
            (StatusCode::NOT_FOUND, GONE.to_string())
        }
        Err(e) => {
            tracing::error!(error = %e, "reading a shared snapshot failed");
            (StatusCode::INTERNAL_SERVER_ERROR, GONE.to_string())
        }
    };
    let mut headers = HeaderMap::new();
    for (name, value) in [
        (header::CONTENT_TYPE, "text/html; charset=utf-8"),
        (header::CONTENT_SECURITY_POLICY, SANDBOX_CSP),
        // A revoked link must not live on in a cache.
        (header::CACHE_CONTROL, "no-store"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        // The token is in the URL.
        (header::REFERRER_POLICY, "no-referrer"),
        (header::HeaderName::from_static("x-robots-tag"), "noindex"),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    (status, headers, body).into_response()
}
