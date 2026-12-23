//! Workspace workbench endpoints (#166) over [`oort_workbench`]: file explorer and editor,
//! Git source control and code navigation.
//!
//! What a chat adds to them stays here: its roots, plugins' language servers, the model that
//! writes commit messages and the sessions worktrees belong to.

use std::collections::HashMap;
use std::io;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{Json, Path as AxumPath, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use futures_util::TryStreamExt;
use oort_llm::{ChatRequest, Message, ThinkingConfig, collect_stream};
use oort_lsp::LspServerSpec;
use oort_workbench::lsp_target::PluginLsp;
use oort_workbench::worktrees::{GitWorktreesResponse, normalize_path_for_id};
use oort_workbench::{
    Workbench, WorkbenchRootsResponse, definition, files, git, git_history, lsp_features,
    lsp_target, navigation, transfer, worktrees,
};
use serde::Serialize;
use tokio_util::io::{ReaderStream, StreamReader};

use crate::api::ApiError;
use crate::manager::SessionManager;
use crate::registry::Registry;

type AppState = Arc<SessionManager>;
type ApiResult<T> = Result<Json<T>, ApiError>;

const COMMIT_MSG_SYSTEM: &str = "You write concise Git commit messages in Conventional Commits \
format (e.g., `feat(scope): summary`, `fix(scope): summary`, `refactor: summary`). Reply with \
ONLY the commit subject line (max 72 chars), no quotes, no backticks, no markdown fences, and \
no trailing period.";
const COMMIT_MSG_TIMEOUT: Duration = Duration::from_secs(20);

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/sessions/{id}/workspace/roots", get(list_roots))
        .route("/sessions/{id}/workspace/tree", get(list_tree))
        .route(
            "/sessions/{id}/workspace/file",
            get(read_file).put(write_file).post(create_file),
        )
        .route(
            "/sessions/{id}/workspace/definition",
            post(resolve_definition),
        )
        .route("/sessions/{id}/workspace/references", post(find_references))
        .route("/sessions/{id}/workspace/navigate", post(navigate))
        .route("/sessions/{id}/workspace/hover", post(hover))
        .route("/sessions/{id}/workspace/symbols", post(symbols))
        .route("/sessions/{id}/workspace/format", post(format_document))
        .route(
            "/sessions/{id}/workspace/rename-symbol",
            post(rename_symbol),
        )
        .route("/sessions/{id}/workspace/lsp/sync", post(sync))
        .route("/sessions/{id}/workspace/lsp/close", post(close))
        .route("/sessions/{id}/workspace/mkdir", post(mkdir))
        .route("/sessions/{id}/workspace/rename", post(rename_entry))
        .route("/sessions/{id}/workspace/copy", post(copy_entry))
        .route("/sessions/{id}/workspace/entry", delete(delete_entry))
        .route("/sessions/{id}/workspace/download", get(download_file))
        .route("/sessions/{id}/workspace/upload", post(upload_file))
        .route("/sessions/{id}/workspace/git/status", get(git_status))
        .route("/sessions/{id}/workspace/git/diff", get(git_diff))
        .route("/sessions/{id}/workspace/git/stage", post(git_stage))
        .route("/sessions/{id}/workspace/git/unstage", post(git_unstage))
        .route("/sessions/{id}/workspace/git/discard", post(git_discard))
        .route("/sessions/{id}/workspace/git/commit", post(git_commit))
        .route(
            "/sessions/{id}/workspace/git/commit-message",
            post(git_commit_message),
        )
        .route("/sessions/{id}/workspace/git/branches", get(git_branches))
        .route("/sessions/{id}/workspace/git/worktrees", get(git_worktrees))
        .route("/sessions/{id}/workspace/git/checkout", post(git_checkout))
        .route("/sessions/{id}/workspace/git/sync", post(git_sync))
        .route("/sessions/{id}/workspace/git/log", get(git_log))
        .route("/sessions/{id}/workspace/git/show", get(git_show))
        .route(
            "/sessions/{id}/workspace/git/commit-file-diff",
            get(git_commit_file_diff),
        )
        .route("/sessions/{id}/workspace/git/compare", get(git_compare))
}

