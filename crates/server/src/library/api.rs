//! REST API for the Notes & Artifacts Library (#318).

use std::sync::Arc;

use axum::Router;
use axum::extract::{Json, Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use oort_share::canvas::{CanvasSource, derive_versions};
use oort_storage::library::*;
use serde::Deserialize;

use crate::api::ApiError;
use crate::manager::SessionManager;

type AppState = Arc<SessionManager>;
type ApiResult<T> = Result<Json<T>, ApiError>;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/library/tree", get(get_tree))
        .route("/library/notebooks", post(create_notebook))
        .route(
            "/library/notebooks/{id}",
            put(update_notebook).delete(delete_notebook),
        )
        .route("/library/sections", post(create_section))
        .route(
            "/library/sections/{id}",
            put(update_section).delete(delete_section),
        )
        .route("/library/items", get(list_items).post(create_item))
        .route("/library/items/search", get(search_items))
        .route("/library/items/by-canvas", get(get_item_by_canvas))
        .route(
            "/library/items/{id}",
            get(get_item).put(update_item).delete(delete_item),
        )
        .route("/library/items/{id}/versions", get(list_versions))
        .route("/library/items/{id}/versions/{version}", get(get_version))
        .route(
            "/library/items/{id}/versions/{version}/restore",
            post(restore_version),
        )
        .route("/library/items/{id}/state", put(save_item_state))
        .route("/library/recent-canvases", get(list_recent_canvases))
        .route("/library/promote-canvas", post(promote_canvas))
}

async fn get_tree(State(m): State<AppState>) -> ApiResult<LibraryTree> {
    Ok(Json(m.registry().library.library_tree().await?))
}

#[derive(Deserialize)]
struct NotebookCreateBody {
    name: String,
    #[serde(default)]
    icon: String,
    #[serde(default)]
    color: String,
    #[serde(default)]
    project_id: Option<String>,
}

async fn create_notebook(
    State(m): State<AppState>,
    Json(body): Json<NotebookCreateBody>,
) -> ApiResult<LibraryNotebookNode> {
    let created = m
        .registry()
        .library
        .create_library_notebook(CreateNotebookRequest {
            name: body.name,
            icon: body.icon,
            color: body.color,
            project_id: body.project_id,
        })
        .await?;
    Ok(Json(created))
}

#[derive(Deserialize, Default)]
struct NotebookUpdateBody {
    name: Option<String>,
    icon: Option<String>,
    color: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    project_id: Option<Option<String>>,
    sort_order: Option<i64>,
}

async fn update_notebook(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<NotebookUpdateBody>,
) -> ApiResult<LibraryNotebook> {
    let updated = m
        .registry()
        .library
        .update_library_notebook(
            &id,
            UpdateNotebookRequest {
                name: body.name,
                icon: body.icon,
                color: body.color,
                project_id: body.project_id,
                sort_order: body.sort_order,
            },
        )
        .await?;
    Ok(Json(updated))
}

