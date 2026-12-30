//! Private chats (#278): an in-memory database beside the one on disk, and stores that send
//! each session to the database it belongs to.
//!
//! The in-memory database is a complete [`SqliteSessionStore`], so a private session behaves
//! like any other while it exists. Ids decide where things go ([`is_private_session`],
//! [`is_private_attachment`]); lists and searches only ever read the database on disk, so
//! private sessions show up in none of them.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use oort_agent::{
    AgentState, ApprovalPolicyKind, CompactionCheckpoint, HandoffStatus, HistoryMessage,
    HistorySearchHit, HistorySearchQuery, HistorySearchScope, LlmCallStats, NewSession,
    PrefixUpdate, ReasoningEffort, ServerToolConfig, SessionGroups, SessionGroupsQuery, SessionId,
    SessionListQuery, SessionMeta, SessionMode, SessionNotice, SessionPage, SessionSearchHit,
    SessionSnapshot, SessionStore, StepDelta, StoreError, StoredSession, TitleSource,
    ToolOutputBlob, ToolOutputBlobStore, is_private_session,
};
use oort_llm::{Message, Usage};
use sqlx::ConnectOptions;
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection};
use tokio::sync::OnceCell;

use crate::attachments::{
    Attachment, AttachmentStore, NewAttachment, NewDeliverable, StagedFile, StagedUpload,
    is_private_attachment,
};
use crate::pools::Pools;
use crate::{SqliteSessionStore, backend, classify};

/// The in-memory database of private chats, opened when the first one is created.
///
/// Attachments are streamed from files, so theirs live in a directory of their own, which is
/// removed with the last reference to this store.
#[derive(Debug)]
pub struct PrivateStore {
    files: PathBuf,
    db: OnceCell<Opened>,
}

#[derive(Debug)]
struct Opened {
    store: Arc<SqliteSessionStore>,
    /// Never used, only kept open. The database lives as long as any connection to it, and the
    /// pool replaces its own when a request is dropped at the wrong moment (a page reload).
    _keeper: Mutex<SqliteConnection>,
}

impl PrivateStore {
    pub fn new(files: impl Into<PathBuf>) -> Self {
        Self {
            files: files.into(),
            db: OnceCell::new(),
        }
    }

    /// The database, opened now if it was not needed before.
    pub async fn open(&self) -> Result<&Arc<SqliteSessionStore>, StoreError> {
        let opened = self
            .db
            .get_or_try_init(|| async {
                // Every connection made from these options shares one database. Large sorts must not spill into temporary files either.
                let opts = SqliteConnectOptions::from_str("sqlite::memory:")
                    .map_err(backend)?
                    .pragma("temp_store", "MEMORY");
                let keeper = opts.connect().await.map_err(backend)?;
                let mut db =
                    SqliteSessionStore::from_pools(Pools::open_memory(opts).await?, true).await?;
                db.private = true;
                Ok::<_, StoreError>(Opened {
                    store: Arc::new(db.with_attachments_dir(&self.files)),
                    _keeper: Mutex::new(keeper),
                })
            })
            .await?;
        Ok(&opened.store)
    }

    /// The database, if any private chat was ever started.
    pub fn get(&self) -> Option<&Arc<SqliteSessionStore>> {
        self.db.get().map(|o| &o.store)
    }

    /// The database of a private session that should exist.
    fn existing(&self, id: &str) -> Result<&Arc<SqliteSessionStore>, StoreError> {
        self.get()
            .ok_or_else(|| StoreError::NotFound(id.to_string()))
    }

    /// Where the files of private chats are kept.
    pub fn files_dir(&self) -> &Path {
        &self.files
    }

    /// Removes every file of private chats, such as what a crash left behind.
    pub fn remove_files(&self) {
        if let Err(e) = std::fs::remove_dir_all(&self.files)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(dir = %self.files.display(), error = %e, "private files not removed");
        }
    }
}

