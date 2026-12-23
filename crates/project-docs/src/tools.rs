//! `search_project_docs` and `read_project_doc` (#109): read-only tools over the knowledge
//! base of the session's project. Their definitions are fixed, so they freeze into the
//! session's catalog like any other tool; every call is scoped to that one project.

use std::sync::Arc;

use async_trait::async_trait;
use oort_agent::{LocalTool, LocalToolExecutor, Tool, ToolContext, ToolError, ToolOutput};
use oort_llm::ToolDefinition;
use oort_storage::project_docs::{DocSearchQuery, MAX_SEARCH_LIMIT};
use serde_json::{Value, json};

use super::{ProjectDocsScope, resolve_document};

pub const SEARCH_PROJECT_DOCS: &str = "search_project_docs";
pub const READ_PROJECT_DOC: &str = "read_project_doc";

const DEFAULT_SEARCH_LIMIT: u64 = 8;
const DEFAULT_READ_CHUNKS: u64 = 3;
const MAX_READ_CHUNKS: u64 = 8;

fn scope_of(scope: &Option<ProjectDocsScope>) -> Result<&ProjectDocsScope, ToolError> {
    scope
        .as_ref()
        .ok_or_else(|| ToolError::Failed("this session has no project knowledge base".into()))
}

fn opt_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

pub struct SearchProjectDocs {
    pub scope: Option<ProjectDocsScope>,
}

impl Tool for SearchProjectDocs {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::new(
            SEARCH_PROJECT_DOCS,
            "Full-text search (BM25-ranked) over the project's reference documents (specifications, \
             RFCs, manuals, notes), including documents uploaded during this session. Matches \
             substrings in English, Japanese, Korean and Chinese. Omit `query` to list the \
             project's documents; read more around a hit with read_project_doc.",
            json!({
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Optional keywords; omit to list the project's current documents."
                    },
                    "document_id": {
                        "type": "string",
                        "description": "Only search this document (its id or filename)."
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": MAX_SEARCH_LIMIT,
                        "description": "Number of hits or documents (default 8, max 25)."
                    },
                    "offset": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "Pagination offset when listing documents without `query` (default 0)."
                    }
                }
            }),
        )
    }

    fn is_read_only(&self) -> bool {
        true
    }
}

#[async_trait]
impl LocalTool for SearchProjectDocs {
    async fn run(&self, args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let scope = scope_of(&self.scope)?;
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_SEARCH_LIMIT)
            .clamp(1, MAX_SEARCH_LIMIT as u64) as usize;
        let offset = args.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;
        let Some(query) = opt_str(&args, "query").map(str::to_string) else {
            let docs = scope
                .store
                .list_project_documents(&scope.project_id)
                .await
                .map_err(|e| ToolError::Failed(e.to_string()))?;
            let total = docs.len();
            let rendered: Vec<Value> = docs
                .into_iter()
                .skip(offset)
                .take(limit)
                .map(|d| {
                    json!({
                        "document_id": d.id,
                        "filename": d.filename,
                        "title": d.title,
                        "status": d.status,
                        "chunk_count": d.chunk_count,
                    })
                })
                .collect();
            let has_more = offset.saturating_add(rendered.len()) < total;
            let mut out = json!({
                "total_documents": total,
                "offset": offset,
                "has_more": has_more,
                "documents": rendered,
            });
            if has_more {
                out["next_offset"] = json!(offset + rendered.len());
            }
            return Ok(ToolOutput::ok(out.to_string()));
        };
        let document_id = match opt_str(&args, "document_id") {
            Some(r) => Some(
                resolve_document(scope, r)
                    .await
                    .map_err(|e| ToolError::Failed(e.to_string()))?
                    .id,
            ),
            None => None,
        };
        let hits = scope
            .store
            .search_project_docs(&DocSearchQuery {
                project_id: scope.project_id.clone(),
                query: query.clone(),
                document_id,
                limit,
            })
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;
        let rendered: Vec<Value> = hits
            .iter()
            .map(|h| {
                json!({
                    "document_id": h.document_id,
                    "filename": h.filename,
                    "chunk_index": h.chunk_index,
                    "locator": h.locator,
                    "score": h.score,
                    "snippet": h.snippet,
                })
            })
            .collect();
        let mut out = json!({ "query": query, "total_hits": hits.len(), "hits": rendered });
        if hits.is_empty() {
            out["hint"] = json!(
                "no match: try other or fewer keywords, synonyms, or the document's language"
            );
        }
        Ok(ToolOutput::ok(out.to_string()))
    }
}

pub struct ReadProjectDoc {
    pub scope: Option<ProjectDocsScope>,
}

impl Tool for ReadProjectDoc {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::new(
            READ_PROJECT_DOC,
            "Read consecutive chunks of one project reference document (from <documents> or \
             search_project_docs), in order, with their locators. Start a little before a \
             search hit's chunk_index for context; continue with next_chunk_start.",
            json!({
                "type": "object",
                "properties": {
                    "document_id": {
                        "type": "string",
                        "description": "The document's id (or filename)."
                    },
                    "chunk_start": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "First chunk index to read (default 0)."
                    },
                    "chunk_count": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": MAX_READ_CHUNKS,
                        "description": "Number of chunks (default 3, max 8)."
                    }
                },
                "required": ["document_id"]
            }),
        )
    }

    fn is_read_only(&self) -> bool {
        true
    }
}

#[async_trait]
impl LocalTool for ReadProjectDoc {
    async fn run(&self, args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let scope = scope_of(&self.scope)?;
        let reference = opt_str(&args, "document_id").ok_or_else(|| {
            ToolError::InvalidArguments("missing non-empty string `document_id`".into())
        })?;
        let doc = resolve_document(scope, reference)
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;
        if !doc.is_ready() {
            return Err(ToolError::Failed(format!(
                "document `{}` is not indexed ({})",
                doc.filename, doc.status
            )));
        }
        let start = args.get("chunk_start").and_then(Value::as_u64).unwrap_or(0) as i64;
        let count = args
            .get("chunk_count")
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_READ_CHUNKS)
            .clamp(1, MAX_READ_CHUNKS) as i64;
        if start >= doc.chunk_count {
            return Err(ToolError::InvalidArguments(format!(
                "`chunk_start` {start} is past the last chunk ({} chunks)",
                doc.chunk_count
            )));
        }
        let chunks = scope
            .store
            .read_project_doc_chunks(&scope.project_id, &doc.id, start, count)
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;
        let next = chunks.last().map(|c| c.chunk_index + 1);
        let rendered: Vec<Value> = chunks
            .iter()
            .map(|c| {
                json!({
                    "chunk_index": c.chunk_index,
                    "locator": c.locator,
                    "content": c.content,
                })
            })
            .collect();
        let mut out = json!({
            "document_id": doc.id,
            "filename": doc.filename,
            "title": doc.title,
            "total_chunks": doc.chunk_count,
            "chunks": rendered,
        });
        if let Some(n) = next.filter(|n| *n < doc.chunk_count) {
            out["next_chunk_start"] = json!(n);
        }
        Ok(ToolOutput::ok(out.to_string()))
    }
}

/// Both tools, scoped to one project (`None` while only freezing a catalog).
pub fn executor(scope: Option<ProjectDocsScope>) -> LocalToolExecutor {
    LocalToolExecutor::new()
        .with_tool(Arc::new(SearchProjectDocs {
            scope: scope.clone(),
        }))
        .with_tool(Arc::new(ReadProjectDoc { scope }))
}
