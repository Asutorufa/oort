//! `/api/stickers/…`: the catalog, media, use counts, metadata edits, pack import (zip, loose
//! files, Telegram link), export, switches, deletion, auto-tagging and import settings.

use std::sync::Arc;

use axum::Router;
use axum::body::Bytes;
use axum::extract::multipart::Multipart;
use axum::extract::{DefaultBodyLimit, Json, Path, Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use oort_agent::secret;
use oort_storage::analytics::CallPurpose;
use oort_storage::stickers::{Sticker, StickerEdit, StickerPack};
use serde::{Deserialize, Serialize};

use crate::api::ApiError;
use crate::manager::SessionManager;
use oort_stickers::pack::{self, Entry, MAX_UPLOAD_BYTES};
use oort_stickers::tagging;

type AppState = Arc<SessionManager>;
type ApiResult<T> = Result<Json<T>, ApiError>;

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/stickers", get(list))
        .route("/stickers/search", get(search))
        .route("/stickers/settings", get(get_settings).put(put_settings))
        .route(
            "/stickers/packs/import",
            post(import).layer(DefaultBodyLimit::max(MAX_UPLOAD_BYTES + 1024 * 1024)),
        )
        .route("/stickers/packs/import/telegram", post(import_telegram))
        .route(
            "/stickers/packs/{pack}",
            axum::routing::patch(patch_pack).delete(delete_pack),
        )
        .route("/stickers/packs/{pack}/export", get(export))
        .route("/stickers/packs/{pack}/sync", post(sync_telegram))
        .route(
            "/stickers/packs/{pack}/tag",
            post(tag).layer(DefaultBodyLimit::max(10 * 1024 * 1024)),
        )
        .route("/stickers/{pack}/{id}", axum::routing::patch(patch_sticker))
        .route("/stickers/{pack}/{id}/file", get(file))
        .route("/stickers/{pack}/{id}/use", post(record_use))
}

#[derive(Serialize)]
struct CatalogView {
    packs: Vec<StickerPack>,
    stickers: Vec<Sticker>,
}

async fn list(State(m): State<AppState>) -> ApiResult<CatalogView> {
    let c = m.registry().stickers.catalog().await?;
    Ok(Json(CatalogView {
        packs: c.packs.clone(),
        stickers: c.stickers.clone(),
    }))
}

#[derive(Deserialize)]
struct SearchParams {
    #[serde(default)]
    q: String,
    #[serde(default)]
    limit: Option<usize>,
}

async fn search(
    State(m): State<AppState>,
    Query(p): Query<SearchParams>,
) -> ApiResult<Vec<Sticker>> {
    let limit = p.limit.unwrap_or(48).clamp(1, 200);
    Ok(Json(m.registry().stickers.search(&p.q, None, limit).await?))
}

