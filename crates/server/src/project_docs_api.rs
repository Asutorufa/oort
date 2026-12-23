//! REST API of a project's knowledge base (#109):
//!
//! - `GET    /api/projects/{id}/documents` — documents with status, usage and limits
//! - `POST   /api/projects/{id}/documents` — multipart upload (`files`), indexed in the background
//! - `POST   /api/projects/{id}/documents/notes` — a Markdown note written in the UI
//! - `POST   /api/projects/{id}/documents/search` — dry-run search for the "Test search" bar
//! - `GET    /api/projects/{id}/documents/{doc_id}/chunks` — preview of the indexed text
//! - `DELETE /api/projects/{id}/documents/{doc_id}` — remove (also cancels indexing)

use std::sync::Arc;

use axum::Router;
use axum::extract::multipart::{Multipart, MultipartError};
use axum::extract::{DefaultBodyLimit, Json, Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{delete, get, post};
use oort_project_docs::{DocLimits, Ingested, MAX_DOCUMENT_BYTES, Upload, ingest, limits};
use oort_storage::project_docs::{DocChunk, DocSearchHit, DocSearchQuery, ProjectDocument};
use serde::{Deserialize, Serialize};
use tokio::sync::OnceCell;

use crate::api::ApiError;
use crate::manager::SessionManager;

type AppState = Arc<SessionManager>;

/// Most files in one upload request.
const MAX_FILES_PER_UPLOAD: usize = 20;
/// Most characters of a note.
const MAX_NOTE_CHARS: usize = 1_000_000;
const MAX_PREVIEW_CHUNKS: i64 = 50;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/projects/{id}/documents",
            get(list_documents)
                .post(upload_documents)
                .layer(DefaultBodyLimit::max(MAX_DOCUMENT_BYTES * 2 + 1024 * 1024)),
        )
        .route("/projects/{id}/documents/notes", post(create_note))
        .route("/projects/{id}/documents/search", post(search_documents))
        .route(
            "/projects/{id}/documents/{doc_id}/chunks",
            get(document_chunks),
        )
        .route("/projects/{id}/documents/{doc_id}", delete(delete_document))
}

/// Documents left `indexing` by a previous run never finish: fail them once per process,
/// before this process starts indexing anything itself.
async fn recover_interrupted(mgr: &SessionManager) {
    static ONCE: OnceCell<()> = OnceCell::const_new();
    ONCE.get_or_init(|| async {
        match mgr
            .registry()
            .project_docs
            .fail_interrupted_project_documents("Indexing was interrupted; upload the file again.")
            .await
        {
            Ok(n) if n > 0 => tracing::info!(count = n, "marked interrupted project documents"),
            Ok(_) => {}
            Err(e) => tracing::warn!(error = %e, "recovering interrupted project documents"),
        }
    })
    .await;
}

#[derive(Debug, Serialize)]
pub struct DocumentUsage {
    pub bytes: i64,
    pub chunks: i64,
    pub documents: usize,
}

#[derive(Debug, Serialize)]
pub struct DocumentList {
    pub documents: Vec<ProjectDocument>,
    pub usage: DocumentUsage,
    pub limits: DocLimits,
}

#[derive(Debug, Serialize)]
pub struct UploadResult {
    /// New documents, still indexing.
    pub documents: Vec<ProjectDocument>,
    /// Files whose bytes were already in the project (the existing documents).
    pub duplicates: Vec<ProjectDocument>,
}