impl SqliteSessionStore {
    /// Every session grouped by the conversation it belongs to: the first branch of its messages
    /// (for a subagent, that of its topmost parent). A root sorts before its members.
    pub async fn conversations(&self) -> Result<BTreeMap<SessionId, Vec<SessionId>>, StoreError> {
        let rows: Vec<(String, String)> = sqlx::query_as(
            "WITH RECURSIVE top(id, root) AS (\
               SELECT id, COALESCE(branch_root_id, id) FROM sessions \
                 WHERE parent_session_id IS NULL \
               UNION ALL \
               SELECT s.id, t.root FROM sessions s JOIN top t ON s.parent_session_id = t.id) \
             SELECT root, id FROM top ORDER BY root, id <> root, id",
        )
        .fetch_all(self.pool())
        .await
        .map_err(backend)?;
        let mut out = BTreeMap::<_, Vec<_>>::new();
        for (root, id) in rows {
            out.entry(root).or_default().push(id);
        }
        Ok(out)
    }
}

impl Drop for PrivateStore {
    fn drop(&mut self) {
        if self.get().is_some() {
            self.remove_files();
        }
    }
}

/// `disk`, except for what belongs to private chats.
pub struct Routed<S: ?Sized> {
    disk: Arc<S>,
    private: Arc<PrivateStore>,
}

impl<S: ?Sized> Routed<S> {
    pub fn new(disk: Arc<S>, private: Arc<PrivateStore>) -> Self {
        Self { disk, private }
    }
}

impl Routed<dyn SessionStore> {
    fn of(&self, id: &str) -> Result<&dyn SessionStore, StoreError> {
        Ok(if is_private_session(id) {
            self.private.existing(id)?.as_ref()
        } else {
            self.disk.as_ref()
        })
    }
}

/// The rows a session refers to only exist on disk: stand-ins satisfy the foreign keys.
async fn add_references(db: &SqliteSessionStore, meta: &NewSession) -> Result<(), StoreError> {
    if let Some(id) = &meta.lineage.project_id {
        sqlx::query(
            "INSERT OR IGNORE INTO projects (id, name, created_at, updated_at) VALUES (?, '', '', '')",
        )
        .bind(id)
        .execute(db.pool())
        .await
        .map_err(classify)?;
    }
    if let Some(id) = &meta.lineage.workspace_ssh_host_id {
        sqlx::query(
            "INSERT OR IGNORE INTO ssh_hosts (id, name, host, created_at, updated_at) \
             VALUES (?1, ?1, '', '', '')",
        )
        .bind(id)
        .execute(db.pool())
        .await
        .map_err(classify)?;
    }
    if let Some(id) = &meta.lineage.remote_node_id {
        sqlx::query(
            "INSERT OR IGNORE INTO remote_nodes (id, name, created_at, updated_at) \
             VALUES (?1, ?1, '', '')",
        )
        .bind(id)
        .execute(db.pool())
        .await
        .map_err(classify)?;
    }
    Ok(())
}

#[async_trait]
impl SessionStore for Routed<dyn SessionStore> {
    /// Subagents, forks and branches of a private session are private too.
    async fn create_session(
        &self,
        meta: NewSession,
        state: &AgentState,
    ) -> Result<SessionId, StoreError> {
        let private = [
            &meta.id,
            &meta.lineage.parent_session_id,
            &meta.lineage.forked_from,
        ]
        .into_iter()
        .flatten()
        .any(|id| is_private_session(id));
        if !private {
            return self.disk.create_session(meta, state).await;
        }
        let db = self.private.open().await?;
        add_references(db, &meta).await?;
        db.create_session(meta, state).await
    }

    async fn list_sessions(&self) -> Result<Vec<SessionMeta>, StoreError> {
        self.disk.list_sessions().await
    }

    async fn list_sessions_page(&self, q: &SessionListQuery) -> Result<SessionPage, StoreError> {
        self.disk.list_sessions_page(q).await
    }

    async fn session_groups(&self, q: &SessionGroupsQuery) -> Result<SessionGroups, StoreError> {
        self.disk.session_groups(q).await
    }

