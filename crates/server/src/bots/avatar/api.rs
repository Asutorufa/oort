//! - `GET /api/bots/{id}/avatar/manifest` — the manifest of the bot's pack, used or not
//! - `PATCH /api/bots/{id}/avatar/manifest` — `{background?, theme_hint?, active?: true}`
//! - `GET /api/bots/{id}/avatar/{file}` — a file the manifest names, or `anchor`
//! - `PUT /api/bots/{id}/avatar/{slot}` — the body is the file of the slot
//! - `DELETE /api/bots/{id}/avatar/{slot}`, `DELETE /api/bots/{id}/avatar` — a clip, or the pack
//! - `POST /api/bots/{id}/avatar/import` — the body is a `.zip`; it replaces the pack
//!
//! Every change answers with the preset as it is then.

use std::sync::Arc;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Json, Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use oort_agent::PresetRecord;
use serde::Deserialize;

use super::{MAX_FILE_BYTES, MAX_PACK_BYTES, Manifest, Patch, Slot};
use crate::api::ApiError;
use crate::attachments::byte_range;
use crate::manager::SessionManager;

type AppState = Arc<SessionManager>;
type Changed = Result<Json<PresetRecord>, ApiError>;

/// Over the real limits, so that what is a little too large gets our own error.
const SLACK: usize = 1024 * 1024;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/bots/{id}/avatar", delete(clear))
        .route("/bots/{id}/avatar/manifest", get(manifest).patch(patch))
        .route(
            "/bots/{id}/avatar/import",
            post(import).layer(DefaultBodyLimit::max(MAX_PACK_BYTES as usize + SLACK)),
        )
        .route(
            "/bots/{id}/avatar/{name}",
            get(file)
                .put(put)
                .delete(remove)
                .layer(DefaultBodyLimit::max(MAX_FILE_BYTES + SLACK)),
        )
}

fn slot(name: &str) -> Result<Slot, ApiError> {
    Slot::parse(name).ok_or_else(|| {
        let all = Slot::ALL.map(Slot::as_str).join(", ");
        ApiError::BadRequest(format!("unknown slot `{name}` (expected {all})"))
    })
}

async fn manifest(
    State(m): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Manifest>, ApiError> {
    Ok(Json(m.registry().bot_avatars.manifest(&id).await?))
}

async fn patch(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<Patch>,
) -> Changed {
    Ok(Json(m.registry().bot_avatars.patch(&id, body).await?))
}

async fn put(
    State(m): State<AppState>,
    Path((id, name)): Path<(String, String)>,
    body: Bytes,
) -> Changed {
    let slot = slot(&name)?;
    Ok(Json(m.registry().bot_avatars.put(&id, slot, &body).await?))
}

async fn remove(State(m): State<AppState>, Path((id, name)): Path<(String, String)>) -> Changed {
    let slot = slot(&name)?;
    Ok(Json(m.registry().bot_avatars.remove(&id, slot).await?))
}

async fn clear(State(m): State<AppState>, Path(id): Path<String>) -> Changed {
    Ok(Json(m.registry().bot_avatars.clear(&id).await?))
}

async fn import(State(m): State<AppState>, Path(id): Path<String>, body: Bytes) -> Changed {
    let avatars = &m.registry().bot_avatars;
    Ok(Json(avatars.import(&id, body.to_vec()).await?))
}

#[derive(Debug, Deserialize)]
struct Version {
    v: Option<String>,
}

async fn file(
    State(m): State<AppState>,
    Path((id, name)): Path<(String, String)>,
    Query(version): Query<Version>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let file = m.registry().bot_avatars.file(&id, &name).await?;
    let etag = file.etag();
    let asked = |h| headers.get(h).and_then(|v| v.to_str().ok());
    let common = [
        // An address with a version is never used for other bytes.
        (
            header::CACHE_CONTROL,
            if version.v.is_some() {
                "private, max-age=31536000, immutable"
            } else {
                "private, no-cache"
            }
            .to_string(),
        ),
        (header::ETAG, etag.clone()),
        (header::ACCEPT_RANGES, "bytes".into()),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff".into()),
        (header::CONTENT_DISPOSITION, "inline".into()),
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; img-src 'self'; media-src 'self'; sandbox".into(),
        ),
    ];
    let known = asked(header::IF_NONE_MATCH).is_some_and(|tags| {
        tags.split(',')
            .map(|t| t.trim().trim_start_matches("W/"))
            .any(|t| t == "*" || t == etag)
    });
    if known {
        return Ok((StatusCode::NOT_MODIFIED, common).into_response());
    }
    let kind = [(header::CONTENT_TYPE, file.mime)];
    let len = file.bytes.len() as u64;
    // A range of what the client has a part of already: only if that is still the same.
    let range = asked(header::IF_RANGE)
        .is_none_or(|t| t == etag)
        .then(|| byte_range(&headers, len))
        .flatten();
    Ok(match range {
        None => (common, kind, file.bytes).into_response(),
        Some(Ok((from, to))) => (
            StatusCode::PARTIAL_CONTENT,
            common,
            kind,
            [(header::CONTENT_RANGE, format!("bytes {from}-{to}/{len}"))],
            Bytes::from(file.bytes).slice(from as usize..=to as usize),
        )
            .into_response(),
        Some(Err(())) => (
            StatusCode::RANGE_NOT_SATISFIABLE,
            [(header::CONTENT_RANGE, format!("bytes */{len}"))],
        )
            .into_response(),
    })
}
