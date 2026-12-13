//! Project-level persistent documents and their FTS5 knowledge base (#109).
//!
//! A document is uploaded once per project, its text extracted and split into chunks by the
//! server, and the chunks indexed in `project_doc_chunks_fts` (trigram tokenizer, so English,
//! Japanese, Korean and Chinese all match by substring). Every query is scoped by project.

use async_trait::async_trait;
use chrono::{SecondsFormat, Utc};
use oort_agent::StoreError;
use serde::{Deserialize, Serialize};

use crate::{SqliteSessionStore, backend, classify, found};

pub const STATUS_INDEXING: &str = "indexing";
pub const STATUS_READY: &str = "ready";
pub const STATUS_ERROR: &str = "error";

/// The most hits one search returns.
pub const MAX_SEARCH_LIMIT: usize = 25;
/// Characters of context on each side of the first match in a snippet.
const SNIPPET_RADIUS: usize = 110;
/// Shortest term the trigram index can match; shorter ones fall back to a `LIKE` scan.
const MIN_FTS_TERM_CHARS: usize = 3;

/// One document in a project's knowledge base.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow)]
pub struct ProjectDocument {
    pub id: String,
    pub project_id: String,
    pub filename: String,
    pub title: String,
    pub mime_type: String,
    /// `markdown`, `text`, `html`, `pdf` or `note`.
    pub kind: String,
    pub sha256: String,
    pub size_bytes: i64,
    /// `indexing`, `ready` or `error`.
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    pub chunk_count: i64,
    pub char_count: i64,
    pub created_at: String,
    pub updated_at: String,
}

impl ProjectDocument {
    pub fn is_ready(&self) -> bool {
        self.status == STATUS_READY
    }
}

#[derive(Debug, Clone)]
pub struct NewProjectDocument {
    pub project_id: String,
    pub filename: String,
    pub title: String,
    pub mime_type: String,
    pub kind: String,
    pub sha256: String,
    pub size_bytes: i64,
}

/// One extracted chunk, ready to be indexed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewDocChunk {
    pub locator: String,
    pub content: String,
    pub char_offset: i64,
    pub token_estimate: i64,
}

/// A stored chunk, as `read_project_doc` and the preview return it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow)]
pub struct DocChunk {
    pub chunk_index: i64,
    pub locator: String,
    pub content: String,
    pub char_offset: i64,
    pub token_estimate: i64,
}

#[derive(Debug, Clone, Default)]
pub struct DocSearchQuery {
    pub project_id: String,
    pub query: String,
    pub document_id: Option<String>,
    pub limit: usize,
}

/// One ranked match.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocSearchHit {
    pub document_id: String,
    pub filename: String,
    pub chunk_index: i64,
    pub locator: String,
    /// An excerpt around the first match.
    pub snippet: String,
    /// `[start, end)` character ranges of the matches inside `snippet`.
    pub highlights: Vec<(usize, usize)>,
    /// Relevance relative to the best hit (1.0), from BM25 (or match counts for short terms).
    pub score: f64,
}

#[async_trait]
pub trait ProjectDocStore: Send + Sync {
    /// Documents of a project, oldest first.
    async fn list_project_documents(
        &self,
        project_id: &str,
    ) -> Result<Vec<ProjectDocument>, StoreError>;
    async fn get_project_document(
        &self,
        project_id: &str,
        document_id: &str,
    ) -> Result<ProjectDocument, StoreError>;
    /// The document with these bytes in the project, if one was uploaded already.
    async fn find_project_document_by_sha(
        &self,
        project_id: &str,
        sha256: &str,
    ) -> Result<Option<ProjectDocument>, StoreError>;
    /// Records a document in the `indexing` state.
    async fn create_project_document(
        &self,
        input: NewProjectDocument,
    ) -> Result<ProjectDocument, StoreError>;
    /// Stores the chunks of an `indexing` document, sets its extracted title and marks it
    /// `ready`, atomically.
    async fn finish_project_document(
        &self,
        document_id: &str,
        title: &str,
        chunks: Vec<NewDocChunk>,
    ) -> Result<ProjectDocument, StoreError>;
    /// Marks a document `error` with a message shown to the user.
    async fn fail_project_document(
        &self,
        document_id: &str,
        message: &str,
    ) -> Result<(), StoreError>;
    /// Marks every document still `indexing` as failed (after a restart nothing indexes them).
    async fn fail_interrupted_project_documents(&self, message: &str) -> Result<u64, StoreError>;
    /// Removes a document with its chunks and their index entries.
    async fn delete_project_document(
        &self,
        project_id: &str,
        document_id: &str,
    ) -> Result<(), StoreError>;
    /// Ranked search over the ready documents of a project.
    async fn search_project_docs(
        &self,
        query: &DocSearchQuery,
    ) -> Result<Vec<DocSearchHit>, StoreError>;
    /// Up to `count` consecutive chunks from `start`.
    async fn read_project_doc_chunks(
        &self,
        project_id: &str,
        document_id: &str,
        start: i64,
        count: i64,
    ) -> Result<Vec<DocChunk>, StoreError>;
}

