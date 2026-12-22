//! Session listings: `GET /sessions` and `GET /sessions/groups` (#275).

use axum::Json;
use axum::extract::{Query, State};
use oort_agent::{ProjectFilter, SessionGrouping, SessionGroupsQuery, SessionListQuery};

use super::{ApiResult, AppState};
use crate::api::{ApiError, SessionGroupsResponse, SessionListResponse};

const MAX_PAGE: usize = 200;
const DEFAULT_PAGE: usize = 50;
const DEFAULT_GROUP_PAGE: usize = 8;
/// More than a client ever watches at once; keeps the query small.
const MAX_INCLUDE: usize = 200;

#[derive(serde::Deserialize, Default)]
#[serde(default)]
pub(super) struct SessionListParams {
    /// Only the archived sessions.
    archived: bool,
    /// Archived sessions along with the others.
    include_archived: bool,
    /// Words that must all occur in the title, id or workspace folder (#113).
    q: Option<String>,
    /// Only this project's sessions.
    project_id: Option<String>,
    /// Only sessions outside every project.
    standalone: bool,
    pinned: Option<bool>,
    /// Unix ms; `updated_before` itself is left out.
    updated_since: Option<i64>,
    updated_before: Option<i64>,
    limit: Option<usize>,
    /// `next_cursor` of the page before.
    cursor: Option<String>,
    /// Answer `{items, total, has_more, next_cursor?}` instead of a plain list.
    paged: bool,
}

/// Archived sessions are left out unless asked for.
pub(super) async fn list_sessions(
    State(m): State<AppState>,
    Query(p): Query<SessionListParams>,
) -> ApiResult<SessionListResponse> {
    let project = match p.project_id.filter(|id| !id.is_empty()) {
        Some(_) if p.standalone => {
            return Err(ApiError::BadRequest(
                "project_id and standalone exclude each other".into(),
            ));
        }
        Some(id) => Some(ProjectFilter::Project(id)),
        None => p.standalone.then_some(ProjectFilter::Standalone),
    };
    let cursor = match p.cursor.as_deref().filter(|c| !c.is_empty()) {
        Some(c) => Some(c.parse().map_err(ApiError::BadRequest)?),
        None => None,
    };
    let page = m
        .list_page(&SessionListQuery {
            project,
            archived: (!p.include_archived).then_some(p.archived),
            pinned: p.pinned,
            text: p.q,
            updated_since: p.updated_since,
            updated_before: p.updated_before,
            cursor,
            limit: p
                .limit
                .or(p.paged.then_some(DEFAULT_PAGE))
                .map(|l| l.clamp(1, MAX_PAGE)),
        })
        .await?;
    Ok(Json(if p.paged {
        SessionListResponse::Page(page)
    } else {
        SessionListResponse::List(page.items)
    }))
}

#[derive(serde::Deserialize, Default, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum GroupBy {
    Project,
    #[default]
    Recent,
}

#[derive(serde::Deserialize, Default)]
#[serde(default)]
pub(super) struct SessionGroupsParams {
    by: GroupBy,
    archived: bool,
    limit: Option<usize>,
    /// Where the viewer's today, yesterday and last 7 days start (Unix ms); needed `by=recent`.
    today: Option<i64>,
    yesterday: Option<i64>,
    last7: Option<i64>,
    /// Comma-separated session ids to return wherever they rank.
    include: String,
}

pub(super) async fn session_groups(
    State(m): State<AppState>,
    Query(p): Query<SessionGroupsParams>,
) -> ApiResult<SessionGroupsResponse> {
    let grouping = match (p.by, p.today, p.yesterday, p.last7) {
        (GroupBy::Project, ..) => SessionGrouping::Project,
        (GroupBy::Recent, Some(today), Some(yesterday), Some(last7)) => SessionGrouping::Recent {
            today,
            yesterday,
            last7,
        },
        _ => {
            return Err(ApiError::BadRequest(
                "by=recent needs today, yesterday and last7".into(),
            ));
        }
    };
    let query = SessionGroupsQuery {
        grouping,
        archived: p.archived,
        limit: p.limit.unwrap_or(DEFAULT_GROUP_PAGE).clamp(1, MAX_PAGE),
        include: p
            .include
            .split(',')
            .filter(|id| !id.is_empty())
            .take(MAX_INCLUDE)
            .map(str::to_string)
            .collect(),
    };
    Ok(Json(m.list_groups(&query).await?))
}
