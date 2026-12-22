//! Session listings: paged, grouped (#275) and searched.

use oort_agent::{
    ProjectFilter, SessionCursor, SessionGrouping, SessionGroups, SessionGroupsQuery,
    SessionListQuery, SessionPage, SessionSearchHit, StoreError,
};
use sqlx::{QueryBuilder, Row, Sqlite};

use super::*;

/// What every listing is limited to: no subagents, no hidden sibling branches.
const TOP_LEVEL: &str = "s.parent_session_id IS NULL AND s.is_branch_hidden = 0";
/// For queries the index answers alone. Named because the planner may otherwise pick
/// `sessions_by_parent`, which reads every row.
pub(crate) const LISTING: &str = "sessions s INDEXED BY sessions_listing";
const LIST_ORDER: &str = "s.pinned DESC, s.updated_at DESC, s.id DESC";

/// `%term%` for `LIKE … ESCAPE '\'`.
fn like(term: &str) -> String {
    let escaped = term
        .replace('\\', r"\\")
        .replace('%', r"\%")
        .replace('_', r"\_");
    format!("%{escaped}%")
}

fn push_filters(b: &mut QueryBuilder<'_, Sqlite>, q: &SessionListQuery) {
    b.push(" WHERE ").push(TOP_LEVEL);
    match &q.project {
        Some(ProjectFilter::Project(id)) => {
            b.push(" AND s.project_id = ").push_bind(id.clone());
        }
        Some(ProjectFilter::Standalone) => {
            b.push(" AND s.project_id IS NULL");
        }
        None => {}
    }
    if let Some(archived) = q.archived {
        b.push(" AND s.archived = ").push_bind(archived);
    }
    if let Some(pinned) = q.pinned {
        b.push(" AND s.pinned = ").push_bind(pinned);
    }
    if let Some(since) = q.updated_since {
        b.push(" AND s.updated_at >= ").push_bind(since);
    }
    if let Some(before) = q.updated_before {
        b.push(" AND s.updated_at < ").push_bind(before);
    }
    for term in q.text.iter().flat_map(|t| t.split_whitespace()) {
        let pattern = like(term);
        b.push(" AND (s.title LIKE ")
            .push_bind(pattern.clone())
            .push(" ESCAPE '\\' OR s.id LIKE ")
            .push_bind(pattern.clone())
            .push(" ESCAPE '\\' OR s.workspace_root LIKE ")
            .push_bind(pattern)
            .push(" ESCAPE '\\')");
    }
}

/// The SQL expression naming a session's group. The bounds are integers, so inlining is safe.
fn group_key(q: &SessionGroupsQuery) -> String {
    match q.grouping {
        SessionGrouping::Project => "COALESCE(s.project_id, '')".into(),
        SessionGrouping::Recent {
            today,
            yesterday,
            last7,
        } => {
            let pinned = if q.archived {
                ""
            } else {
                "WHEN s.pinned THEN 'pinned' "
            };
            format!(
                "CASE {pinned}WHEN s.updated_at >= {today} THEN 'today' \
                 WHEN s.updated_at >= {yesterday} THEN 'yesterday' \
                 WHEN s.updated_at >= {last7} THEN 'last7' ELSE 'older' END"
            )
        }
    }
}

impl SqliteSessionStore {
    pub(crate) async fn sessions_page(
        &self,
        q: &SessionListQuery,
    ) -> Result<SessionPage, StoreError> {
        let mut b = QueryBuilder::<Sqlite>::new(META_SELECT);
        push_filters(&mut b, q);
        if let Some(c) = &q.cursor {
            b.push(" AND (s.pinned, s.updated_at, s.id) < (")
                .push_bind(c.pinned)
                .push(", ")
                .push_bind(c.updated_at)
                .push(", ")
                .push_bind(c.id.clone())
                .push(")");
        }
        b.push(" ORDER BY ").push(LIST_ORDER);
        if let Some(limit) = q.limit {
            // One more than asked for tells whether another page follows.
            b.push(" LIMIT ").push_bind(limit as i64 + 1);
        }
        let rows = b
            .build()
            .fetch_all(&self.read_pool)
            .await
            .map_err(backend)?;
        let mut items = rows
            .iter()
            .map(meta_from_row)
            .collect::<Result<Vec<_>, _>>()?;
        let Some(limit) = q.limit else {
            let total = match q.cursor {
                None => items.len() as u64,
                Some(_) => self.count_sessions(q).await?,
            };
            return Ok(SessionPage {
                items,
                total,
                next_cursor: None,
            });
        };
        let more = items.len() > limit;
        items.truncate(limit);
        Ok(SessionPage {
            next_cursor: items.last().filter(|_| more).map(SessionCursor::after),
            total: self.count_sessions(q).await?,
            items,
        })
    }