async fn workbench(mgr: &AppState, id: &str) -> Result<Workbench, ApiError> {
    let registry = Arc::clone(mgr.registry());
    Ok(Workbench {
        roots: mgr.session_local_roots(id).await?,
        lsp: Arc::clone(mgr.lsp_pool()),
        find_language_server: Arc::new(move |ext| plugin_language_server(&registry, ext)),
    })
}

/// The language server an enabled, approved plugin declares for `ext`.
fn plugin_language_server(registry: &Registry, ext: &str) -> Option<PluginLsp> {
    if ext.is_empty() {
        return None;
    }
    for installed in registry.plugins.installed() {
        if !installed.active() {
            continue;
        }
        for ls in &installed.plugin.manifest.language_servers {
            if ls.handles_extension(ext) {
                return Some(PluginLsp {
                    name: ls.name.clone().unwrap_or_else(|| ls.id.clone()),
                    spec: LspServerSpec {
                        key: format!("{}:{}", installed.plugin.id(), ls.id),
                        command: ls.command.clone(),
                        args: ls.args.clone(),
                        env: ls.env.clone(),
                        language_id: ls.language_id.clone(),
                        root_markers: ls.root_markers.clone(),
                        initialization_options: ls.initialization_options.clone(),
                    },
                });
            }
        }
    }
    None
}

/// Handlers that only pass the request on: `module::name: Extractor<Request> => Response`.
macro_rules! endpoints {
    ($($module:ident::$name:ident: $extract:ident<$req:ty> => $out:ty;)*) => {$(
        async fn $name(
            State(mgr): State<AppState>,
            AxumPath(id): AxumPath<String>,
            $extract(req): $extract<$req>,
        ) -> ApiResult<$out> {
            let ws = workbench(&mgr, &id).await?;
            Ok(Json($module::$name(&ws, req).await?))
        }
    )*};
}

endpoints! {
    definition::resolve_definition: Json<lsp_target::NavRequest> => lsp_target::DefinitionResponse;
    files::list_tree: Query<files::TreeQuery> => files::TreeResponse;
    files::read_file: Query<files::FileQuery> => files::WorkbenchFileResponse;
    files::create_file: Json<files::CreateFileRequest> => files::WriteFileResponse;
    files::mkdir: Json<files::MkdirRequest> => files::OkPathResponse;
    files::rename_entry: Json<files::RenameRequest> => files::OkPathResponse;
    files::copy_entry: Json<files::RenameRequest> => files::OkPathResponse;
    files::delete_entry: Query<files::DeleteQuery> => files::OkPathResponse;
    git::git_status: Query<git::RootQuery> => git::GitStatusResponse;
    git::git_diff: Query<git::GitDiffQuery> => git::GitDiffResponse;
    git::git_stage: Json<git::GitStageRequest> => git::GitOkResponse;
    git::git_unstage: Json<git::GitStageRequest> => git::GitOkResponse;
    git::git_discard: Json<git::GitDiscardRequest> => git::GitOkResponse;
    git::git_commit: Json<git::GitCommitRequest> => git::GitCommitResponse;
    git::git_branches: Query<git::RootQuery> => git::GitBranchesResponse;
    git::git_checkout: Json<git::GitCheckoutRequest> => git::GitOkResponse;
    git::git_sync: Json<git::GitSyncRequest> => git::GitOkResponse;
    git_history::git_log: Query<git_history::GitLogQuery> => git_history::GitLogResponse;
    git_history::git_show: Query<git_history::GitShowQuery> => git_history::GitShowResponse;
    git_history::git_commit_file_diff: Query<git_history::GitCommitFileDiffQuery> => git_history::GitCommitFileDiffResponse;
    git_history::git_compare: Query<git_history::GitCompareQuery> => git_history::GitCompareResponse;
    lsp_features::close: Json<lsp_target::NavRequest> => lsp_features::ClosedResponse;
    lsp_features::hover: Json<lsp_target::NavRequest> => lsp_features::HoverResponse;
    lsp_features::symbols: Json<lsp_features::SymbolsRequest> => lsp_features::SymbolsResponse;
    lsp_features::format_document: Json<lsp_target::NavRequest> => lsp_features::FormatResponse;
    lsp_features::rename_symbol: Json<lsp_features::RenameSymbolRequest> => lsp_features::RenameSymbolResponse;
    navigation::find_references: Json<lsp_target::NavRequest> => lsp_target::DefinitionResponse;
    navigation::navigate: Json<navigation::NavigateRequest> => lsp_target::DefinitionResponse;
}