    async fn search_sessions(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<SessionSearchHit>, StoreError> {
        self.disk.search_sessions(query, limit).await
    }

    async fn list_children(&self, id: &str) -> Result<Vec<SessionMeta>, StoreError> {
        self.of(id)?.list_children(id).await
    }

    async fn load_state(&self, id: &str) -> Result<StoredSession, StoreError> {
        self.of(id)?.load_state(id).await
    }

    async fn append_message(
        &self,
        id: &str,
        seq: u64,
        message: &Message,
        usage: Option<&Usage>,
    ) -> Result<(), StoreError> {
        self.of(id)?.append_message(id, seq, message, usage).await
    }

    async fn save_compaction(
        &self,
        id: &str,
        epoch: u32,
        checkpoint: &CompactionCheckpoint,
    ) -> Result<(), StoreError> {
        self.of(id)?.save_compaction(id, epoch, checkpoint).await
    }

    async fn update_session_status(
        &self,
        id: &str,
        snapshot: &SessionSnapshot,
    ) -> Result<(), StoreError> {
        self.of(id)?.update_session_status(id, snapshot).await
    }

    async fn set_last_error(&self, id: &str, error_json: Option<&str>) -> Result<(), StoreError> {
        self.of(id)?.set_last_error(id, error_json).await
    }

    async fn get_last_error(&self, id: &str) -> Result<Option<String>, StoreError> {
        self.of(id)?.get_last_error(id).await
    }

    async fn add_notice(&self, id: &str, notice: &SessionNotice) -> Result<(), StoreError> {
        self.of(id)?.add_notice(id, notice).await
    }

    async fn list_notices(&self, id: &str) -> Result<Vec<SessionNotice>, StoreError> {
        self.of(id)?.list_notices(id).await
    }

    async fn copy_notices(&self, from: &str, to: &str, messages: usize) -> Result<(), StoreError> {
        self.of(from)?.copy_notices(from, to, messages).await
    }

    async fn save_llm_call(&self, id: &str, stats: &LlmCallStats) -> Result<(), StoreError> {
        self.of(id)?.save_llm_call(id, stats).await
    }

    async fn list_llm_calls(&self, id: &str) -> Result<Vec<LlmCallStats>, StoreError> {
        self.of(id)?.list_llm_calls(id).await
    }

    async fn set_title(&self, id: &str, title: &str) -> Result<(), StoreError> {
        self.of(id)?.set_title(id, title).await
    }

    async fn set_auto_title(&self, id: &str, title: &str) -> Result<bool, StoreError> {
        self.of(id)?.set_auto_title(id, title).await
    }

    async fn set_provisional_title(&self, id: &str, title: &str) -> Result<bool, StoreError> {
        self.of(id)?.set_provisional_title(id, title).await
    }

    async fn replace_title(
        &self,
        id: &str,
        title: &str,
        expected: &str,
        source: TitleSource,
    ) -> Result<bool, StoreError> {
        self.of(id)?
            .replace_title(id, title, expected, source)
            .await
    }

    async fn set_approval_policy(
        &self,
        id: &str,
        policy: ApprovalPolicyKind,
    ) -> Result<(), StoreError> {
        self.of(id)?.set_approval_policy(id, policy).await
    }

    async fn set_session_mode(&self, id: &str, mode: SessionMode) -> Result<(), StoreError> {
        self.of(id)?.set_session_mode(id, mode).await
    }

    async fn set_handoff_status(
        &self,
        changes: &[(&str, Option<HandoffStatus>)],
    ) -> Result<(), StoreError> {
        if changes.iter().any(|(id, _)| is_private_session(id)) {
            return Err(StoreError::Conflict(
                "private sessions cannot be handed off".into(),
            ));
        }
        self.disk.set_handoff_status(changes).await
    }

    async fn list_handoff_children(&self, id: &str) -> Result<Vec<SessionMeta>, StoreError> {
        self.of(id)?.list_handoff_children(id).await
    }

    async fn set_model(&self, id: &str, model: &str) -> Result<(), StoreError> {
        self.of(id)?.set_model(id, model).await
    }

    async fn update_session_prefix(
        &self,
        id: &str,
        update: &PrefixUpdate,
    ) -> Result<(), StoreError> {
        self.of(id)?.update_session_prefix(id, update).await
    }

    async fn set_reasoning_effort(
        &self,
        id: &str,
        effort: ReasoningEffort,
    ) -> Result<(), StoreError> {
        self.of(id)?.set_reasoning_effort(id, effort).await
    }

    async fn set_server_tools(
        &self,
        id: &str,
        tools: Option<&ServerToolConfig>,
    ) -> Result<(), StoreError> {
        self.of(id)?.set_server_tools(id, tools).await
    }

    async fn set_organization(
        &self,
        id: &str,
        pinned: Option<bool>,
        archived: Option<bool>,
    ) -> Result<(), StoreError> {
        self.of(id)?.set_organization(id, pinned, archived).await
    }

    async fn set_workspace_root(
        &self,
        id: &str,
        workspace_root: Option<&str>,
    ) -> Result<(), StoreError> {
        self.of(id)?.set_workspace_root(id, workspace_root).await
    }

    /// A private session only finds its own messages, never another private session's.
    async fn search_session_history(
        &self,
        query: &HistorySearchQuery,
    ) -> Result<Vec<HistorySearchHit>, StoreError> {
        let id = &query.session_id;
        if is_private_session(id) {
            let own = HistorySearchQuery {
                scope: HistorySearchScope::Current,
                ..query.clone()
            };
            return self
                .private
                .existing(id)?
                .search_session_history(&own)
                .await;
        }
        self.disk.search_session_history(query).await
    }

    async fn read_session_messages(
        &self,
        id: &str,
        from_seq: u64,
        to_seq: u64,
    ) -> Result<Vec<HistoryMessage>, StoreError> {
        self.of(id)?
            .read_session_messages(id, from_seq, to_seq)
            .await
    }

    async fn list_branch_group(&self, root_id: &str) -> Result<Vec<SessionMeta>, StoreError> {
        self.of(root_id)?.list_branch_group(root_id).await
    }

    async fn set_branch_root(&self, id: &str, root_id: &str) -> Result<(), StoreError> {
        self.of(id)?.set_branch_root(id, root_id).await
    }

    async fn switch_active_branch(
        &self,
        root_id: &str,
        target_session_id: &str,
    ) -> Result<(), StoreError> {
        self.of(root_id)?
            .switch_active_branch(root_id, target_session_id)
            .await
    }

    /// A private chat is nobody's reply peer (#320), and has none.
    async fn record_reply_peer(
        &self,
        target_session_id: &str,
        peer_session_id: &str,
    ) -> Result<(), StoreError> {
        if is_private_session(target_session_id) || is_private_session(peer_session_id) {
            return Ok(());
        }
        self.disk
            .record_reply_peer(target_session_id, peer_session_id)
            .await
    }

    async fn is_reply_peer(
        &self,
        target_session_id: &str,
        peer_session_id: &str,
    ) -> Result<bool, StoreError> {
        if is_private_session(target_session_id) || is_private_session(peer_session_id) {
            return Ok(false);
        }
        self.disk
            .is_reply_peer(target_session_id, peer_session_id)
            .await
    }

    async fn delete_session(&self, id: &str) -> Result<(), StoreError> {
        self.of(id)?.delete_session(id).await
    }

    async fn commit_step(&self, id: &str, delta: &StepDelta) -> Result<(), StoreError> {
        self.of(id)?.commit_step(id, delta).await
    }
}

impl Routed<dyn ToolOutputBlobStore> {
    fn of(&self, session_id: &str) -> Result<&dyn ToolOutputBlobStore, StoreError> {
        Ok(if is_private_session(session_id) {
            self.private.existing(session_id)?.as_ref()
        } else {
            self.disk.as_ref()
        })
    }
}

#[async_trait]
impl ToolOutputBlobStore for Routed<dyn ToolOutputBlobStore> {
    async fn save_tool_output_blob(&self, blob: &ToolOutputBlob) -> Result<(), StoreError> {
        self.of(&blob.session_id)?.save_tool_output_blob(blob).await
    }

