//! Project-level persistent documents and FTS5 knowledge base (#109).
//!
//! Documents are uploaded once per project, extracted and chunked in the background and
//! indexed by `oort-storage`. Sessions of the project get a compact manifest inside
//! `<project>` (frozen at creation, so the prompt prefix stays cacheable) and two read-only
//! tools, `search_project_docs` and `read_project_doc`, to fetch excerpts on demand.

pub mod api;
pub mod chunk;
pub mod extract;
pub mod tools;

use std::sync::Arc;

use oort_storage::project_docs::{NewProjectDocument, ProjectDocStore, ProjectDocument};
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::api::ApiError;

/// Largest single upload.
pub const MAX_DOCUMENT_BYTES: usize = 25 * 1024 * 1024;
/// Total size of the documents of one project, keeping `oort.db` fast.
pub const MAX_PROJECT_BYTES: i64 = 100 * 1024 * 1024;
/// Most extracted characters indexed for one document.
pub const MAX_DOCUMENT_CHARS: usize = 4_000_000;
/// Most documents listed in the `<project>` manifest.
pub const MAX_MANIFEST_DOCS: usize = 50;
/// Most characters of a document inlined by an `@doc` mention in a session without the tools.
const MAX_INLINE_DOC_CHARS: usize = 48 * 1024;
/// Most section locators listed by an `@doc` mention.
const MAX_OUTLINE_LOCATORS: usize = 30;

/// The project a session's knowledge tools search.
#[derive(Clone)]
pub struct ProjectDocsScope {
    pub store: Arc<dyn ProjectDocStore>,
    pub project_id: String,
}

/// Limits shown in the Knowledge Base UI.
#[derive(Debug, Clone, Serialize)]
pub struct DocLimits {
    pub max_document_bytes: usize,
    pub max_project_bytes: i64,
}

