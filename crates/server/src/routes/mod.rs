//! HTTP routes.

use std::convert::Infallible;
use std::path::Path as FsPath;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Extension, Json, Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::routing::{get, post};
use futures_util::{Stream, StreamExt};
use serde::de::DeserializeOwned;
use tokio::sync::broadcast::error::RecvError;
use tokio_util::sync::CancellationToken;
use tower_http::CompressionLevel;
use tower_http::compression::CompressionLayer;
use tower_http::compression::predicate::{DefaultPredicate, NotForContentType, Predicate};
use tower_http::trace::TraceLayer;

use crate::api::{
    ApiError, CreateSessionRequest, EditMessageRequest, Envelope, ForkSessionRequest, InputRequest,
    PatchSessionRequest, RegenerateMessageRequest, SessionBranchesResponse, SessionDetail,
    SessionExport, SessionSearchResult, SessionSummary, SwitchBranchRequest,
};
use crate::listener::ConnectionScheme;
use crate::manager::SessionManager;

pub(super) type AppState = Arc<SessionManager>;
pub(super) type ApiResult<T> = Result<Json<T>, ApiError>;

/// `web_dist` serves the UI from that folder; `None` uses the embedded UI if built in.
pub fn router(manager: Arc<SessionManager>, web_dist: Option<&FsPath>) -> Router {
    manager.init_terminals();
    manager.init_plugin_events();
    crate::mcp_skills::init(manager.registry());
    let api = Router::new()
        .route("/health", get(health))
        .route("/sessions", get(list_sessions).post(create_session))
        .route("/sessions/search", get(search_sessions))
        .route(
            "/sessions/{id}",
            get(get_session).patch(patch_session).delete(delete_session),
        )
        .route("/sessions/{id}/events", get(session_events))
        .route("/sessions/{id}/messages", get(session_messages))
        .route(
            "/sessions/{id}/tool-outputs/{output_id}",
            get(session_tool_output),
        )
        .route("/sessions/{id}/input", post(session_input))
        .route("/sessions/{id}/cancel", post(cancel_session))
        .route("/sessions/{id}/retry", post(retry_session))
        .route(
            "/sessions/{id}/acp/disconnect",
            post(disconnect_acp_session),
        )
        .route("/sessions/{id}/acp/goal", post(control_acp_goal))
        .route("/sessions/{id}/title/regenerate", post(regenerate_title))
        .route("/sessions/{id}/refresh-prefix", post(refresh_prefix))
        .route("/sessions/{id}/export", get(export_session))
        .route("/sessions/{id}/children", get(session_children))
        .route("/sessions/{id}/fork", post(fork_session))
        .route(
            "/sessions/{id}/messages/{seq}/edit",
            post(edit_session_message),
        )
        .route(
            "/sessions/{id}/messages/{seq}/regenerate",
            post(regenerate_session_message),
        )
        .route("/sessions/{id}/branches", get(get_session_branches))
        .route(
            "/sessions/{id}/branches/switch",
            post(switch_session_branch),
        )
        .route("/sessions/{id}/files", get(session_files))
        .route(
            "/sessions/{id}/context-providers",
            get(session_context_providers),
        )
        .route(
            "/sessions/{id}/context/resolve",
            post(resolve_session_context),
        )
        .route("/commands", get(list_commands))
        .route("/commands/run", post(run_command))
        .route("/memories", get(search_memories).post(create_memory))
        .route(
            "/memories/{id}",
            get(get_memory).put(update_memory).delete(delete_memory),
        )
        .route("/providers", get(list_providers).post(create_provider))
        .route("/providers/test", post(test_new_provider))
        .route("/providers/models", post(models_new_provider))
        .route(
            "/providers/{id}",
            get(get_provider)
                .put(update_provider)
                .delete(delete_provider),
        )
        .route("/providers/{id}/test", post(test_provider))
        .route("/providers/{id}/models", post(provider_models))
        .route("/mcp-servers", get(list_mcp).post(create_mcp))
        .route("/mcp-servers/test", post(test_new_mcp))
        .route(
            "/mcp-servers/{id}",
            get(get_mcp).put(update_mcp).delete(delete_mcp),
        )
        .route("/mcp-servers/{id}/test", post(test_mcp))
        .route("/mcp-servers/{id}/tools/call", post(call_mcp_tool))
        .route("/presets", get(list_presets).post(create_preset))
        .route(
            "/presets/{id}",
            get(get_preset).put(update_preset).delete(delete_preset),
        )
        .route("/mcp-servers/{id}/oauth", get(oauth_status))
        .route("/mcp-servers/{id}/oauth/start", post(oauth_start))
        .route("/mcp-servers/{id}/oauth/disconnect", post(oauth_disconnect))
        .route("/mcp/oauth/callback", get(oauth_callback))
        .route("/skills", get(list_skills).post(create_skill))
        .route("/skills/reload", post(reload_skills))
        .route(
            "/skills/settings",
            get(get_skill_settings).put(put_skill_settings),
        )
        .route("/skills/{id}/versions", get(list_skill_versions))
        .route(
            "/skills/{id}/versions/{version}/restore",
            post(restore_skill_version),
        )
        .route(
            "/skills/{id}",
            get(get_skill).put(update_skill).delete(delete_skill),
        );
    let api = api
        .merge(crate::acp::api::routes())
        .merge(crate::analytics_api::routes())
        .merge(crate::approval_api::routes())
        .merge(crate::attachments::routes())
        .merge(crate::audio_api::routes())
        .merge(crate::automation::routes())
        .merge(crate::backup_api::routes())
        .merge(crate::canvas_file::routes())
        .merge(crate::canvas_preview::routes())
        .merge(crate::openrouter_api::routes())
        .merge(crate::web_search_api::routes())
        .merge(crate::apps_preflight::routes())
        .merge(crate::channels::routes())
        .merge(crate::desktop_api::routes())
        .merge(crate::elicitation::routes())
        .merge(crate::mcp_skills::routes())
        .merge(crate::fs_api::routes())
        .merge(crate::handoff::routes())
        .merge(crate::mission_control::routes())
        .merge(crate::plan_mode::routes())
        .merge(crate::plugins::api::routes())
        .merge(crate::project_docs::api::routes())
        .merge(crate::projects_api::routes())
        .merge(crate::sandbox_api::routes())
        .merge(crate::session_mentions::routes())
        .merge(crate::side_ask::routes())
        .merge(crate::ssh_api::routes())
        .merge(crate::stickers::api::routes())
        .merge(crate::terminal::routes())
        .merge(crate::workspace_obs::routes())
        .merge(crate::workspace_wb::routes())
        .merge(crate::worktree_api::routes());
    let app = Router::new()
        .nest("/api", api)
        .with_state(manager)
        .layer(TraceLayer::new_for_http());
    crate::web::mount(app, web_dist).layer(compression())
}

