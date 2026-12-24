//! The chats a bot may write to first: messaging-app chats bound to its sessions, and its
//! ordinary sessions in the web UI, whose key is `(web, session id, '')`.

use oort_agent::StoreError;
use sqlx::SqliteConnection;

use super::{ChatKey, ChatState};
use crate::notifications::{ChannelBinding, WEB_CHANNEL};
use crate::{SqliteSessionStore, classify};

/// A chat of a bot and how things stand there, read at once.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct BotChat {
    /// Made up for a chat of the web UI, which has no row of its own.
    #[sqlx(flatten)]
    pub binding: ChannelBinding,
    #[sqlx(flatten)]
    pub state: ChatState,
    /// Its session's.
    pub title: String,
    pub archived: bool,
    /// The user's last words, in the chat or its session (Unix milliseconds).
    pub last_user_at: Option<i64>,
}

impl BotChat {
    pub fn key(&self) -> ChatKey {
        ChatKey::from(&self.binding)
    }
}

/// A session as the binding of a chat of the web UI. The channel's id is [`WEB_CHANNEL`].
const WEB_BINDING: &str = "SELECT s.id AS id, 'web' AS channel_id, s.id AS external_chat_id, \
    '' AS external_thread_id, s.id AS session_id, NULL AS last_message_id, 1 AS is_direct, \
    NULL AS last_inbound_at, s.created_at AS created_at, s.updated_at AS updated_at \
    FROM sessions s";

/// Which sessions with a bot are such chats: those where only the user talks to it. Not one bound
/// to a messaging-app chat (it is that chat), or that a group was ever in; nor what runs by
/// itself. Private chats are in a database of their own.
const WEB_CHAT: &str = "NOT s.archived AND NOT s.deleting AND NOT s.is_branch_hidden \
    AND s.parent_session_id IS NULL \
    AND json_extract(s.config_json, '$.prefix_source.outreach') IS NULL \
    AND NOT EXISTS (SELECT 1 FROM session_automation a WHERE a.session_id = s.id) \
    AND NOT EXISTS (SELECT 1 FROM channel_session_bindings b WHERE b.session_id = s.id) \
    AND NOT EXISTS (SELECT 1 FROM group_sessions g WHERE g.session_id = s.id)";

const BOT: &str = "json_extract(s.config_json, '$.memory.bot_id')";

impl SqliteSessionStore {
    pub(super) async fn read_bot_chats(&self, bot_id: &str) -> Result<Vec<BotChat>, StoreError> {
        // The last message that is really the user's is near the end: read backwards.
        sqlx::query_as(&format!(
            "WITH chats AS ( \
                 SELECT b.id, b.channel_id, b.external_chat_id, b.external_thread_id, \
                     b.session_id, b.last_message_id, b.is_direct, b.last_inbound_at, \
                     b.created_at, b.updated_at \
                 FROM channel_session_bindings b JOIN sessions s ON s.id = b.session_id \
                 WHERE {BOT} = ?1 \
                 UNION ALL {WEB_BINDING} WHERE {BOT} = ?1 AND {WEB_CHAT}) \
             SELECT c.*, s.title, s.archived, x.chat_id IS NOT NULL AS muted, \
                 COALESCE(p.unanswered, 0) AS unanswered, p.last_sent_at, \
                 NULLIF(MAX(COALESCE(c.last_inbound_at, 0), COALESCE(( \
                     SELECT m.created_at FROM messages m \
                     WHERE m.session_id = c.session_id AND m.role = 'user' \
                     AND NOT EXISTS (SELECT 1 FROM message_tags t \
                         WHERE t.session_id = m.session_id AND t.seq = m.seq) \
                     ORDER BY m.seq DESC LIMIT 1), 0)), 0) AS last_user_at \
             FROM chats c JOIN sessions s ON s.id = c.session_id \
             LEFT JOIN proactive_mutes x ON x.channel_id = c.channel_id \
                 AND x.chat_id = c.external_chat_id AND x.thread_id = c.external_thread_id \
             LEFT JOIN proactive_chats p ON p.bot_id = ?1 AND p.channel_id = c.channel_id \
                 AND p.chat_id = c.external_chat_id AND p.thread_id = c.external_thread_id \
             ORDER BY COALESCE(last_user_at, 0) DESC, c.updated_at DESC, c.id"
        ))
        .bind(bot_id)
        .fetch_all(&self.read_pool)
        .await
        .map_err(classify)
    }

    pub(super) async fn read_web_chat(
        &self,
        session_id: &str,
    ) -> Result<Option<ChannelBinding>, StoreError> {
        sqlx::query_as(&format!(
            "{WEB_BINDING} WHERE s.id = ? AND {BOT} IS NOT NULL AND {WEB_CHAT}"
        ))
        .bind(session_id)
        .fetch_optional(&self.read_pool)
        .await
        .map_err(classify)
    }
}

/// Editing a message or switching branches goes on with the same conversation in another session:
/// what is kept about the chat, its follow-ups and the choice of it go along.
pub(crate) async fn move_web_chat(
    conn: &mut SqliteConnection,
    from: &str,
    to: &str,
) -> Result<(), StoreError> {
    for (table, column) in [
        ("proactive_chats", ""),
        ("proactive_mutes", ""),
        ("proactive_runs", ""),
        ("proactive_followups", ""),
        ("proactive_settings", "heartbeat_"),
    ] {
        sqlx::query(&format!(
            "UPDATE OR REPLACE {table} SET {column}chat_id = ?2 \
             WHERE {column}channel_id = ?3 AND {column}chat_id = ?1"
        ))
        .bind(from)
        .bind(to)
        .bind(WEB_CHANNEL)
        .execute(&mut *conn)
        .await
        .map_err(classify)?;
    }
    Ok(())
}

/// Drops what is kept about the chat of a session that is deleted. A bot that was told to look
/// there goes back to the chat last heard from.
pub(crate) async fn forget_web_chat(
    conn: &mut SqliteConnection,
    session_id: &str,
) -> Result<(), StoreError> {
    for q in [
        "DELETE FROM proactive_chats WHERE channel_id = ?2 AND chat_id = ?1",
        "DELETE FROM proactive_mutes WHERE channel_id = ?2 AND chat_id = ?1",
        "DELETE FROM proactive_followups WHERE channel_id = ?2 AND chat_id = ?1",
        "UPDATE proactive_settings SET heartbeat_channel_id = NULL, heartbeat_chat_id = NULL, \
         heartbeat_thread_id = NULL WHERE heartbeat_channel_id = ?2 AND heartbeat_chat_id = ?1",
    ] {
        sqlx::query(q)
            .bind(session_id)
            .bind(WEB_CHANNEL)
            .execute(&mut *conn)
            .await
            .map_err(classify)?;
    }
    Ok(())
}