pub fn limits() -> DocLimits {
    DocLimits {
        max_document_bytes: MAX_DOCUMENT_BYTES,
        max_project_bytes: MAX_PROJECT_BYTES,
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The result of one upload.
pub enum Ingested {
    /// A new document, indexing in the background (awaitable in tests).
    Started(ProjectDocument, tokio::task::JoinHandle<()>),
    /// The same bytes were uploaded to this project before.
    Duplicate(ProjectDocument),
}

/// What is being added: an uploaded file or a note written in the UI.
pub struct Upload {
    pub filename: String,
    pub bytes: Vec<u8>,
    /// Set for notes (`kind = note`, title as typed).
    pub note_title: Option<String>,
}

/// Records a document and indexes it in the background; duplicates (same SHA-256 in the
/// project) are returned as they are.
pub async fn ingest(
    store: Arc<dyn ProjectDocStore>,
    project_id: &str,
    upload: Upload,
) -> Result<Ingested, ApiError> {
    let filename = upload.filename.trim().to_string();
    if filename.is_empty() || filename.len() > 255 {
        return Err(ApiError::BadRequest(
            "a document needs a filename of at most 255 bytes".into(),
        ));
    }
    if upload.bytes.is_empty() {
        return Err(ApiError::BadRequest(format!("`{filename}` is empty")));
    }
    if upload.bytes.len() > MAX_DOCUMENT_BYTES {
        return Err(ApiError::BadRequest(format!(
            "`{filename}` is larger than {} MB",
            MAX_DOCUMENT_BYTES / (1024 * 1024)
        )));
    }
    let sha = sha256_hex(&upload.bytes);
    if let Some(existing) = store.find_project_document_by_sha(project_id, &sha).await? {
        return Ok(Ingested::Duplicate(existing));
    }
    let used: i64 = store
        .list_project_documents(project_id)
        .await?
        .iter()
        .map(|d| d.size_bytes)
        .sum();
    if used + upload.bytes.len() as i64 > MAX_PROJECT_BYTES {
        return Err(ApiError::BadRequest(format!(
            "the project's knowledge base is limited to {} MB",
            MAX_PROJECT_BYTES / (1024 * 1024)
        )));
    }
    let (kind, mime) = extract::classify(&filename);
    let is_note = upload.note_title.is_some();
    let doc = store
        .create_project_document(NewProjectDocument {
            project_id: project_id.to_string(),
            filename: filename.clone(),
            title: upload
                .note_title
                .clone()
                .unwrap_or_else(|| filename.clone()),
            mime_type: mime.into(),
            kind: if is_note { "note" } else { kind }.into(),
            sha256: sha,
            size_bytes: upload.bytes.len() as i64,
        })
        .await?;
    let id = doc.id.clone();
    let bytes = upload.bytes;
    let note_title = upload.note_title;
    let task = tokio::spawn(async move {
        let fname = filename.clone();
        let res = tokio::task::spawn_blocking(move || index_bytes(&fname, &bytes))
            .await
            .unwrap_or_else(|e| Err(format!("indexing failed: {e}")));
        let outcome = match res {
            Ok((title, chunks)) => {
                let title = note_title.unwrap_or(title);
                store
                    .finish_project_document(&id, &title, chunks)
                    .await
                    .map(|_| ())
            }
            Err(msg) => store.fail_project_document(&id, &msg).await,
        };
        // NotFound: the document was deleted (cancelled) while indexing.
        if let Err(e) = outcome
            && !matches!(e, oort_agent::StoreError::NotFound(_))
        {
            tracing::warn!(document = %id, file = %filename, error = %e, "indexing a project document failed");
        }
    });
    Ok(Ingested::Started(doc, task))
}

/// Extracts and chunks a file: `(title, chunks)`.
fn index_bytes(
    filename: &str,
    bytes: &[u8],
) -> Result<(String, Vec<oort_storage::project_docs::NewDocChunk>), String> {
    let extracted = extract::extract(filename, bytes)?;
    let chars: usize = extracted
        .sections
        .iter()
        .map(|s| s.text.chars().count())
        .sum();
    if chars > MAX_DOCUMENT_CHARS {
        return Err(format!(
            "the document has {chars} characters of text; at most {MAX_DOCUMENT_CHARS} are indexed"
        ));
    }
    let chunks = chunk::chunk_sections(&extracted.sections);
    if chunks.is_empty() {
        return Err("the document has no text".into());
    }
    Ok((extracted.title, chunks))
}

fn attr(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The `<documents>` manifest put inside `<project>`: ready documents only, no contents.
pub fn manifest_section(docs: &[ProjectDocument]) -> Option<String> {
    let ready: Vec<&ProjectDocument> = docs.iter().filter(|d| d.is_ready()).collect();
    if ready.is_empty() {
        return None;
    }
    let mut out = String::from("<documents>\n");
    for d in ready.iter().take(MAX_MANIFEST_DOCS) {
        let title = if d.title != d.filename {
            format!(" \"{}\"", d.title.replace('\n', " "))
        } else {
            String::new()
        };
        out.push_str(&format!(
            "- {} · {}{} ({}, {} chunks)\n",
            d.id, d.filename, title, d.kind, d.chunk_count
        ));
    }
    if ready.len() > MAX_MANIFEST_DOCS {
        out.push_str(&format!(
            "- … and {} more (find them with {})\n",
            ready.len() - MAX_MANIFEST_DOCS,
            tools::SEARCH_PROJECT_DOCS
        ));
    }
    out.push_str("</documents>\n");
    out.push_str(&format!(
        "These project reference documents are not in the workspace. Search them with `{}` and \
         read excerpts with `{}` instead of guessing their contents; cite the filename and \
         locator you used.\n",
        tools::SEARCH_PROJECT_DOCS,
        tools::READ_PROJECT_DOC
    ));
    Some(out)
}

/// Finds a ready document by id or, failing that, by filename.
pub async fn resolve_document(
    scope: &ProjectDocsScope,
    reference: &str,
) -> Result<ProjectDocument, ApiError> {
    let reference = reference.trim();
    match scope
        .store
        .get_project_document(&scope.project_id, reference)
        .await
    {
        Ok(d) => return Ok(d),
        Err(oort_agent::StoreError::NotFound(_)) => {}
        Err(e) => return Err(e.into()),
    }
    let docs = scope
        .store
        .list_project_documents(&scope.project_id)
        .await?;
    docs.into_iter()
        .filter(|d| d.filename == reference)
        .max_by_key(|d| d.is_ready())
        .ok_or_else(|| ApiError::BadRequest(format!("no project document `{reference}`")))
}

/// Renders a `@doc:<filename>` mention. With the knowledge tools the block only points at the
/// document (with its outline); without them, its text is inlined up to a bound.
pub async fn render_doc_mention(
    scope: &ProjectDocsScope,
    reference: &str,
    tools_available: bool,
) -> Result<String, ApiError> {
    let doc = resolve_document(scope, reference).await?;
    if !doc.is_ready() {
        return Err(ApiError::BadRequest(format!(
            "project document `{}` is not indexed ({})",
            doc.filename, doc.status
        )));
    }
    let chunks = scope
        .store
        .read_project_doc_chunks(&scope.project_id, &doc.id, 0, doc.chunk_count.max(1))
        .await?;
    let body = if tools_available {
        let mut seen: Vec<&str> = Vec::new();
        for c in &chunks {
            let base = c.locator.split(" (part ").next().unwrap_or(&c.locator);
            if !seen.contains(&base) {
                seen.push(base);
            }
        }
        let mut body = String::new();
        if seen.iter().any(|l| !l.starts_with("Line")) {
            body.push_str("Outline:\n");
            for l in seen.iter().take(MAX_OUTLINE_LOCATORS) {
                body.push_str(&format!("- {l}\n"));
            }
            if seen.len() > MAX_OUTLINE_LOCATORS {
                body.push_str(&format!("- … {} more\n", seen.len() - MAX_OUTLINE_LOCATORS));
            }
        }
        body.push_str(&format!(
            "The user points you at this project document. Use `{}` with document_id=\"{}\" to \
             find the relevant parts and `{}` to read them.",
            tools::SEARCH_PROJECT_DOCS,
            doc.id,
            tools::READ_PROJECT_DOC
        ));
        body
    } else {
        let mut body = String::new();
        let mut total = 0usize;
        for c in &chunks {
            let n = c.content.chars().count();
            if total + n > MAX_INLINE_DOC_CHARS {
                body.push_str(&format!(
                    "\n…[truncated: {} of {} chunks shown]…",
                    c.chunk_index, doc.chunk_count
                ));
                break;
            }
            total += n;
            body.push_str(&format!("[{}]\n{}\n\n", c.locator, c.content));
        }
        body.trim_end().to_string()
    };
    Ok(format!(
        "<referenced_project_doc id=\"{}\" filename=\"{}\" title=\"{}\" chunks=\"{}\">\n{body}\n</referenced_project_doc>",
        attr(&doc.id),
        attr(&doc.filename),
        attr(&doc.title),
        doc.chunk_count
    ))
}

/// Strips `@`, `doc:` or `d:` from an `@` autocomplete query.
fn doc_query(query: &str) -> String {
    let q = query.trim().trim_start_matches('@').to_lowercase();
    q.strip_prefix("doc:")
        .or_else(|| q.strip_prefix("d:"))
        .map(str::to_string)
        .unwrap_or(if q == "doc" { String::new() } else { q })
}

/// Ready documents of a project matching an `@` query, as `@doc:<filename>` candidates.
pub async fn mention_entries(
    store: &dyn ProjectDocStore,
    project_id: &str,
    query: &str,
    limit: usize,
) -> Vec<crate::mentions::WorkspaceFileEntry> {
    let Ok(docs) = store.list_project_documents(project_id).await else {
        return Vec::new();
    };
    let needle = doc_query(query);
    docs.into_iter()
        .filter(|d| d.is_ready())
        .filter(|d| {
            needle.is_empty()
                || d.filename.to_lowercase().contains(&needle)
                || d.title.to_lowercase().contains(&needle)
        })
        .take(limit)
        .map(|d| crate::mentions::WorkspaceFileEntry {
            path: format!("doc:{}", d.filename),
            size_bytes: d.size_bytes.max(0) as u64,
            kind: "project_doc",
            root: None,
            server: None,
            uri: Some(d.id),
            mime_type: Some(d.mime_type),
            description: Some(d.title),
            session: None,
            chunk_count: Some(d.chunk_count),
            context: None,
        })
        .collect()
}

#[cfg(test)]
mod tests;