async fn list_roots(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<WorkbenchRootsResponse> {
    let ws = workbench(&mgr, &id).await?;
    Ok(Json(oort_workbench::list_roots(&ws).await))
}

async fn sync(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<lsp_features::SyncRequest>,
) -> ApiResult<lsp_features::SyncResponse> {
    let ws = workbench(&mgr, &id).await?;
    let closing = mgr.closing();
    Ok(Json(
        lsp_features::sync(&ws, req, closing.cancelled()).await?,
    ))
}

async fn write_file(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<files::WriteFileRequest>,
) -> Result<Response, ApiError> {
    let ws = workbench(&mgr, &id).await?;
    match files::write_file(&ws, req).await {
        Ok(res) => Ok(Json(res).into_response()),
        Err(files::WriteError::Conflict {
            current_etag,
            current_content,
            mtime_ms,
        }) => Ok((
            StatusCode::CONFLICT,
            Json(serde_json::json!({
                "error": "file was modified externally; reload or compare before saving",
                "conflict": {
                    "current_etag": current_etag,
                    "current_content": current_content,
                    "mtime_ms": mtime_ms,
                }
            })),
        )
            .into_response()),
        Err(files::WriteError::Other(err)) => Err(err.into()),
    }
}

// ----- download and upload -------------------------------------------------------------------

async fn download_file(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<transfer::TransferQuery>,
) -> Result<Response, ApiError> {
    let ws = workbench(&mgr, &id).await?;
    let file = transfer::download(&ws, q).await?;
    let mut res = Response::new(Body::from_stream(ReaderStream::new(file.reader)));
    let headers = res.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(file.size));
    if let Ok(v) = HeaderValue::from_str(&content_disposition(&file.filename)) {
        headers.insert(header::CONTENT_DISPOSITION, v);
    }
    Ok(res)
}

/// `attachment` with an ASCII fallback name and the exact UTF-8 name (RFC 6266 / 5987).
fn content_disposition(name: &str) -> String {
    let fallback: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_graphic() && c != '"' && c != '\\' || c == ' ' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut encoded = String::with_capacity(name.len());
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&b) {
            encoded.push(b as char);
        } else {
            encoded.push_str(&format!("%{b:02X}"));
        }
    }
    format!("attachment; filename=\"{fallback}\"; filename*=UTF-8''{encoded}")
}

/// Takes the raw request body (`application/octet-stream`, target in the query string).
async fn upload_file(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<transfer::TransferQuery>,
    headers: HeaderMap,
    body: Body,
) -> ApiResult<files::WriteFileResponse> {
    let ws = workbench(&mgr, &id).await?;
    let target = transfer::upload_target(&ws, q).await?;
    let size = declared_length(&headers)?;
    let limit = mgr.registry().workspace_upload_max_bytes;
    if size > limit {
        return Err(ApiError::BadRequest(format!(
            "uploaded file ({size} bytes) exceeds the {limit}-byte limit (--workspace-upload-max-bytes)"
        )));
    }
    let stream = body.into_data_stream().map_err(io::Error::other);
    Ok(Json(
        target.write(&ws, size, StreamReader::new(stream)).await?,
    ))
}

/// The upload's byte size from `Content-Length` (required: it bounds the stream and lets an
/// interrupted transfer be told apart from a complete one).
fn declared_length(headers: &HeaderMap) -> Result<u64, ApiError> {
    headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok())
        .ok_or_else(|| {
            ApiError::BadRequest("upload requires a Content-Length header (raw file body)".into())
        })
}

// ----- commit messages -----------------------------------------------------------------------

#[derive(Debug, Serialize)]
struct CommitMessageResponse {
    message: String,
    source: &'static str,
}