async fn file(
    State(m): State<AppState>,
    Path((pack, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let (bytes, mime) = m.registry().stickers.file(&pack, &id).await?;
    Ok((
        [
            // Clients add `?v=<updated_at>`, so a replaced pack is fetched again.
            (header::CACHE_CONTROL, "private, max-age=86400"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::CONTENT_DISPOSITION, "inline"),
            (
                header::CONTENT_SECURITY_POLICY,
                "default-src 'none'; img-src 'self'; media-src 'self'; sandbox",
            ),
            (header::CONTENT_TYPE, mime),
        ],
        bytes,
    )
        .into_response())
}

async fn record_use(
    State(m): State<AppState>,
    Path((pack, id)): Path<(String, String)>,
) -> Result<axum::http::StatusCode, ApiError> {
    let s = &m.registry().stickers;
    s.store.record_sticker_use(&pack, &id).await?;
    s.invalidate();
    Ok(axum::http::StatusCode::NO_CONTENT)
}

async fn patch_sticker(
    State(m): State<AppState>,
    Path((pack, id)): Path<(String, String)>,
    Json(edit): Json<StickerEdit>,
) -> ApiResult<Sticker> {
    let s = &m.registry().stickers;
    let updated = s.store.update_sticker(&pack, &id, edit).await?;
    s.invalidate();
    Ok(Json(updated))
}

#[derive(Deserialize, Default)]
struct PackPatch {
    enabled: Option<bool>,
    ai_enabled: Option<bool>,
}

async fn patch_pack(
    State(m): State<AppState>,
    Path(pack): Path<String>,
    Json(p): Json<PackPatch>,
) -> ApiResult<StickerPack> {
    let s = &m.registry().stickers;
    s.catalog().await?;
    let updated = s
        .store
        .set_sticker_pack_switches(&pack, p.enabled, p.ai_enabled)
        .await?;
    s.invalidate();
    Ok(Json(updated))
}

async fn delete_pack(
    State(m): State<AppState>,
    Path(pack): Path<String>,
) -> Result<axum::http::StatusCode, ApiError> {
    let s = &m.registry().stickers;
    s.catalog().await?;
    s.store.delete_sticker_pack(&pack).await?;
    s.invalidate();
    Ok(axum::http::StatusCode::NO_CONTENT)
}

#[derive(Deserialize, Default)]
struct ImportParams {
    /// Replace a pack with the same id (stars and use counts of kept stickers stay).
    #[serde(default)]
    replace: Option<String>,
    /// Pack name for uploads without `pack.toml` (default: the zip's or first file's name).
    #[serde(default)]
    name: Option<String>,
}

fn flag(v: &Option<String>) -> bool {
    matches!(v.as_deref(), Some("1" | "true" | "yes"))
}

/// Multipart `files`: one `.zip` (with or without `pack.toml`) or several sticker files (a
/// folder's contents, `pack.toml` included or not).
async fn import(
    State(m): State<AppState>,
    Query(p): Query<ImportParams>,
    mut form: Multipart,
) -> ApiResult<StickerPack> {
    let mut entries = Vec::new();
    let mut total = 0usize;
    let mut first_name = None;
    while let Some(field) = form
        .next_field()
        .await
        .map_err(|e| ApiError::BadRequest(format!("invalid upload: {}", e.body_text())))?
    {
        let name = field.file_name().unwrap_or("file").replace('\\', "/");
        let bytes = field
            .bytes()
            .await
            .map_err(|e| ApiError::BadRequest(format!("invalid upload: {}", e.body_text())))?;
        total += bytes.len();
        if total > MAX_UPLOAD_BYTES {
            return Err(ApiError::BadRequest(format!(
                "uploads are limited to {} MiB",
                MAX_UPLOAD_BYTES / 1024 / 1024
            )));
        }
        // Only the base name of a loose file counts (a folder upload sends relative paths).
        let path = name.rsplit('/').next().unwrap_or("file").to_string();
        first_name.get_or_insert_with(|| path.clone());
        entries.push(Entry {
            path,
            bytes: bytes.to_vec(),
        });
    }
    if entries.is_empty() {
        return Err(ApiError::BadRequest("no files uploaded".into()));
    }
    let is_zip = |e: &Entry| {
        e.path.to_ascii_lowercase().ends_with(".zip") || e.bytes.starts_with(b"PK\x03\x04")
    };
    let entries = if entries.len() == 1 && is_zip(&entries[0]) {
        pack::unzip(&entries[0].bytes).map_err(ApiError::BadRequest)?
    } else if entries.iter().any(is_zip) {
        return Err(ApiError::BadRequest(
            "upload one .zip, or sticker files without a .zip".into(),
        ));
    } else {
        entries
    };
    let fallback = p
        .name
        .clone()
        .filter(|n| !n.trim().is_empty())
        .or(first_name)
        .unwrap_or_default();
    let new = pack::build(entries, &fallback).map_err(ApiError::BadRequest)?;
    let s = &m.registry().stickers;
    s.catalog().await?;
    let stored = s.store.put_sticker_pack(new, flag(&p.replace)).await?;
    s.invalidate();
    Ok(Json(stored))
}

#[derive(Deserialize)]
struct TelegramImport {
    /// `https://t.me/addstickers/<name>` or the set name.
    url: String,
    /// A token for this import (else the saved one).
    #[serde(default)]
    token: Option<String>,
    /// Also save `token` for next time.
    #[serde(default)]
    save_token: bool,
    #[serde(default)]
    replace: bool,
}

async fn import_telegram(
    State(m): State<AppState>,
    Json(req): Json<TelegramImport>,
) -> ApiResult<StickerPack> {
    let s = &m.registry().stickers;
    let new = s
        .fetch_telegram(&req.url, req.token.as_deref(), req.save_token)
        .await?;
    s.catalog().await?;
    let stored = s.store.put_sticker_pack(new, req.replace).await?;
    s.invalidate();
    Ok(Json(stored))
}

#[derive(Deserialize, Default)]
struct TelegramSync {
    /// Optional override or initial link for legacy packs without a saved `telegram_set`.
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    token: Option<String>,
    #[serde(default)]
    save_token: bool,
}

#[derive(Serialize)]
struct TelegramSyncResult {
    pack: StickerPack,
    added: usize,
    removed: usize,
}

async fn sync_telegram(
    State(m): State<AppState>,
    Path(pack_id): Path<String>,
    body: Bytes,
) -> ApiResult<TelegramSyncResult> {
    let req: TelegramSync = crate::routes::optional_body(&body)?;
    let s = &m.registry().stickers;
    let catalog = s.catalog().await?;
    let existing = catalog
        .pack(&pack_id)
        .ok_or_else(|| ApiError::NotFound(format!("sticker pack {pack_id}")))?
        .clone();
    if existing.builtin || existing.plugin_id.is_some() {
        return Err(ApiError::BadRequest(
            "built-in and plugin packs cannot be synced from Telegram".into(),
        ));
    }
    let set_ref = req
        .url
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .or(existing.telegram_set.as_deref())
        .ok_or_else(|| {
            ApiError::BadRequest(
                "this pack has no saved Telegram set name; provide its t.me/addstickers/… link"
                    .into(),
            )
        })?
        .to_string();
    let old_ids: std::collections::HashSet<String> = catalog
        .stickers
        .iter()
        .filter(|st| st.pack_id == pack_id)
        .map(|st| st.id.clone())
        .collect();
    let mut new = s
        .fetch_telegram(&set_ref, req.token.as_deref(), req.save_token)
        .await?;
    new.id = pack_id.clone();
    let new_ids: std::collections::HashSet<&str> =
        new.stickers.iter().map(|st| st.id.as_str()).collect();
    let added = new
        .stickers
        .iter()
        .filter(|st| !old_ids.contains(&st.id))
        .count();
    let removed = old_ids
        .iter()
        .filter(|id| !new_ids.contains(id.as_str()))
        .count();
    let pack = s.store.put_sticker_pack(new, true).await?;
    s.invalidate();
    Ok(Json(TelegramSyncResult {
        pack,
        added,
        removed,
    }))
}

async fn export(
    State(m): State<AppState>,
    Path(pack_id): Path<String>,
) -> Result<Response, ApiError> {
    let s = &m.registry().stickers;
    let catalog = s.catalog().await?;
    let pack = catalog
        .pack(&pack_id)
        .ok_or_else(|| ApiError::NotFound(format!("sticker pack {pack_id}")))?
        .clone();
    let stickers: Vec<Sticker> = catalog
        .stickers
        .iter()
        .filter(|st| st.pack_id == pack_id)
        .cloned()
        .collect();
    let manifest = pack::manifest(&pack, &stickers).map_err(ApiError::Internal)?;
    let files = s.pack_files(&pack_id).await?;
    let zip = pack::export_zip(&manifest, &files).map_err(ApiError::Internal)?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/zip".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{pack_id}.zip\""),
            ),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
        ],
        zip,
    )
        .into_response())
}