/// Compresses the UI and the JSON responses. The default predicate leaves event streams alone
/// (a compressor would hold events back), as well as images and tiny bodies.
pub(super) fn compression() -> CompressionLayer<impl Predicate> {
    CompressionLayer::new()
        // Done per request: the highest levels, brotli's default among them, are too slow.
        .quality(CompressionLevel::Precise(5))
        // WOFF fonts are compressed already.
        // Media is compressed already, and is served in byte ranges.
        .compress_when(
            DefaultPredicate::new()
                .and(NotForContentType::const_new("font/woff"))
                .and(NotForContentType::const_new("audio/"))
                .and(NotForContentType::const_new("video/")),
        )
}

/// An optional JSON body (empty body → `T::default()`).
pub(crate) fn optional_body<T: DeserializeOwned + Default>(body: &Bytes) -> Result<T, ApiError> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(T::default());
    }
    serde_json::from_slice(body).map_err(|e| ApiError::BadRequest(format!("invalid JSON: {e}")))
}

pub(super) async fn health() -> Json<serde_json::Value> {
    Json(serde_json::json!({ "status": "ok" }))
}

// ----- sessions ------------------------------------------------------------------------------

#[derive(serde::Deserialize, Default)]
pub(super) struct SessionListParams {
    /// Only the archived sessions.
    #[serde(default)]
    archived: bool,
    /// Archived sessions along with the others.
    #[serde(default)]
    include_archived: bool,
    /// Optional substring filter on title/id (#113).
    #[serde(default)]
    q: Option<String>,
    /// Optional project_id to prioritize matching project sessions first (#113).
    #[serde(default)]
    project_id: Option<String>,
    /// Optional maximum number of sessions to return.
    #[serde(default)]
    limit: Option<usize>,
}

/// Archived sessions are left out unless asked for.
pub(super) async fn list_sessions(
    State(m): State<AppState>,
    axum::extract::Query(p): axum::extract::Query<SessionListParams>,
) -> ApiResult<Vec<SessionSummary>> {
    let mut list = m.list().await?;
    if !p.include_archived {
        list.retain(|s| s.meta.archived == p.archived);
    }
    if let Some(q) = p.q.as_deref().map(str::trim).filter(|q| !q.is_empty()) {
        let needle = q.to_ascii_lowercase();
        list.retain(|s| {
            s.meta.title.to_ascii_lowercase().contains(&needle)
                || s.meta.id.to_ascii_lowercase().contains(&needle)
        });
    }
    if let Some(pid) = p.project_id.as_deref().filter(|s| !s.is_empty()) {
        list.sort_by(|a, b| {
            let a_same = a.meta.lineage.project_id.as_deref() == Some(pid);
            let b_same = b.meta.lineage.project_id.as_deref() == Some(pid);
            b_same
                .cmp(&a_same)
                .then_with(|| b.meta.updated_at.cmp(&a.meta.updated_at))
        });
    }
    if let Some(limit) = p.limit {
        list.truncate(limit.clamp(1, 200));
    }
    Ok(Json(list))
}

