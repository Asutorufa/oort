//! Private chats (#278): what they may not do, and when they are erased.
//!
//! A private session lives in the in-memory database ([`oort_storage::private`]) and is known by
//! its id. Everything that belongs to one conversation (its message branches and the subagents of
//! each) is erased together: on request, [`Limits::detached`] after the last page showing it
//! closed, or after [`Limits::inactive`] without any activity even if a page is still open.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use oort_agent::{StoreError, is_private_session};
use oort_storage::attachments::AttachmentStore;
use oort_tools::Group;

use super::SessionManager;
use crate::api::{ApiError, CreateSessionRequest};

/// How often expired chats are looked for.
const TICK: Duration = Duration::from_secs(15);
/// Files uploaded for a private message that was never sent.
const UNSENT_FILES_MS: i64 = 60 * 60 * 1000;

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Without a page showing the conversation.
    pub detached: Duration,
    /// Without input, an approval or an answer of the model.
    pub inactive: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            detached: Duration::from_secs(3 * 60),
            inactive: Duration::from_secs(12 * 60 * 60),
        }
    }
}

/// When private conversations were last used.
#[derive(Default)]
pub(super) struct Activity(Mutex<Inner>);

#[derive(Default)]
struct Inner {
    /// Session id → last activity.
    touched: BTreeMap<String, Instant>,
    /// Conversation → since when no page shows it.
    detached: BTreeMap<String, Instant>,
    /// Conversations being erased; no page may open one any more.
    purging: BTreeSet<String>,
}

impl Activity {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Something happened in `id` (ignored for ordinary sessions).
    pub(super) fn touch(&self, id: &str) {
        if is_private_session(id) {
            self.lock().touched.insert(id.to_string(), Instant::now());
        }
    }
}

/// Tool groups that would carry a private conversation into something that outlives it: other
/// sessions, bots, schedules and skills.
pub(super) fn restrict(groups: &mut Vec<Group>) {
    groups.retain(|g| !matches!(g, Group::SessionControl | Group::SelfConfig));
}

/// Fails for what a private session cannot do.
pub(crate) fn reject_private(id: &str, what: &str) -> Result<(), ApiError> {
    if is_private_session(id) {
        return Err(ApiError::Conflict(format!(
            "{what} is not available in a private chat"
        )));
    }
    Ok(())
}

pub(super) fn check_create(req: &CreateSessionRequest) -> Result<(), ApiError> {
    if !req.ephemeral {
        return Ok(());
    }
    let set = |s: &Option<String>| s.as_deref().is_some_and(|s| !s.trim().is_empty());
    let what = if set(&req.acp_agent_id) {
        "an external agent"
    } else if req
        .isolation
        .as_deref()
        .is_some_and(|i| !matches!(i.trim(), "" | "none"))
    {
        "a separate worktree"
    } else if req.handoff.is_some() {
        "a handoff"
    } else {
        return Ok(());
    };
    Err(ApiError::BadRequest(format!(
        "{what} is not available in a private chat"
    )))
}

impl SessionManager {
    /// The sessions of each private conversation, by its root.
    async fn private_groups(&self) -> Result<BTreeMap<String, Vec<String>>, StoreError> {
        match self.registry.private.get() {
            Some(db) => db.conversations().await,
            None => Ok(BTreeMap::new()),
        }
    }

    async fn private_root(&self, id: &str) -> Result<(String, Vec<String>), ApiError> {
        self.private_groups()
            .await?
            .into_iter()
            .find(|(_, members)| members.iter().any(|m| m == id))
            .ok_or_else(|| ApiError::NotFound(format!("session {id} not found")))
    }

    /// Before a page subscribes to `id`: keeps the conversation, unless it is just being erased.
    pub(super) async fn attach_private(&self, id: &str) -> Result<(), ApiError> {
        if !is_private_session(id) {
            return Ok(());
        }
        let (root, _) = self.private_root(id).await?;
        let mut a = self.private.lock();
        if a.purging.contains(&root) {
            return Err(ApiError::NotFound(format!("session {id} not found")));
        }
        a.detached.remove(&root);
        Ok(())
    }

    /// Erases the whole conversation `id` belongs to.
    pub(super) async fn delete_private(&self, id: &str) -> Result<(), ApiError> {
        let (root, members) = self.private_root(id).await?;
        self.private.lock().purging.insert(root.clone());
        self.purge(&root, members).await
    }

    async fn purge(&self, root: &str, members: Vec<String>) -> Result<(), ApiError> {
        let mut res = Ok(());
        {
            let mut runs = self.skill_runs.lock().await;
            for t in members.iter().filter_map(|id| runs.remove(id)).flatten() {
                t.cancel();
            }
        }
        for id in &members {
            self.retries.lock().await.remove(id);
            match self.delete_one(id).await {
                // Subagents go with their parent.
                Ok(()) | Err(ApiError::NotFound(_)) => {}
                Err(e) => res = Err(e),
            }
        }
        let mut a = self.private.lock();
        a.purging.remove(root);
        if res.is_ok() {
            a.detached.remove(root);
            for id in &members {
                a.touched.remove(id);
            }
        }
        res
    }

    /// Erases every private conversation past its limits; returns how many.
    pub async fn reap_private(&self, limits: Limits) -> usize {
        let Some(db) = self.registry.private.get() else {
            return 0;
        };
        if let Err(e) = db.sweep_unsent_attachments(UNSENT_FILES_MS).await {
            tracing::warn!(error = %e, "unsent private files not removed");
        }
        let groups = match self.private_groups().await {
            Ok(g) => g,
            Err(e) => {
                tracing::warn!(error = %e, "private chats not checked");
                return 0;
            }
        };
        let mut erased = 0;
        for (root, members) in groups {
            let watched = {
                let hubs = self.hubs.lock().await;
                members
                    .iter()
                    .filter_map(|id| hubs.get(id))
                    .any(|h| h.subscribers() > 0)
            };
            if !self.expired(&root, &members, watched, limits) {
                continue;
            }
            match self.purge(&root, members).await {
                Ok(()) => erased += 1,
                // Tried again at the next tick.
                Err(e) => tracing::warn!(error = %e, "a private chat was not erased"),
            }
        }
        erased
    }

    /// Whether to erase the conversation now (it is then marked, so that no page opens it).
    fn expired(&self, root: &str, members: &[String], watched: bool, limits: Limits) -> bool {
        let now = Instant::now();
        let mut a = self.private.lock();
        if a.purging.contains(root) {
            return false;
        }
        let last = members.iter().filter_map(|id| a.touched.get(id)).max();
        let idle = match last {
            Some(t) => now.duration_since(*t) >= limits.inactive,
            None => {
                a.touched.insert(root.to_string(), now);
                false
            }
        };
        let left = if watched {
            a.detached.remove(root);
            false
        } else {
            let since = *a.detached.entry(root.to_string()).or_insert(now);
            now.duration_since(since) >= limits.detached
        };
        let expired = idle || left;
        if expired {
            a.purging.insert(root.to_string());
        }
        expired
    }

    /// Looks for expired private chats until the server shuts down.
    pub(crate) fn init_private_reaper(&self) {
        let me = self.me.clone();
        let closing = self.closing.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = tokio::time::sleep(TICK) => {}
                    _ = closing.cancelled() => return,
                }
                let Some(m) = me.upgrade() else { return };
                m.reap_private(Limits::default()).await;
            }
        });
    }
}