async fn git_commit_message(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(q): Json<git::RootQuery>,
) -> ApiResult<CommitMessageResponse> {
    let ws = workbench(&mgr, &id).await?;
    let changes = git::commit_diff(&ws, q).await?;
    let snippet: String = changes.diff.chars().take(6000).collect();
    if let Ok((model, model_id)) = mgr.side_ask_model(&id).await {
        let user_prompt = format!("Diff summary:\n{}\nDiff:\n{snippet}", changes.stat);
        let mut request = ChatRequest::new(vec![Message::user(user_prompt)])
            .with_model(model_id)
            .with_system(COMMIT_MSG_SYSTEM)
            .with_max_tokens(256);
        request.thinking = Some(ThinkingConfig::disabled());
        if let Ok(Ok(stream)) =
            tokio::time::timeout(COMMIT_MSG_TIMEOUT, model.stream(request)).await
            && let Ok(Ok(resp)) =
                tokio::time::timeout(COMMIT_MSG_TIMEOUT, collect_stream(stream)).await
        {
            let text = resp
                .content
                .lines()
                .next()
                .unwrap_or_default()
                .trim()
                .trim_matches(['"', '\'', '`'])
                .trim_end_matches('.')
                .to_string();
            if !text.is_empty() {
                return Ok(Json(CommitMessageResponse {
                    message: text,
                    source: "ai",
                }));
            }
        }
    }

    // Deterministic fallback when no LLM is available.
    Ok(Json(CommitMessageResponse {
        message: changes.fallback_message(),
        source: "fallback",
    }))
}

// ----- worktrees -----------------------------------------------------------------------------

/// A chat that works in a worktree.
struct OortLink {
    session_id: String,
    title: Option<String>,
    running: bool,
    base_ref: String,
}

/// Oort-managed worktrees by normalized path.
async fn worktree_links(mgr: &AppState) -> HashMap<String, OortLink> {
    let mut links = HashMap::new();
    let (Ok(rows), Ok(sessions)) = (
        mgr.registry().worktrees.list_worktrees().await,
        mgr.list().await,
    ) else {
        return links;
    };
    let session_by_id: HashMap<&str, (&str, bool)> = sessions
        .iter()
        .map(|s| (s.meta.id.as_str(), (s.meta.title.as_str(), s.active)))
        .collect();
    for row in rows {
        if row.status != "active" {
            continue;
        }
        let norm = normalize_path_for_id(&row.worktree_path, false);
        let (title, creator_running) = session_by_id
            .get(row.session_id.as_str())
            .map(|(t, active)| (Some((*t).to_string()), *active))
            .unwrap_or((None, false));
        // Also check if any forked/subagent session attached to this worktree is running.
        let running = creator_running
            || mgr
                .registry()
                .worktrees
                .worktree_sessions(&row.id)
                .await
                .unwrap_or_default()
                .iter()
                .any(|sid| {
                    session_by_id
                        .get(sid.as_str())
                        .is_some_and(|(_, active)| *active)
                });
        links.entry(norm).or_insert(OortLink {
            session_id: row.session_id,
            title,
            running,
            base_ref: row.base_ref,
        });
    }
    links
}

async fn git_worktrees(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<worktrees::WorktreesQuery>,
) -> ApiResult<GitWorktreesResponse> {
    let ws = workbench(&mgr, &id).await?;
    let mut found = worktrees::git_worktrees(&ws, q).await?;
    let local = ws
        .roots
        .iter()
        .any(|r| r.alias == found.root && r.ssh.is_none());
    if local && !found.worktrees.is_empty() {
        let mut links = worktree_links(&mgr).await;
        for wt in &mut found.worktrees {
            if let Some(link) = links.remove(&wt.path) {
                wt.oort_session_id = Some(link.session_id);
                wt.oort_session_title = link.title;
                wt.oort_session_running = link.running;
                wt.base_ref = Some(link.base_ref);
            }
        }
    }
    Ok(Json(found))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_disposition_escapes_names() {
        assert_eq!(
            content_disposition("a b.txt"),
            "attachment; filename=\"a b.txt\"; filename*=UTF-8''a%20b.txt"
        );
        assert_eq!(
            content_disposition("報告\".pdf"),
            "attachment; filename=\"___.pdf\"; filename*=UTF-8''%E5%A0%B1%E5%91%8A%22.pdf"
        );
    }
}
