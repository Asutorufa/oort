//! Proactive outreach (#293): notes of what a bot sent by itself, marked as such; when each bot
//! may do so, and how it went ([`gate`]).

use std::collections::BTreeMap;

use async_trait::async_trait;
use oort_agent::StoreError;
use oort_llm::Message;
use serde::{Deserialize, Serialize};
use sqlx::SqliteConnection;

pub use chats::BotChat;
pub use dream::{DreamPlan, DreamStore};
pub use followups::{FollowUp, FollowUpStore, NewFollowUp};
pub use gate::{
    ChatKey, ChatState, NewRun, OutreachStore, ProactiveRun, ProactiveSettings, RunEnd,
};
pub use state::BotStateStore;

pub(crate) use chats::{forget_web_chat, move_web_chat};

use crate::{SqliteSessionStore, backend, classify, insert_message, touch};

mod chats;
mod dream;
mod followups;
mod gate;
mod state;
#[cfg(test)]
mod tests;

/// The [`MessageTag::source`] of outreach notes.
pub const OUTREACH: &str = "proactive_outreach";

/// What a stored message is besides its role.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageTag {
    pub source: String,
    /// The words as they were sent, without what the note says around them for the model.
    pub text: String,
}

#[async_trait]
pub trait ProactiveStore: Send + Sync {
    /// Appends `message` at `seq` together with its tag.
    async fn append_tagged_message(
        &self,
        session_id: &str,
        seq: u64,
        message: &Message,
        tag: &MessageTag,
    ) -> Result<(), StoreError>;
    /// The tagged messages of a session, by seq.
    async fn message_tags(
        &self,
        session_id: &str,
    ) -> Result<BTreeMap<usize, MessageTag>, StoreError>;
}

#[async_trait]
impl ProactiveStore for SqliteSessionStore {
    async fn append_tagged_message(
        &self,
        session_id: &str,
        seq: u64,
        message: &Message,
        tag: &MessageTag,
    ) -> Result<(), StoreError> {
        let mut tx = self
            .write_pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(backend)?;
        let fts_tools = self.fts_include_tools();
        insert_message(&mut tx, session_id, seq, message, None, fts_tools).await?;
        sqlx::query("INSERT INTO message_tags (session_id, seq, source, text) VALUES (?, ?, ?, ?)")
            .bind(session_id)
            .bind(seq as i64)
            .bind(&tag.source)
            .bind(&tag.text)
            .execute(&mut *tx)
            .await
            .map_err(classify)?;
        touch(&mut tx, session_id).await?;
        tx.commit().await.map_err(backend)
    }

    async fn message_tags(
        &self,
        session_id: &str,
    ) -> Result<BTreeMap<usize, MessageTag>, StoreError> {
        let rows: Vec<(i64, String, String)> =
            sqlx::query_as("SELECT seq, source, text FROM message_tags WHERE session_id = ?")
                .bind(session_id)
                .fetch_all(&self.read_pool)
                .await
                .map_err(classify)?;
        Ok(rows
            .into_iter()
            .map(|(seq, source, text)| (seq as usize, MessageTag { source, text }))
            .collect())
    }
}

/// Gives a fork the tags of the messages it took over from `from`.
pub(crate) async fn copy_tags(
    conn: &mut SqliteConnection,
    from: &str,
    to: &str,
) -> Result<(), StoreError> {
    sqlx::query(
        "INSERT INTO message_tags (session_id, seq, source, text) \
         SELECT new.session_id, t.seq, t.source, t.text FROM message_tags t \
         JOIN messages old ON old.session_id = t.session_id AND old.seq = t.seq \
         JOIN messages new ON new.session_id = ?2 AND new.seq = t.seq \
             AND new.content_json = old.content_json \
         WHERE t.session_id = ?1",
    )
    .bind(from)
    .bind(to)
    .execute(conn)
    .await
    .map_err(classify)?;
    Ok(())
}