fn now_rfc3339() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Micros, true)
}

/// Splits a query into distinct non-empty terms (at most 16).
pub fn query_terms(query: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in query.split_whitespace() {
        let t = t.trim_matches(|c: char| c == '"' || c == '\'');
        if t.is_empty() || out.iter().any(|o| o.eq_ignore_ascii_case(t)) {
            continue;
        }
        out.push(t.to_string());
        if out.len() >= 16 {
            break;
        }
    }
    out
}

/// An FTS5 `MATCH` expression OR-ing the terms long enough for the trigram index.
fn fts_expression(terms: &[String]) -> Option<String> {
    let parts: Vec<String> = terms
        .iter()
        .filter(|t| t.chars().count() >= MIN_FTS_TERM_CHARS)
        .map(|t| format!("\"{}\"", t.replace('"', "\"\"")))
        .collect();
    (!parts.is_empty()).then(|| parts.join(" OR "))
}

fn lower_chars(s: &str) -> Vec<char> {
    s.chars()
        .map(|c| c.to_lowercase().next().unwrap_or(c))
        .collect()
}

/// Character ranges of every case-insensitive occurrence of `terms` in `text`.
fn match_ranges(text: &[char], terms: &[Vec<char>]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for term in terms.iter().filter(|t| !t.is_empty()) {
        let mut i = 0;
        while i + term.len() <= text.len() {
            if text[i..i + term.len()] == term[..] {
                out.push((i, i + term.len()));
                i += term.len();
            } else {
                i += 1;
            }
        }
    }
    out.sort_unstable();
    // Merge overlaps so highlights never nest.
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(out.len());
    for (s, e) in out {
        match merged.last_mut() {
            Some(last) if s <= last.1 => last.1 = last.1.max(e),
            _ => merged.push((s, e)),
        }
    }
    merged
}

/// An excerpt of `content` around its first match, with the match ranges inside it.
pub fn make_snippet(content: &str, terms: &[String]) -> (String, Vec<(usize, usize)>) {
    let chars: Vec<char> = content.chars().collect();
    let lowered = lower_chars(content);
    let lowered_terms: Vec<Vec<char>> = terms.iter().map(|t| lower_chars(t)).collect();
    let ranges = if lowered.len() == chars.len() {
        match_ranges(&lowered, &lowered_terms)
    } else {
        Vec::new()
    };
    let first = ranges.first().map_or(0, |r| r.0);
    let start = first.saturating_sub(SNIPPET_RADIUS);
    let end = (first + SNIPPET_RADIUS * 2).min(chars.len());
    let mut snippet: String = chars[start..end].iter().collect();
    let mut offset = 0;
    if start > 0 {
        snippet.insert(0, '…');
        offset = 1;
    }
    if end < chars.len() {
        snippet.push('…');
    }
    let highlights = ranges
        .into_iter()
        .filter(|(s, e)| *s >= start && *e <= end)
        .map(|(s, e)| (s - start + offset, e - start + offset))
        .collect();
    (snippet, highlights)
}

#[derive(sqlx::FromRow)]
struct HitRow {
    document_id: String,
    filename: String,
    chunk_index: i64,
    locator: String,
    content: String,
    rank: f64,
}