    async fn count_sessions(&self, q: &SessionListQuery) -> Result<u64, StoreError> {
        let mut b = QueryBuilder::<Sqlite>::new("SELECT COUNT(*) FROM sessions s");
        push_filters(&mut b, q);
        let n: i64 = b
            .build_query_scalar()
            .fetch_one(&self.read_pool)
            .await
            .map_err(backend)?;
        Ok(n as u64)
    }

    pub(crate) async fn grouped_sessions(
        &self,
        q: &SessionGroupsQuery,
    ) -> Result<SessionGroups, StoreError> {
        let key = group_key(q);
        let totals: Vec<(String, i64)> = sqlx::query_as(&format!(
            "SELECT {key} AS k, COUNT(*) FROM {LISTING} \
             WHERE {TOP_LEVEL} AND s.archived = ? GROUP BY k ORDER BY k"
        ))
        .bind(q.archived)
        .fetch_all(&self.read_pool)
        .await
        .map_err(backend)?;
        let totals: Vec<(String, u64)> = totals.into_iter().map(|(k, n)| (k, n as u64)).collect();

        // Ids first, from the index alone; then only the chosen rows.
        let mut b = QueryBuilder::<Sqlite>::new(META_SELECT);
        b.push(format!(
            " WHERE s.id IN (SELECT id FROM (SELECT s.id, s.pinned, ROW_NUMBER() OVER \
             (PARTITION BY {key}, s.pinned ORDER BY s.updated_at DESC, s.id DESC) AS rank \
             FROM {LISTING} WHERE {TOP_LEVEL} AND s.archived = "
        ))
        .push_bind(q.archived)
        .push(") WHERE pinned OR rank <= ")
        .push_bind(q.limit as i64);
        if !q.archived {
            b.push(format!(
                " UNION SELECT s.id FROM {LISTING} \
                 WHERE {TOP_LEVEL} AND s.status IN ('running', 'needs_approval')"
            ));
        }
        if !q.include.is_empty() {
            b.push(format!(
                " UNION SELECT s.id FROM sessions s WHERE {TOP_LEVEL} AND s.id IN ("
            ));
            let mut ids = b.separated(", ");
            for id in &q.include {
                ids.push_bind(id.clone());
            }
            b.push(")");
        }
        b.push(") ORDER BY ").push(LIST_ORDER);
        let rows = b
            .build()
            .fetch_all(&self.read_pool)
            .await
            .map_err(backend)?;

        let archived_total = if q.archived {
            totals.iter().map(|(_, n)| n).sum()
        } else {
            self.count_sessions(&SessionListQuery {
                archived: Some(true),
                ..Default::default()
            })
            .await?
        };
        Ok(SessionGroups {
            totals,
            items: rows.iter().map(meta_from_row).collect::<Result<_, _>>()?,
            archived_total,
        })
    }