async fn list_documents(
    State(mgr): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<DocumentList>, ApiError> {
    recover_interrupted(&mgr).await;
    mgr.registry().projects.get_project(&id).await?;
    let documents = mgr
        .registry()
        .project_docs
        .list_project_documents(&id)
        .await?;
    let usage = DocumentUsage {
        bytes: documents.iter().map(|d| d.size_bytes).sum(),
        chunks: documents.iter().map(|d| d.chunk_count).sum(),
        documents: documents.len(),
    };
    Ok(Json(DocumentList {
        documents,
        usage,
        limits: limits(),
    }))
}

#[derive(Debug, Deserialize, Default)]
pub struct UploadParams {
    /// Accept files whose names look like secrets (`.env`, `*.pem`, `*.key`, …).
    #[serde(default)]
    allow_secrets: Option<String>,
}

fn bad_upload(e: MultipartError) -> ApiError {
    ApiError::BadRequest(format!("invalid upload: {}", e.body_text()))
}

async fn add_all(
    mgr: &SessionManager,
    project_id: &str,
    uploads: Vec<Upload>,
) -> Result<UploadResult, ApiError> {
    let store = mgr.registry().project_docs.clone();
    let mut out = UploadResult {
        documents: Vec::new(),
        duplicates: Vec::new(),
    };
    for upload in uploads {
        match ingest(store.clone(), project_id, upload).await? {
            Ingested::Started(doc, _task) => out.documents.push(doc),
            Ingested::Duplicate(doc) => out.duplicates.push(doc),
        }
    }
    Ok(out)
}

async fn upload_documents(
    State(mgr): State<AppState>,
    Path(id): Path<String>,
    Query(params): Query<UploadParams>,
    headers: HeaderMap,
    mut form: Multipart,
) -> Result<(StatusCode, Json<UploadResult>), ApiError> {
    // A multipart POST needs no CORS preflight, so refuse other sites explicitly.
    if headers
        .get("sec-fetch-site")
        .is_some_and(|v| v == "cross-site")
    {
        return Err(ApiError::BadRequest("cross-site upload refused".into()));
    }
    recover_interrupted(&mgr).await;
    mgr.registry().projects.get_project(&id).await?;
    let allow_secrets = params
        .allow_secrets
        .as_deref()
        .is_some_and(|v| matches!(v, "1" | "true" | "yes"));
    let mut uploads = Vec::new();
    while let Some(field) = form.next_field().await.map_err(bad_upload)? {
        if !matches!(field.name(), Some("file" | "files" | "files[]")) {
            continue;
        }
        if uploads.len() == MAX_FILES_PER_UPLOAD {
            return Err(ApiError::BadRequest(format!(
                "at most {MAX_FILES_PER_UPLOAD} files per upload"
            )));
        }
        let filename = field
            .file_name()
            .and_then(crate::attachments::clean_filename)
            .ok_or_else(|| ApiError::BadRequest("every file needs a filename".into()))?;
        if !allow_secrets && oort_project_docs::extract::looks_like_secret(&filename) {
            return Err(ApiError::Conflict(format!(
                "`{filename}` looks like a secrets file; confirm to upload it anyway"
            )));
        }
        let bytes = field.bytes().await.map_err(bad_upload)?.to_vec();
        uploads.push(Upload {
            filename,
            bytes,
            note_title: None,
        });
    }
    if uploads.is_empty() {
        return Err(ApiError::BadRequest("no `files` part in the upload".into()));
    }
    let res = add_all(&mgr, &id, uploads).await?;
    Ok((StatusCode::ACCEPTED, Json(res)))
}

#[derive(Debug, Deserialize)]
pub struct NoteInput {
    pub title: String,
    pub content: String,
}

/// A filesystem-safe `.md` name for a note title.
fn note_filename(title: &str) -> String {
    let mut slug = String::new();
    for c in title.trim().chars() {
        if c.is_alphanumeric() {
            slug.extend(c.to_lowercase());
        } else if !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
        if slug.chars().count() >= 80 {
            break;
        }
    }
    let slug = slug.trim_end_matches('-');
    format!("{}.md", if slug.is_empty() { "note" } else { slug })
}

async fn create_note(
    State(mgr): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<NoteInput>,
) -> Result<(StatusCode, Json<UploadResult>), ApiError> {
    recover_interrupted(&mgr).await;
    mgr.registry().projects.get_project(&id).await?;
    let title = req.title.trim();
    if title.is_empty() {
        return Err(ApiError::BadRequest("a note needs a title".into()));
    }
    if req.content.trim().is_empty() {
        return Err(ApiError::BadRequest("the note is empty".into()));
    }
    if req.content.chars().count() > MAX_NOTE_CHARS {
        return Err(ApiError::BadRequest(format!(
            "a note holds at most {MAX_NOTE_CHARS} characters"
        )));
    }
    let res = add_all(
        &mgr,
        &id,
        vec![Upload {
            filename: note_filename(title),
            bytes: req.content.into_bytes(),
            note_title: Some(title.to_string()),
        }],
    )
    .await?;
    Ok((StatusCode::ACCEPTED, Json(res)))
}

#[derive(Debug, Deserialize)]
pub struct SearchInput {
    pub query: String,
    #[serde(default)]
    pub document_id: Option<String>,
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Serialize)]
pub struct SearchResult {
    pub hits: Vec<DocSearchHit>,
}

async fn search_documents(
    State(mgr): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<SearchInput>,
) -> Result<Json<SearchResult>, ApiError> {
    mgr.registry().projects.get_project(&id).await?;
    let hits = mgr
        .registry()
        .project_docs
        .search_project_docs(&DocSearchQuery {
            project_id: id,
            query: req.query,
            document_id: req.document_id.filter(|d| !d.trim().is_empty()),
            limit: req.limit.unwrap_or(10),
        })
        .await?;
    Ok(Json(SearchResult { hits }))
}

#[derive(Debug, Deserialize, Default)]
pub struct ChunkParams {
    #[serde(default)]
    start: Option<i64>,
    #[serde(default)]
    count: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct ChunkPage {
    pub document: ProjectDocument,
    pub chunks: Vec<DocChunk>,
}

async fn document_chunks(
    State(mgr): State<AppState>,
    Path((id, doc_id)): Path<(String, String)>,
    Query(p): Query<ChunkParams>,
) -> Result<Json<ChunkPage>, ApiError> {
    let store = &mgr.registry().project_docs;
    let document = store.get_project_document(&id, &doc_id).await?;
    let chunks = store
        .read_project_doc_chunks(
            &id,
            &doc_id,
            p.start.unwrap_or(0),
            p.count.unwrap_or(20).clamp(1, MAX_PREVIEW_CHUNKS),
        )
        .await?;
    Ok(Json(ChunkPage { document, chunks }))
}

async fn delete_document(
    State(mgr): State<AppState>,
    Path((id, doc_id)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    mgr.registry()
        .project_docs
        .delete_project_document(&id, &doc_id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::note_filename;

    #[test]
    fn note_names_are_slugs() {
        assert_eq!(
            note_filename("Meeting Notes: 2026/12"),
            "meeting-notes-2026-12.md"
        );
        assert_eq!(note_filename("認証 メモ"), "認証-メモ.md");
        assert_eq!(note_filename("!!!"), "note.md");
    }
}