    async fn get_tool_output_blob(&self, id: &str) -> Result<Option<ToolOutputBlob>, StoreError> {
        if let Some(db) = self.private.get()
            && let Some(blob) = db.get_tool_output_blob(id).await?
        {
            return Ok(Some(blob));
        }
        self.disk.get_tool_output_blob(id).await
    }

    async fn can_access_blob(
        &self,
        session_id: &str,
        blob_session_id: &str,
    ) -> Result<bool, StoreError> {
        self.of(session_id)?
            .can_access_blob(session_id, blob_session_id)
            .await
    }
}

impl Routed<dyn AttachmentStore> {
    fn of_file(&self, id: &str) -> Result<&dyn AttachmentStore, StoreError> {
        Ok(if is_private_attachment(id) {
            self.private.existing(id)?.as_ref()
        } else {
            self.disk.as_ref()
        })
    }

    /// Where a session's files go.
    async fn of_session(&self, id: Option<&str>) -> Result<&dyn AttachmentStore, StoreError> {
        Ok(match id {
            Some(id) if is_private_session(id) => self.private.open().await?.as_ref(),
            _ => self.disk.as_ref(),
        })
    }
}

/// Uploads before a private session exists go to [`PrivateStore::open`] itself.
#[async_trait]
impl AttachmentStore for Routed<dyn AttachmentStore> {
    async fn save_attachment(&self, new: NewAttachment) -> Result<Attachment, StoreError> {
        self.of_session(new.session_id.as_deref())
            .await?
            .save_attachment(new)
            .await
    }