    /// Title matches first, then message bodies.
    pub(crate) async fn search_top_level(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<SessionSearchHit>, StoreError> {
        let limit = limit.clamp(1, 200);
        let text = query.trim();
        if text.is_empty() {
            let recent = SessionListQuery {
                archived: Some(false),
                limit: Some(limit),
                ..Default::default()
            };
            let page = self.sessions_page(&recent).await?;
            return Ok(page
                .items
                .into_iter()
                .map(|meta| SessionSearchHit {
                    meta,
                    snippet: None,
                    matched_seq: None,
                    score: 0.0,
                })
                .collect());
        }

        let terms: Vec<String> = text.split_whitespace().map(str::to_string).collect();
        let like_terms: Vec<String> = terms
            .iter()
            .map(|t| format!("%{}%", t.replace('%', r"\%").replace('_', r"\_")))
            .collect();

        // 1. Title matches (always case-insensitive ASCII / substring LIKE).
        let mut title_q = QueryBuilder::<Sqlite>::new(META_SELECT);
        title_q.push(" WHERE s.parent_session_id IS NULL AND s.is_branch_hidden = 0");
        for t in &like_terms {
            title_q
                .push(" AND s.title LIKE ")
                .push_bind(t)
                .push(" ESCAPE '\\'");
        }
        title_q.push(" ORDER BY s.updated_at DESC, s.id DESC LIMIT 200");
        let title_rows = title_q
            .build()
            .fetch_all(&self.read_pool)
            .await
            .map_err(backend)?;

        let mut best: std::collections::HashMap<String, SessionSearchHit> =
            std::collections::HashMap::new();
        for r in &title_rows {
            let meta = meta_from_row(r)?;
            best.insert(
                meta.id.clone(),
                SessionSearchHit {
                    meta,
                    snippet: None,
                    matched_seq: None,
                    score: 100.0,
                },
            );
        }

        // 2. Message body matches via FTS5 trigram (or LIKE fallback for < 3-char terms).
        let needs_like = terms.iter().any(|t| t.chars().count() < 3);
        let msg_rows = if needs_like {
            let mut q = QueryBuilder::<Sqlite>::new(
                "SELECT s.*, (SELECT COUNT(*) FROM messages mc WHERE mc.session_id = s.id) AS message_count, \
                 CASE WHEN s.branch_root_id IS NOT NULL THEN (SELECT COUNT(*) FROM sessions b WHERE b.branch_root_id = s.branch_root_id AND b.parent_session_id IS NULL) ELSE 1 END AS branch_count, \
                 f.seq AS matched_seq, f.text AS matched_text, 10.0 AS score \
                 FROM messages_fts f JOIN sessions s ON s.id = f.session_id \
                 WHERE s.parent_session_id IS NULL AND s.is_branch_hidden = 0",
            );
            for t in &like_terms {
                q.push(" AND f.text LIKE ")
                    .push_bind(t)
                    .push(" ESCAPE '\\'");
            }
            q.push(" ORDER BY s.updated_at DESC, f.seq DESC LIMIT 500");
            q.build()
                .fetch_all(&self.read_pool)
                .await
                .map_err(backend)?
        } else {
            let fts_q = terms
                .iter()
                .map(|t| format!("\"{}\"", t.replace('"', "\"\"")))
                .collect::<Vec<_>>()
                .join(" ");
            let sql = "SELECT s.*, (SELECT COUNT(*) FROM messages mc WHERE mc.session_id = s.id) AS message_count, \
                 CASE WHEN s.branch_root_id IS NOT NULL THEN (SELECT COUNT(*) FROM sessions b WHERE b.branch_root_id = s.branch_root_id AND b.parent_session_id IS NULL) ELSE 1 END AS branch_count, \
                 f.seq AS matched_seq, f.text AS matched_text, -bm25(messages_fts) AS score \
                 FROM messages_fts f JOIN sessions s ON s.id = f.session_id \
                 WHERE s.parent_session_id IS NULL AND s.is_branch_hidden = 0 AND messages_fts MATCH ? \
                 ORDER BY bm25(messages_fts), s.updated_at DESC LIMIT 500";
            sqlx::query(sql)
                .bind(fts_q)
                .fetch_all(&self.read_pool)
                .await
                .map_err(backend)?
        };

        for r in &msg_rows {
            let meta = meta_from_row(r)?;
            let matched_seq = r.get::<i64, _>("matched_seq") as u64;
            let matched_text: String = r.get("matched_text");
            let raw_score: f64 = r.get("score");
            let snippet = build_snippet(&matched_text, &terms, 120);
            match best.get_mut(&meta.id) {
                Some(hit) => {
                    // Preserve title boost if already matched by title, while attaching body snippet.
                    if hit.snippet.is_none() {
                        hit.snippet = Some(snippet);
                        hit.matched_seq = Some(matched_seq);
                    }
                    if raw_score > hit.score {
                        hit.score = raw_score;
                    }
                }
                None => {
                    best.insert(
                        meta.id.clone(),
                        SessionSearchHit {
                            meta,
                            snippet: Some(snippet),
                            matched_seq: Some(matched_seq),
                            score: raw_score,
                        },
                    );
                }
            }
        }

        let mut hits: Vec<SessionSearchHit> = best.into_values().collect();
        hits.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.meta.updated_at.cmp(&a.meta.updated_at))
                .then_with(|| b.meta.id.cmp(&a.meta.id))
        });
        hits.truncate(limit);
        Ok(hits)
    }
}
