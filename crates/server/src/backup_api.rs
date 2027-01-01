//! Configuration backup and restore (#72) and storage settings (#231).
//!
//! - `GET  /api/config/export?include_secrets=false&include_memories=true` — the JSON bundle
//! - `POST /api/config/import?strategy=skip|overwrite|rename&dry_run=true` — body: a bundle
//! - `GET  /api/storage/settings` — current local SQLite / FTS5 indexing settings
//! - `PUT  /api/storage/settings` — update FTS5 indexing scope and rebuild index

use std::sync::Arc;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Json, Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use oort_storage::backup::{ConfigBundle, ConflictStrategy, ExportOptions, ImportReport};
use oort_storage::storage_maintenance::StorageSettings;
use serde::Deserialize;

use crate::api::ApiError;
use crate::bots::avatar;
use crate::export_md::content_disposition;
use crate::manager::SessionManager;

pub(crate) fn routes() -> Router<Arc<SessionManager>> {
    Router::new()
        .route("/config/export", get(export_config))
        .route("/config/import", post(import_config))
        .route(
            "/storage/settings",
            get(get_storage_settings).put(update_storage_settings),
        )
}

async fn get_storage_settings(
    State(m): State<Arc<SessionManager>>,
) -> Result<Json<StorageSettings>, ApiError> {
    Ok(Json(
        m.registry().storage_settings.get_storage_settings().await?,
    ))
}

async fn update_storage_settings(
    State(m): State<Arc<SessionManager>>,
    Json(body): Json<StorageSettings>,
) -> Result<Json<StorageSettings>, ApiError> {
    let updated = m
        .registry()
        .storage_settings
        .set_fts_include_tools(body.fts_include_tools)
        .await?;
    Ok(Json(updated))
}

async fn export_config(
    State(m): State<Arc<SessionManager>>,
    Query(opts): Query<ExportOptions>,
) -> Result<Response, ApiError> {
    let mut bundle = m.registry().backup.export_config(opts).await?;
    // The files of avatar packs are not part of it (#328): the still picture goes in itself, so
    // that nothing points at a pack of this server.
    for p in &mut bundle.presets {
        if !avatar::uses_pack(&p.id, &p.bot) {
            continue;
        }
        // The built-in one is everywhere.
        if p.bot.avatar_pack_version.as_deref() == Some(avatar::builtin::VERSION) {
            p.bot.avatar_pack_version = None;
            continue;
        }
        p.bot.avatar_ref = crate::share::pictures::avatar(&m, p).await;
        p.bot.avatar_pack_version = None;
        if p.bot.avatar_ref.is_none() {
            p.bot.avatar_kind = None;
        }
    }
    let body = serde_json::to_vec_pretty(&bundle).map_err(|e| ApiError::Internal(e.to_string()))?;
    let date = chrono::Utc::now().format("%Y-%m-%d");
    Ok((
        [
            (header::CONTENT_TYPE, "application/json".to_string()),
            (
                header::CONTENT_DISPOSITION,
                content_disposition(&format!("oort-config-{date}.json")),
            ),
        ],
        body,
    )
        .into_response())
}

#[derive(Debug, Deserialize)]
struct ImportParams {
    #[serde(default)]
    strategy: ConflictStrategy,
    #[serde(default)]
    dry_run: bool,
}

async fn import_config(
    State(m): State<Arc<SessionManager>>,
    Query(p): Query<ImportParams>,
    body: Bytes,
) -> Result<Json<ImportReport>, ApiError> {
    let mut bundle: ConfigBundle = serde_json::from_slice(&body)
        .map_err(|e| ApiError::BadRequest(format!("not a configuration bundle: {e}")))?;
    // Never in an export: a bundle has no files of a pack.
    for p in &mut bundle.presets {
        p.bot.avatar_pack_version = None;
    }
    let mcp_ids: Vec<String> = bundle.mcp_servers.iter().map(|s| s.id.clone()).collect();
    let reg = m.registry();
    let report = reg
        .backup
        .import_config(bundle, p.strategy, p.dry_run)
        .await
        .map_err(|e| match e {
            oort_agent::StoreError::Conflict(msg) => ApiError::BadRequest(msg),
            other => other.into(),
        })?;
    if !p.dry_run {
        reg.bot_avatars.resume_builtin().await?;
        // Overwritten servers reconnect with their new settings.
        for id in mcp_ids {
            reg.pool.evict(&id).await;
        }
    }
    Ok(Json(report))
}
