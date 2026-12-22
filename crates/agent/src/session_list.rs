//! Paged and grouped session listings (#275): what the sidebar shows without loading every row.

use std::fmt;
use std::str::FromStr;

use crate::store::{SessionId, SessionMeta};

/// Which project a listed session belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectFilter {
    Project(String),
    /// Sessions outside every project.
    Standalone,
}

/// Position after a listed session, in list order (pinned first, then newest, then id).
/// Its text form is opaque to clients.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionCursor {
    pub pinned: bool,
    pub updated_at: i64,
    pub id: SessionId,
}

impl SessionCursor {
    pub fn after(meta: &SessionMeta) -> Self {
        Self {
            pinned: meta.pinned,
            updated_at: meta.updated_at,
            id: meta.id.clone(),
        }
    }
}

impl fmt::Display for SessionCursor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.pinned as u8, self.updated_at, self.id)
    }
}

impl FromStr for SessionCursor {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let bad = || format!("invalid cursor {s:?}");
        let mut parts = s.splitn(3, '.');
        let pinned = match parts.next() {
            Some("0") => false,
            Some("1") => true,
            _ => return Err(bad()),
        };
        let updated_at = parts.next().and_then(|p| p.parse().ok()).ok_or_else(bad)?;
        let id = parts.next().filter(|p| !p.is_empty()).ok_or_else(bad)?;
        Ok(Self {
            pinned,
            updated_at,
            id: id.to_string(),
        })
    }
}

/// Parameters for [`crate::SessionStore::list_sessions_page`]; unset filters match everything.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionListQuery {
    pub project: Option<ProjectFilter>,
    pub archived: Option<bool>,
    pub pinned: Option<bool>,
    /// Every word must occur in the title, id or workspace folder (ASCII case-insensitive).
    pub text: Option<String>,
    /// Updated at or after this time (Unix ms).
    pub updated_since: Option<i64>,
    /// Updated before this time (Unix ms).
    pub updated_before: Option<i64>,
    pub cursor: Option<SessionCursor>,
    /// `None` returns every match.
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionPage {
    pub items: Vec<SessionMeta>,
    /// Matches on all pages.
    pub total: u64,
    /// Set when more matches follow.
    pub next_cursor: Option<SessionCursor>,
}

/// How [`crate::SessionStore::session_groups`] splits the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionGrouping {
    /// Keys are project ids; the empty key holds sessions outside every project.
    Project,
    /// Keys are `pinned` (unless listing archived sessions), `today`, `yesterday`, `last7` and
    /// `older`. The bounds (Unix ms) are where the first three ranges start in the viewer's
    /// calendar.
    Recent {
        today: i64,
        yesterday: i64,
        last7: i64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionGroupsQuery {
    pub grouping: SessionGrouping,
    pub archived: bool,
    /// Sessions per group. Pinned ones always come along and do not count.
    pub limit: usize,
    /// Sessions wanted wherever they rank, such as the open one.
    pub include: Vec<SessionId>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionGroups {
    /// Session count of every non-empty group.
    pub totals: Vec<(String, u64)>,
    /// The first sessions of each group, `include`, and (unless listing archived sessions)
    /// everything running or waiting for approval; in list order, without duplicates.
    pub items: Vec<SessionMeta>,
    pub archived_total: u64,
}