    async fn stage_upload(&self) -> Result<StagedUpload, StoreError> {
        self.disk.stage_upload().await
    }

    async fn commit_upload(
        &self,
        file: StagedFile,
        session_id: Option<String>,
    ) -> Result<Attachment, StoreError> {
        self.disk.commit_upload(file, session_id).await
    }

    async fn clone_attachment(
        &self,
        attachment: &Attachment,
        session_id: &str,
    ) -> Result<Attachment, StoreError> {
        self.of_file(&attachment.id)?
            .clone_attachment(attachment, session_id)
            .await
    }

    async fn save_deliverable(&self, new: NewDeliverable) -> Result<Attachment, StoreError> {
        self.of_session(Some(&new.session_id))
            .await?
            .save_deliverable(new)
            .await
    }

    async fn get_attachment(&self, id: &str) -> Result<Option<Attachment>, StoreError> {
        match self.of_file(id) {
            Ok(store) => store.get_attachment(id).await,
            Err(_) => Ok(None),
        }
    }

    async fn read_attachment(&self, attachment: &Attachment) -> Result<Vec<u8>, StoreError> {
        self.of_file(&attachment.id)?
            .read_attachment(attachment)
            .await
    }

    async fn open_attachment(
        &self,
        attachment: &Attachment,
    ) -> Result<tokio::fs::File, StoreError> {
        self.of_file(&attachment.id)?
            .open_attachment(attachment)
            .await
    }

    async fn claim_attachments(
        &self,
        session_id: &str,
        ids: &[String],
    ) -> Result<Vec<Attachment>, StoreError> {
        self.of_session(Some(session_id))
            .await?
            .claim_attachments(session_id, ids)
            .await
    }

    fn private_dir(&self) -> PathBuf {
        self.disk.private_dir()
    }

    fn channel_staging_dir(&self) -> PathBuf {
        self.disk.channel_staging_dir()
    }

    async fn deliverables_since(
        &self,
        session_id: &str,
        since_ms: i64,
    ) -> Result<Vec<Attachment>, StoreError> {
        self.of_session(Some(session_id))
            .await?
            .deliverables_since(session_id, since_ms)
            .await
    }

    async fn sweep_unsent_attachments(&self, max_age_ms: i64) -> Result<usize, StoreError> {
        self.disk.sweep_unsent_attachments(max_age_ms).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn survives_the_loss_of_a_pooled_connection() {
        let private = PrivateStore::new("unused-private-files");
        let db = private.open().await.unwrap();
        sqlx::query(
            "INSERT INTO projects (id, name, created_at, updated_at) VALUES ('p', '', '', '')",
        )
        .execute(db.pool())
        .await
        .unwrap();
        for _ in 0..3 {
            let conn = db.pool().acquire().await.unwrap();
            conn.close().await.unwrap();
            let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM projects")
                .fetch_one(db.pool())
                .await
                .unwrap();
            assert_eq!(n, 1);
        }
        // Another store has a database of its own.
        let other = PrivateStore::new("unused-private-files");
        let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM projects")
            .fetch_one(other.open().await.unwrap().pool())
            .await
            .unwrap();
        assert_eq!(n, 0);
    }
}