fn into_hits(rows: Vec<HitRow>, terms: &[String], lower_is_better: bool) -> Vec<DocSearchHit> {
    let best = rows
        .iter()
        .map(|r| r.rank.abs())
        .fold(0.0_f64, f64::max)
        .max(f64::EPSILON);
    rows.into_iter()
        .map(|r| {
            let (snippet, highlights) = make_snippet(&r.content, terms);
            // bm25() is negative (more negative = better); counts are positive.
            let raw = if lower_is_better { -r.rank } else { r.rank };
            let score = ((raw / best).clamp(0.0, 1.0) * 100.0).round() / 100.0;
            DocSearchHit {
                document_id: r.document_id,
                filename: r.filename,
                chunk_index: r.chunk_index,
                locator: r.locator,
                snippet,
                highlights,
                score,
            }
        })
        .collect()
}

#[async_trait]
impl ProjectDocStore for SqliteSessionStore {
    async fn list_project_documents(
        &self,
        project_id: &str,
    ) -> Result<Vec<ProjectDocument>, StoreError> {
        sqlx::query_as::<_, ProjectDocument>(
            "SELECT * FROM project_documents WHERE project_id = ? ORDER BY created_at ASC, id ASC",
        )
        .bind(project_id)
        .fetch_all(&self.read_pool)
        .await
        .map_err(backend)
    }

    async fn get_project_document(
        &self,
        project_id: &str,
        document_id: &str,
    ) -> Result<ProjectDocument, StoreError> {
        sqlx::query_as::<_, ProjectDocument>(
            "SELECT * FROM project_documents WHERE project_id = ? AND id = ?",
        )
        .bind(project_id)
        .bind(document_id)
        .fetch_optional(&self.read_pool)
        .await
        .map_err(backend)?
        .ok_or_else(|| StoreError::NotFound(document_id.to_string()))
    }

    async fn find_project_document_by_sha(
        &self,
        project_id: &str,
        sha256: &str,
    ) -> Result<Option<ProjectDocument>, StoreError> {
        sqlx::query_as::<_, ProjectDocument>(
            "SELECT * FROM project_documents WHERE project_id = ? AND sha256 = ?",
        )
        .bind(project_id)
        .bind(sha256)
        .fetch_optional(&self.read_pool)
        .await
        .map_err(backend)
    }