async fn delete_notebook(
    State(m): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    m.registry().library.delete_library_notebook(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct SectionCreateBody {
    notebook_id: String,
    name: String,
    #[serde(default)]
    color: String,
}

async fn create_section(
    State(m): State<AppState>,
    Json(body): Json<SectionCreateBody>,
) -> ApiResult<LibrarySection> {
    let created = m
        .registry()
        .library
        .create_library_section(CreateSectionRequest {
            notebook_id: body.notebook_id,
            name: body.name,
            color: body.color,
        })
        .await?;
    Ok(Json(created))
}

#[derive(Deserialize, Default)]
struct SectionUpdateBody {
    name: Option<String>,
    color: Option<String>,
    notebook_id: Option<String>,
    sort_order: Option<i64>,
}

async fn update_section(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<SectionUpdateBody>,
) -> ApiResult<LibrarySection> {
    let updated = m
        .registry()
        .library
        .update_library_section(
            &id,
            UpdateSectionRequest {
                name: body.name,
                color: body.color,
                notebook_id: body.notebook_id,
                sort_order: body.sort_order,
            },
        )
        .await?;
    Ok(Json(updated))
}

async fn delete_section(
    State(m): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    m.registry().library.delete_library_section(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, Default)]
struct ListItemsParams {
    notebook_id: Option<String>,
    section_id: Option<String>,
    project_id: Option<String>,
    kind: Option<String>,
    #[serde(default)]
    pinned: bool,
    tag: Option<String>,
    bot_id: Option<String>,
    cursor: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

async fn list_items(
    State(m): State<AppState>,
    Query(p): Query<ListItemsParams>,
) -> ApiResult<LibraryItemPage> {
    let page = m
        .registry()
        .library
        .list_library_items(LibraryListQuery {
            notebook_id: p.notebook_id,
            section_id: p.section_id,
            project_id: p.project_id,
            kind: p.kind,
            pinned_only: p.pinned,
            tag: p.tag,
            bot_id: p.bot_id,
            cursor: p.cursor,
            limit: p.limit.unwrap_or(50),
        })
        .await?;
    Ok(Json(page))
}

#[derive(Deserialize, Default)]
struct SearchItemsParams {
    #[serde(default)]
    q: String,
    kind: Option<String>,
    notebook_id: Option<String>,
    section_id: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

async fn search_items(
    State(m): State<AppState>,
    Query(p): Query<SearchItemsParams>,
) -> ApiResult<Vec<LibrarySearchHit>> {
    let hits = m
        .registry()
        .library
        .search_library_items(
            &p.q,
            p.kind.as_deref(),
            p.notebook_id.as_deref(),
            p.section_id.as_deref(),
            p.limit.unwrap_or(30),
        )
        .await?;
    Ok(Json(hits))
}

#[derive(Deserialize)]
struct ByCanvasParams {
    session_id: String,
    canvas_id: String,
}

async fn get_item_by_canvas(
    State(m): State<AppState>,
    Query(p): Query<ByCanvasParams>,
) -> ApiResult<Option<LibraryItemSummary>> {
    let found = m
        .registry()
        .library
        .get_library_item_by_source_canvas(&p.session_id, &p.canvas_id)
        .await?;
    Ok(Json(found))
}

async fn get_item(
    State(m): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let detail = m.registry().library.get_library_item(&id).await?;
    let etag = format!(
        "\"v{}-{}\"",
        detail.summary.current_version, detail.summary.updated_at
    );
    if headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v == etag)
    {
        return Ok(StatusCode::NOT_MODIFIED.into_response());
    }
    let mut resp = Json(detail).into_response();
    if let Ok(val) = HeaderValue::from_str(&etag) {
        resp.headers_mut().insert(header::ETAG, val);
    }
    Ok(resp)
}

#[derive(Deserialize)]
struct CreateItemBody {
    section_id: Option<String>,
    notebook: Option<String>,
    section: Option<String>,
    parent_id: Option<String>,
    title: String,
    #[serde(default = "default_kind")]
    kind: String,
    #[serde(default)]
    content: String,
    #[serde(default)]
    pinned: bool,
    #[serde(default)]
    tags: Vec<String>,
    source_session_id: Option<String>,
    source_canvas_id: Option<String>,
    source_bot_id: Option<String>,
    #[serde(default)]
    summary: String,
    state_json: Option<String>,
}

fn default_kind() -> String {
    "markdown".into()
}

async fn create_item(
    State(m): State<AppState>,
    Json(body): Json<CreateItemBody>,
) -> ApiResult<LibraryItemDetail> {
    let section_id = if body
        .section_id
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty())
    {
        body.section_id
    } else if body.notebook.is_some() || body.section.is_some() {
        Some(
            m.registry()
                .library
                .ensure_notebook_and_section(body.notebook.as_deref(), body.section.as_deref())
                .await?,
        )
    } else {
        None
    };

    let created = m
        .registry()
        .library
        .create_library_item(CreateLibraryItemRequest {
            section_id,
            parent_id: body.parent_id,
            title: body.title,
            kind: body.kind,
            content: body.content,
            pinned: body.pinned,
            tags: body.tags,
            source_session_id: body.source_session_id,
            source_canvas_id: body.source_canvas_id,
            source_bot_id: body.source_bot_id,
            author_kind: "user".into(),
            summary: body.summary,
            state_json: body.state_json,
        })
        .await?;
    Ok(Json(created))
}

#[derive(Deserialize, Default)]
struct UpdateItemBody {
    section_id: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    parent_id: Option<Option<String>>,
    title: Option<String>,
    pinned: Option<bool>,
    tags: Option<Vec<String>>,
    sort_order: Option<i64>,
    content: Option<String>,
    patches: Option<Vec<LibraryPatch>>,
    append: Option<String>,
    prepend: Option<String>,
    base_version: Option<i64>,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    force_new_version: bool,
}

async fn update_item(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<UpdateItemBody>,
) -> ApiResult<LibraryItemDetail> {
    let updated = m
        .registry()
        .library
        .update_library_item(
            &id,
            UpdateLibraryItemRequest {
                section_id: body.section_id,
                parent_id: body.parent_id,
                title: body.title,
                pinned: body.pinned,
                tags: body.tags,
                sort_order: body.sort_order,
                content: body.content,
                patches: body.patches,
                append: body.append,
                prepend: body.prepend,
                base_version: body.base_version,
                author_kind: "user".into(),
                user_requested: true,
                session_id: None,
                summary: body.summary,
                force_new_version: body.force_new_version,
            },
        )
        .await?;
    Ok(Json(updated))
}

async fn delete_item(
    State(m): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    m.registry().library.delete_library_item(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn list_versions(
    State(m): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Vec<LibraryVersionMeta>> {
    Ok(Json(m.registry().library.list_library_versions(&id).await?))
}

async fn get_version(
    State(m): State<AppState>,
    Path((id, version)): Path<(String, i64)>,
) -> ApiResult<LibraryVersionDetail> {
    Ok(Json(
        m.registry()
            .library
            .get_library_version(&id, version)
            .await?,
    ))
}

async fn restore_version(
    State(m): State<AppState>,
    Path((id, version)): Path<(String, i64)>,
) -> ApiResult<LibraryItemDetail> {
    Ok(Json(
        m.registry()
            .library
            .restore_library_version(&id, version)
            .await?,
    ))
}

#[derive(Deserialize)]
struct SaveStateBody {
    state_json: String,
}

async fn save_item_state(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<SaveStateBody>,
) -> Result<StatusCode, ApiError> {
    m.registry()
        .library
        .save_library_item_state(&id, &body.state_json)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, Default)]
struct RecentCanvasesParams {
    #[serde(default)]
    limit: Option<usize>,
}

async fn list_recent_canvases(
    State(m): State<AppState>,
    Query(p): Query<RecentCanvasesParams>,
) -> ApiResult<Vec<RecentCanvasEntry>> {
    Ok(Json(
        m.registry()
            .library
            .list_recent_canvases(p.limit.unwrap_or(50))
            .await?,
    ))
}

#[derive(Deserialize)]
struct PromoteCanvasBody {
    session_id: String,
    canvas_id: String,
    section_id: Option<String>,
    notebook: Option<String>,
    section: Option<String>,
    title: Option<String>,
    #[serde(default)]
    state_json: Option<String>,
}

/// Promotes (or updates) a session canvas into the Library directly from persisted session history.
async fn promote_canvas(
    State(m): State<AppState>,
    Json(body): Json<PromoteCanvasBody>,
) -> ApiResult<LibraryItemDetail> {
    let stored = m.store().load_state(&body.session_id).await?;
    let versions = derive_versions(stored.state.messages());
    let latest = versions
        .into_iter()
        .rev()
        .find(|v| v.canvas_id == body.canvas_id)
        .ok_or_else(|| {
            ApiError::NotFound(format!(
                "canvas `{}` not found in session `{}`",
                body.canvas_id, body.session_id
            ))
        })?;

    let content = match latest.source {
        CanvasSource::Inline(s) => s,
        CanvasSource::LiveFile(live) => {
            let ws = m
                .session_workspace_set(&body.session_id)
                .await
                .ok()
                .flatten();
            let file =
                crate::canvas_file::read(ws.as_deref(), live.root.as_deref(), &live.path, None)
                    .await
                    .map_err(ApiError::BadRequest)?;
            file.content.unwrap_or_default()
        }
    };

    let title = body
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&latest.title)
        .to_string();

    if let Some(existing) = m
        .registry()
        .library
        .get_library_item_by_source_canvas(&body.session_id, &body.canvas_id)
        .await?
    {
        let updated = m
            .registry()
            .library
            .update_library_item(
                &existing.id,
                UpdateLibraryItemRequest {
                    title: Some(title),
                    content: Some(content),
                    author_kind: "user".into(),
                    user_requested: true,
                    session_id: Some(body.session_id.clone()),
                    summary: format!("Updated from canvas v{}", latest.version),
                    force_new_version: true,
                    ..Default::default()
                },
            )
            .await?;
        if let Some(state_json) = &body.state_json {
            let _ = m
                .registry()
                .library
                .save_library_item_state(&updated.summary.id, state_json)
                .await;
        }
        return Ok(Json(updated));
    }

    let section_id = if body
        .section_id
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty())
    {
        body.section_id
    } else if body.notebook.is_some() || body.section.is_some() {
        Some(
            m.registry()
                .library
                .ensure_notebook_and_section(body.notebook.as_deref(), body.section.as_deref())
                .await?,
        )
    } else {
        None
    };

    let bot_id = m
        .detail(&body.session_id)
        .await
        .ok()
        .and_then(|d| d.bot.map(|b| b.id));

    let created = m
        .registry()
        .library
        .create_library_item(CreateLibraryItemRequest {
            section_id,
            parent_id: None,
            title,
            kind: latest.kind,
            content,
            pinned: false,
            tags: vec![],
            source_session_id: Some(body.session_id),
            source_canvas_id: Some(body.canvas_id),
            source_bot_id: bot_id,
            author_kind: "user".into(),
            summary: format!("Saved from canvas v{}", latest.version),
            state_json: body.state_json,
        })
        .await?;
    Ok(Json(created))
}

/// Distinguishes omitted JSON field (`None`) from explicit `null` (`Some(None)`).
fn deserialize_double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Deserialize::deserialize(deserializer).map(Some)
}