async fn tag(
    State(m): State<AppState>,
    Path(pack_id): Path<String>,
    body: Bytes,
) -> ApiResult<Vec<Sticker>> {
    let req: tagging::TagRequest = serde_json::from_slice(&body)
        .map_err(|e| ApiError::BadRequest(format!("invalid JSON: {e}")))?;
    let registry = m.registry();
    let (provider, model) = (req.provider_id.clone(), req.model.clone());
    let job = tagging::prepare(&registry.stickers, &pack_id, req).await?;
    let (model, model_id, mock) = registry
        .standalone_model(
            provider.as_deref(),
            model.as_deref(),
            CallPurpose::StickerTagging,
        )
        .await?;
    let model = (!mock).then_some((model, model_id));
    Ok(Json(tagging::tag(&registry.stickers, job, model).await?))
}

#[derive(Serialize)]
struct SettingsView {
    /// Masked (`123…abcd`), or an `env:NAME` reference as written.
    telegram_bot_token: Option<String>,
}

async fn get_settings(State(m): State<AppState>) -> ApiResult<SettingsView> {
    let token = m.registry().stickers.store.telegram_bot_token().await?;
    Ok(Json(SettingsView {
        telegram_bot_token: token.as_deref().map(secret::mask),
    }))
}

#[derive(Deserialize)]
struct SettingsInput {
    /// `null` or `""` forgets the token; the masked value keeps it.
    #[serde(default)]
    telegram_bot_token: Option<String>,
}

async fn put_settings(
    State(m): State<AppState>,
    Json(input): Json<SettingsInput>,
) -> ApiResult<SettingsView> {
    let store = &m.registry().stickers.store;
    let current = store.telegram_bot_token().await?;
    let next = match input.telegram_bot_token.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(v) if current.as_deref().is_some_and(|c| secret::mask(c) == v) => current,
        Some(v) => Some(v.to_string()),
    };
    store.set_telegram_bot_token(next.as_deref()).await?;
    get_settings(State(m)).await
}