    async fn create_project_document(
        &self,
        input: NewProjectDocument,
    ) -> Result<ProjectDocument, StoreError> {
        let id = uuid::Uuid::now_v7().to_string();
        let now = now_rfc3339();
        sqlx::query(
            "INSERT INTO project_documents (id, project_id, filename, title, mime_type, kind, \
             sha256, size_bytes, status, created_at, updated_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(&input.project_id)
        .bind(&input.filename)
        .bind(&input.title)
        .bind(&input.mime_type)
        .bind(&input.kind)
        .bind(&input.sha256)
        .bind(input.size_bytes)
        .bind(STATUS_INDEXING)
        .bind(&now)
        .bind(&now)
        .execute(&self.write_pool)
        .await
        .map_err(classify)?;
        Ok(ProjectDocument {
            id,
            project_id: input.project_id,
            filename: input.filename,
            title: input.title,
            mime_type: input.mime_type,
            kind: input.kind,
            sha256: input.sha256,
            size_bytes: input.size_bytes,
            status: STATUS_INDEXING.into(),
            error_message: None,
            chunk_count: 0,
            char_count: 0,
            created_at: now.clone(),
            updated_at: now,
        })
    }

    async fn finish_project_document(
        &self,
        document_id: &str,
        title: &str,
        chunks: Vec<NewDocChunk>,
    ) -> Result<ProjectDocument, StoreError> {
        let mut tx = self
            .write_pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(backend)?;
        let project_id: Option<String> = sqlx::query_scalar(
            "SELECT project_id FROM project_documents WHERE id = ? AND status = ?",
        )
        .bind(document_id)
        .bind(STATUS_INDEXING)
        .fetch_optional(&mut *tx)
        .await
        .map_err(backend)?;
        // Deleted (or cancelled) while it was being indexed.
        let project_id = project_id.ok_or_else(|| StoreError::NotFound(document_id.into()))?;
        let mut char_count: i64 = 0;
        for (idx, c) in chunks.iter().enumerate() {
            char_count += c.content.chars().count() as i64;
            sqlx::query(
                "INSERT INTO project_doc_chunks (document_id, project_id, chunk_index, locator, \
                 content, char_offset, token_estimate) VALUES (?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(document_id)
            .bind(&project_id)
            .bind(idx as i64)
            .bind(&c.locator)
            .bind(&c.content)
            .bind(c.char_offset)
            .bind(c.token_estimate)
            .execute(&mut *tx)
            .await
            .map_err(classify)?;
        }
        sqlx::query(
            "UPDATE project_documents SET status = ?, error_message = NULL, title = ?, \
             chunk_count = ?, char_count = ?, updated_at = ? WHERE id = ?",
        )
        .bind(STATUS_READY)
        .bind(title)
        .bind(chunks.len() as i64)
        .bind(char_count)
        .bind(now_rfc3339())
        .bind(document_id)
        .execute(&mut *tx)
        .await
        .map_err(backend)?;
        tx.commit().await.map_err(backend)?;
        self.get_project_document(&project_id, document_id).await
    }

    async fn fail_project_document(
        &self,
        document_id: &str,
        message: &str,
    ) -> Result<(), StoreError> {
        let res = sqlx::query(
            "UPDATE project_documents SET status = ?, error_message = ?, updated_at = ? \
             WHERE id = ?",
        )
        .bind(STATUS_ERROR)
        .bind(message)
        .bind(now_rfc3339())
        .bind(document_id)
        .execute(&self.write_pool)
        .await
        .map_err(backend)?;
        found(res.rows_affected(), document_id)
    }

    async fn fail_interrupted_project_documents(&self, message: &str) -> Result<u64, StoreError> {
        let res = sqlx::query(
            "UPDATE project_documents SET status = ?, error_message = ?, updated_at = ? \
             WHERE status = ?",
        )
        .bind(STATUS_ERROR)
        .bind(message)
        .bind(now_rfc3339())
        .bind(STATUS_INDEXING)
        .execute(&self.write_pool)
        .await
        .map_err(backend)?;
        Ok(res.rows_affected())
    }

    async fn delete_project_document(
        &self,
        project_id: &str,
        document_id: &str,
    ) -> Result<(), StoreError> {
        let mut tx = self
            .write_pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(backend)?;
        // Chunks first, so the FTS delete trigger runs for every one of them.
        sqlx::query("DELETE FROM project_doc_chunks WHERE project_id = ? AND document_id = ?")
            .bind(project_id)
            .bind(document_id)
            .execute(&mut *tx)
            .await
            .map_err(backend)?;
        let res = sqlx::query("DELETE FROM project_documents WHERE project_id = ? AND id = ?")
            .bind(project_id)
            .bind(document_id)
            .execute(&mut *tx)
            .await
            .map_err(backend)?;
        found(res.rows_affected(), document_id)?;
        tx.commit().await.map_err(backend)
    }

    async fn search_project_docs(
        &self,
        q: &DocSearchQuery,
    ) -> Result<Vec<DocSearchHit>, StoreError> {
        let terms = query_terms(&q.query);
        if terms.is_empty() {
            return Ok(Vec::new());
        }
        let limit = q.limit.clamp(1, MAX_SEARCH_LIMIT) as i64;
        let doc_filter = q.document_id.as_deref().filter(|d| !d.is_empty());
        if let Some(expr) = fts_expression(&terms) {
            let rows = sqlx::query_as::<_, HitRow>(
                "SELECT c.document_id, d.filename, c.chunk_index, c.locator, c.content, \
                 bm25(project_doc_chunks_fts, 1.0, 0.5) AS rank \
                 FROM project_doc_chunks_fts \
                 JOIN project_doc_chunks c ON c.id = project_doc_chunks_fts.rowid \
                 JOIN project_documents d ON d.id = c.document_id \
                 WHERE project_doc_chunks_fts MATCH ? AND c.project_id = ? AND d.status = ? \
                 AND (? IS NULL OR c.document_id = ?) \
                 ORDER BY rank ASC, c.document_id ASC, c.chunk_index ASC LIMIT ?",
            )
            .bind(&expr)
            .bind(&q.project_id)
            .bind(STATUS_READY)
            .bind(doc_filter)
            .bind(doc_filter)
            .bind(limit)
            .fetch_all(&self.read_pool)
            .await
            .map_err(backend)?;
            if !rows.is_empty() {
                return Ok(into_hits(rows, &terms, true));
            }
        }
        // Terms shorter than a trigram (e.g. two-character Japanese words): a bounded substring
        // scan, ranked by how many terms a chunk contains.
        let lowered: Vec<String> = terms.iter().map(|t| t.to_lowercase()).collect();
        let mut sql = String::from(
            "SELECT c.document_id, d.filename, c.chunk_index, c.locator, c.content, (",
        );
        for i in 0..lowered.len() {
            if i > 0 {
                sql.push_str(" + ");
            }
            sql.push_str("(instr(lower(c.content), ?) > 0)");
        }
        sql.push_str(
            ") * 1.0 AS rank FROM project_doc_chunks c \
             JOIN project_documents d ON d.id = c.document_id \
             WHERE c.project_id = ? AND d.status = ? AND (? IS NULL OR c.document_id = ?) \
             AND rank > 0 ORDER BY rank DESC, c.document_id ASC, c.chunk_index ASC LIMIT ?",
        );
        let mut query = sqlx::query_as::<_, HitRow>(&sql);
        for t in &lowered {
            query = query.bind(t);
        }
        let rows = query
            .bind(&q.project_id)
            .bind(STATUS_READY)
            .bind(doc_filter)
            .bind(doc_filter)
            .bind(limit)
            .fetch_all(&self.read_pool)
            .await
            .map_err(backend)?;
        Ok(into_hits(rows, &terms, false))
    }

    async fn read_project_doc_chunks(
        &self,
        project_id: &str,
        document_id: &str,
        start: i64,
        count: i64,
    ) -> Result<Vec<DocChunk>, StoreError> {
        sqlx::query_as::<_, DocChunk>(
            "SELECT chunk_index, locator, content, char_offset, token_estimate \
             FROM project_doc_chunks WHERE project_id = ? AND document_id = ? \
             AND chunk_index >= ? ORDER BY chunk_index ASC LIMIT ?",
        )
        .bind(project_id)
        .bind(document_id)
        .bind(start.max(0))
        .bind(count.max(1))
        .fetch_all(&self.read_pool)
        .await
        .map_err(backend)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terms_are_distinct_and_fts_skips_short_ones() {
        let terms = query_terms("token  Token rotation 認証");
        assert_eq!(terms, vec!["token", "rotation", "認証"]);
        assert_eq!(
            fts_expression(&terms).as_deref(),
            Some("\"token\" OR \"rotation\"")
        );
        assert_eq!(fts_expression(&query_terms("認証 ab")), None);
        assert_eq!(
            fts_expression(&query_terms("a\"bc")).as_deref(),
            Some("\"a\"\"bc\"")
        );
    }

    #[test]
    fn snippet_centers_on_first_match_and_highlights_it() {
        let text = format!(
            "{}refresh Token rotation MUST revoke{}",
            "x".repeat(300),
            "y".repeat(300)
        );
        let (snippet, hl) = make_snippet(&text, &["token".into(), "rotation".into()]);
        assert!(snippet.starts_with('…') && snippet.ends_with('…'));
        let chars: Vec<char> = snippet.chars().collect();
        let marked: Vec<String> = hl
            .iter()
            .map(|(s, e)| chars[*s..*e].iter().collect())
            .collect();
        assert_eq!(marked, vec!["Token", "rotation"]);
    }

    #[test]
    fn snippet_handles_cjk() {
        let (snippet, hl) = make_snippet("認証フロー第3章: トークン", &["トークン".into()]);
        let chars: Vec<char> = snippet.chars().collect();
        let (s, e) = hl[0];
        assert_eq!(chars[s..e].iter().collect::<String>(), "トークン");
    }
}

#[cfg(test)]
mod store_tests {
    use super::*;
    use crate::projects::{NewProject, ProjectStore};

    fn chunk(locator: &str, content: &str) -> NewDocChunk {
        NewDocChunk {
            locator: locator.into(),
            content: content.into(),
            char_offset: 0,
            token_estimate: 1,
        }
    }

    async fn setup() -> (SqliteSessionStore, String) {
        let store = SqliteSessionStore::in_memory().await.unwrap();
        let p = store
            .create_project(NewProject {
                name: "Core".into(),
                ..Default::default()
            })
            .await
            .unwrap();
        (store, p.id)
    }

    async fn add(store: &SqliteSessionStore, project: &str, name: &str, sha: &str) -> String {
        store
            .create_project_document(NewProjectDocument {
                project_id: project.into(),
                filename: name.into(),
                title: name.into(),
                mime_type: "text/markdown".into(),
                kind: "markdown".into(),
                sha256: sha.into(),
                size_bytes: 10,
            })
            .await
            .unwrap()
            .id
    }

    #[tokio::test]
    async fn ingest_search_read_and_delete() {
        let (store, project) = setup().await;
        let doc = add(&store, &project, "auth.md", "a1").await;
        // Dedup key.
        let dup = store
            .create_project_document(NewProjectDocument {
                project_id: project.clone(),
                filename: "copy.md".into(),
                title: "copy".into(),
                mime_type: "text/markdown".into(),
                kind: "markdown".into(),
                sha256: "a1".into(),
                size_bytes: 10,
            })
            .await;
        assert!(matches!(dup, Err(StoreError::Conflict(_))));
        assert!(
            store
                .find_project_document_by_sha(&project, "a1")
                .await
                .unwrap()
                .is_some()
        );

        // Indexing documents are not searchable yet.
        let q = DocSearchQuery {
            project_id: project.clone(),
            query: "rotation".into(),
            document_id: None,
            limit: 10,
        };
        assert!(store.search_project_docs(&q).await.unwrap().is_empty());

        let ready = store
            .finish_project_document(
                &doc,
                "Auth spec",
                vec![
                    chunk("## Intro", "Overview of the login service."),
                    chunk(
                        "## Auth Flow",
                        "Refresh token rotation MUST revoke the family.",
                    ),
                    chunk("## 認証", "認証フロー第3章: トークンの再利用を検出する。"),
                ],
            )
            .await
            .unwrap();
        assert_eq!(ready.status, STATUS_READY);
        assert_eq!(ready.chunk_count, 3);

        let hits = store.search_project_docs(&q).await.unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].locator, "## Auth Flow");
        assert_eq!(hits[0].score, 1.0);

        // CJK, three or more characters: trigram FTS.
        let cjk = DocSearchQuery {
            query: "トークン".into(),
            ..q.clone()
        };
        assert_eq!(
            store.search_project_docs(&cjk).await.unwrap()[0].chunk_index,
            2
        );
        // Two characters: the substring fallback.
        let short = DocSearchQuery {
            query: "認証".into(),
            ..q.clone()
        };
        assert_eq!(
            store.search_project_docs(&short).await.unwrap()[0].chunk_index,
            2
        );

        // Other projects never see it.
        let other = DocSearchQuery {
            project_id: "nope".into(),
            ..q.clone()
        };
        assert!(store.search_project_docs(&other).await.unwrap().is_empty());

        let read = store
            .read_project_doc_chunks(&project, &doc, 1, 5)
            .await
            .unwrap();
        assert_eq!(read.len(), 2);
        assert_eq!(read[0].chunk_index, 1);

        store.delete_project_document(&project, &doc).await.unwrap();
        assert!(store.search_project_docs(&q).await.unwrap().is_empty());
        assert!(
            store
                .list_project_documents(&project)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn cancelled_documents_do_not_finish_and_restarts_fail_leftovers() {
        let (store, project) = setup().await;
        let doc = add(&store, &project, "a.md", "s1").await;
        store.delete_project_document(&project, &doc).await.unwrap();
        let res = store
            .finish_project_document(&doc, "t", vec![chunk("x", "y")])
            .await;
        assert!(matches!(res, Err(StoreError::NotFound(_))));

        let left = add(&store, &project, "b.md", "s2").await;
        assert_eq!(
            store
                .fail_interrupted_project_documents("interrupted")
                .await
                .unwrap(),
            1
        );
        let d = store.get_project_document(&project, &left).await.unwrap();
        assert_eq!(d.status, STATUS_ERROR);
        assert_eq!(d.error_message.as_deref(), Some("interrupted"));
    }
}