#[derive(serde::Deserialize, Default)]
pub(super) struct SessionSearchParams {
    #[serde(default)]
    q: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

pub(super) async fn search_sessions(
    State(m): State<AppState>,
    axum::extract::Query(p): axum::extract::Query<SessionSearchParams>,
) -> ApiResult<Vec<SessionSearchResult>> {
    let q = p.q.unwrap_or_default();
    let limit = p.limit.unwrap_or(50);
    Ok(Json(m.search(&q, limit).await?))
}

pub(super) async fn fork_session(
    State(m): State<AppState>,
    Path(id): Path<String>,
    body: Bytes,
) -> ApiResult<SessionDetail> {
    let req: ForkSessionRequest = optional_body(&body)?;
    let new_id = m.fork(&id, req).await?;
    Ok(Json(m.detail(&new_id).await?))
}

pub(super) async fn edit_session_message(
    State(m): State<AppState>,
    Path((id, seq)): Path<(String, usize)>,
    Json(req): Json<EditMessageRequest>,
) -> ApiResult<SessionDetail> {
    let new_id = m.edit_message(&id, seq, req).await?;
    Ok(Json(m.detail(&new_id).await?))
}

pub(super) async fn regenerate_session_message(
    State(m): State<AppState>,
    Path((id, seq)): Path<(String, usize)>,
    body: Bytes,
) -> ApiResult<SessionDetail> {
    let req: RegenerateMessageRequest = optional_body(&body)?;
    let new_id = m.regenerate_message(&id, seq, req).await?;
    Ok(Json(m.detail(&new_id).await?))
}

pub(super) async fn get_session_branches(
    State(m): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<SessionBranchesResponse> {
    Ok(Json(m.branches(&id).await?))
}

pub(super) async fn switch_session_branch(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<SwitchBranchRequest>,
) -> ApiResult<SessionDetail> {
    Ok(Json(m.switch_branch(&id, &req.target_session_id).await?))
}

pub(super) async fn create_session(
    State(m): State<AppState>,
    Json(req): Json<CreateSessionRequest>,
) -> ApiResult<SessionDetail> {
    let id = m.create(req).await?;
    Ok(Json(m.detail(&id).await?))
}

pub(super) async fn session_tool_output(
    State(m): State<AppState>,
    Path((id, output_id)): Path<(String, String)>,
) -> ApiResult<crate::api::ToolOutputView> {
    Ok(Json(m.tool_output(&id, &output_id).await?))
}

#[derive(serde::Deserialize)]
pub(super) struct DetailParams {
    tail: Option<usize>,
    since: Option<usize>,
}

pub(super) async fn get_session(
    State(m): State<AppState>,
    Path(id): Path<String>,
    axum::extract::Query(p): axum::extract::Query<DetailParams>,
) -> ApiResult<SessionDetail> {
    Ok(Json(m.detail_window(&id, p.tail, p.since).await?))
}

#[derive(serde::Deserialize)]
pub(super) struct PageParams {
    before_seq: Option<usize>,
    limit: Option<usize>,
}

pub(super) async fn session_messages(
    State(m): State<AppState>,
    Path(id): Path<String>,
    axum::extract::Query(p): axum::extract::Query<PageParams>,
) -> ApiResult<crate::api::MessagePage> {
    Ok(Json(
        m.messages(&id, p.before_seq, p.limit.unwrap_or(50)).await?,
    ))
}

pub(super) async fn patch_session(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<PatchSessionRequest>,
) -> ApiResult<SessionDetail> {
    m.patch(&id, req).await?;
    Ok(Json(m.detail(&id).await?))
}

pub(super) async fn regenerate_title(
    State(m): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<SessionDetail> {
    m.regenerate_title(&id).await?;
    Ok(Json(m.detail(&id).await?))
}

/// "Refresh tools & prompt": rebuilds an idle session's frozen prefix.
pub(super) async fn refresh_prefix(
    State(m): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<crate::manager::RefreshPrefixResponse> {
    let changes = m.refresh_prefix(&id).await?;
    Ok(Json(crate::manager::RefreshPrefixResponse {
        changes,
        detail: m.detail(&id).await?,
    }))
}

pub(super) async fn delete_session(
    State(m): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    m.delete(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, serde::Deserialize)]
pub(super) struct ExportParams {
    /// `json` (default) or `md`.
    #[serde(default)]
    format: Option<String>,
    #[serde(default)]
    include_thinking: bool,
    #[serde(default)]
    include_tools: bool,
}

/// `?format=json` (default): the debug export. `?format=md`: clean Markdown. Both download as
/// a file named after the title.
pub(super) async fn export_session(
    State(m): State<AppState>,
    Path(id): Path<String>,
    axum::extract::Query(p): axum::extract::Query<ExportParams>,
) -> Result<axum::response::Response, ApiError> {
    use crate::export_md::{content_disposition, file_stem};
    use axum::http::header;
    use axum::response::IntoResponse;
    match p.format.as_deref().unwrap_or("json") {
        "md" | "markdown" => {
            let (name, md) = m
                .export_markdown(
                    &id,
                    crate::export_md::MarkdownOptions {
                        include_thinking: p.include_thinking,
                        include_tools: p.include_tools,
                    },
                )
                .await?;
            Ok((
                [
                    (
                        header::CONTENT_TYPE,
                        "text/markdown; charset=utf-8".to_string(),
                    ),
                    (header::CONTENT_DISPOSITION, content_disposition(&name)),
                ],
                md,
            )
                .into_response())
        }
        "json" => {
            let export: SessionExport = m.export(&id).await?;
            let name = format!("{}.json", file_stem(&export.meta.title));
            Ok((
                [(header::CONTENT_DISPOSITION, content_disposition(&name))],
                Json(export),
            )
                .into_response())
        }
        other => Err(ApiError::BadRequest(format!(
            "unknown export format `{other}` (use md or json)"
        ))),
    }
}

pub(super) async fn session_input(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Json(input): Json<InputRequest>,
) -> Result<StatusCode, ApiError> {
    m.input(&id, input).await?;
    Ok(StatusCode::ACCEPTED)
}

pub(super) async fn retry_session(
    State(m): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    m.retry(&id).await?;
    Ok(StatusCode::ACCEPTED)
}

pub(super) async fn cancel_session(
    State(m): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    Ok(if m.cancel(&id).await? {
        StatusCode::ACCEPTED
    } else {
        StatusCode::NO_CONTENT
    })
}

pub(super) async fn disconnect_acp_session(
    State(m): State<AppState>,
    Path(id): Path<String>,
    body: Bytes,
) -> ApiResult<SessionDetail> {
    let req: crate::manager::DisconnectAcpRequest = optional_body(&body)?;
    m.disconnect_acp(&id, req.force).await?;
    Ok(Json(m.detail(&id).await?))
}

pub(super) async fn control_acp_goal(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Json(action): Json<crate::external_agent::driver::GoalAction>,
) -> ApiResult<SessionDetail> {
    m.control_acp_goal(&id, action).await?;
    Ok(Json(m.detail(&id).await?))
}

pub(super) fn sse_event(env: &Envelope, boot: &str) -> Event {
    let mut ev = Event::default().json_data(env).unwrap_or_default();
    if let Some(seq) = env.seq() {
        ev = ev.id(format!("{boot}:{seq}"));
    }
    ev
}

/// `hello`, then missed events (when `Last-Event-ID` could be resumed), then live events.
/// `data:` is an [`Envelope`] JSON; `id:` is `{boot}:{seq}`.
pub(super) async fn session_events(
    State(m): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, ApiError> {
    let last = headers.get("last-event-id").and_then(|v| v.to_str().ok());
    let stream = m.subscribe(&id, last).await?;
    let boot = m.boot().to_string();
    let closing: CancellationToken = m.closing();

    let head: Vec<Envelope> = std::iter::once(stream.hello).chain(stream.replay).collect();
    let tail = futures_util::stream::unfold(Some(stream.rx), |rx| async move {
        let mut rx = rx?;
        let env = match rx.recv().await {
            Ok(env) => env,
            Err(RecvError::Lagged(skipped)) => Envelope::Lagged { skipped },
            Err(RecvError::Closed) => return None,
        };
        // A deleted session's stream ends after telling the client.
        let next = (!matches!(env, Envelope::Deleted { .. })).then_some(rx);
        Some((env, next))
    });
    let events = futures_util::stream::iter(head)
        .chain(tail)
        .map(move |env| Ok(sse_event(&env, &boot)))
        // Long-lived streams would otherwise block the server's graceful shutdown forever.
        .take_until(closing.cancelled_owned());
    Ok(Sse::new(events).keep_alive(KeepAlive::default()))
}

// ----- providers -----------------------------------------------------------------------------

mod config;
use config::*;
mod memories;
use memories::*;
