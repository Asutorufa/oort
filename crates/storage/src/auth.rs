//! Inbound authentication records (#108): browser login sessions and personal API tokens.
//!
//! Secrets never reach the database: callers pass the SHA-256 digest (hex) of each token, and
//! look records up by digest.

use async_trait::async_trait;
use oort_agent::StoreError;
use serde::Serialize;
use sqlx::Row;
use sqlx::sqlite::SqliteRow;

use crate::{SqliteSessionStore, backend, now_ms};

/// One browser login.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AuthSessionRecord {
    pub id: String,
    pub user_agent: Option<String>,
    pub ip: Option<String>,
    pub created_at: i64,
    pub last_seen_at: i64,
    pub expires_at: i64,
}

/// One personal API token (without its secret).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ApiTokenRecord {
    pub id: String,
    pub name: String,
    /// The first characters of the token, to recognize it (`oort_pat_3d1b`).
    pub prefix: String,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
    pub expires_at: Option<i64>,
}

/// A login session to create.
#[derive(Debug, Clone)]
pub struct NewAuthSession {
    pub id: String,
    pub token_hash: String,
    pub user_agent: Option<String>,
    pub ip: Option<String>,
    pub expires_at: i64,
}

/// An API token to create.
#[derive(Debug, Clone)]
pub struct NewApiToken {
    pub id: String,
    pub name: String,
    pub prefix: String,
    pub token_hash: String,
    pub expires_at: Option<i64>,
}

#[async_trait]
pub trait AuthStore: Send + Sync {
    async fn create_auth_session(&self, s: NewAuthSession) -> Result<(), StoreError>;
    /// The unexpired session with this token digest.
    async fn find_auth_session(
        &self,
        token_hash: &str,
    ) -> Result<Option<AuthSessionRecord>, StoreError>;
    /// Marks the session seen now and moves its expiry (sliding TTL).
    async fn touch_auth_session(
        &self,
        id: &str,
        ip: Option<&str>,
        expires_at: i64,
    ) -> Result<(), StoreError>;
    /// Unexpired sessions, most recently seen first.
    async fn list_auth_sessions(&self) -> Result<Vec<AuthSessionRecord>, StoreError>;
    /// Whether a session was removed.
    async fn delete_auth_session(&self, id: &str) -> Result<bool, StoreError>;
    /// Removes every session; returns how many there were.
    async fn delete_all_auth_sessions(&self) -> Result<u64, StoreError>;

    async fn create_api_token(&self, t: NewApiToken) -> Result<ApiTokenRecord, StoreError>;
    /// The unexpired token with this digest.
    async fn find_api_token(&self, token_hash: &str) -> Result<Option<ApiTokenRecord>, StoreError>;
    async fn touch_api_token(&self, id: &str) -> Result<(), StoreError>;
    async fn list_api_tokens(&self) -> Result<Vec<ApiTokenRecord>, StoreError>;
    async fn delete_api_token(&self, id: &str) -> Result<bool, StoreError>;
}

fn session_row(r: &SqliteRow) -> AuthSessionRecord {
    AuthSessionRecord {
        id: r.get("id"),
        user_agent: r.get("user_agent"),
        ip: r.get("ip"),
        created_at: r.get("created_at"),
        last_seen_at: r.get("last_seen_at"),
        expires_at: r.get("expires_at"),
    }
}

fn token_row(r: &SqliteRow) -> ApiTokenRecord {
    ApiTokenRecord {
        id: r.get("id"),
        name: r.get("name"),
        prefix: r.get("prefix"),
        created_at: r.get("created_at"),
        last_used_at: r.get("last_used_at"),
        expires_at: r.get("expires_at"),
    }
}

const SESSION_COLS: &str = "id, user_agent, ip, created_at, last_seen_at, expires_at";
const TOKEN_COLS: &str = "id, name, prefix, created_at, last_used_at, expires_at";

#[async_trait]
impl AuthStore for SqliteSessionStore {
    async fn create_auth_session(&self, s: NewAuthSession) -> Result<(), StoreError> {
        let now = now_ms();
        // Expired sessions are dropped whenever a new one starts.
        sqlx::query("DELETE FROM auth_sessions WHERE expires_at <= ?")
            .bind(now)
            .execute(&self.write_pool)
            .await
            .map_err(backend)?;
        sqlx::query(
            "INSERT INTO auth_sessions (id, token_hash, user_agent, ip, created_at, last_seen_at, expires_at)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&s.id)
        .bind(&s.token_hash)
        .bind(&s.user_agent)
        .bind(&s.ip)
        .bind(now)
        .bind(now)
        .bind(s.expires_at)
        .execute(&self.write_pool)
        .await
        .map_err(backend)?;
        Ok(())
    }

    async fn find_auth_session(
        &self,
        token_hash: &str,
    ) -> Result<Option<AuthSessionRecord>, StoreError> {
        let row = sqlx::query(&format!(
            "SELECT {SESSION_COLS} FROM auth_sessions WHERE token_hash = ? AND expires_at > ?"
        ))
        .bind(token_hash)
        .bind(now_ms())
        .fetch_optional(&self.read_pool)
        .await
        .map_err(backend)?;
        Ok(row.as_ref().map(session_row))
    }

    async fn touch_auth_session(
        &self,
        id: &str,
        ip: Option<&str>,
        expires_at: i64,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE auth_sessions SET last_seen_at = ?, ip = COALESCE(?, ip), expires_at = ? WHERE id = ?",
        )
        .bind(now_ms())
        .bind(ip)
        .bind(expires_at)
        .bind(id)
        .execute(&self.write_pool)
        .await
        .map_err(backend)?;
        Ok(())
    }

    async fn list_auth_sessions(&self) -> Result<Vec<AuthSessionRecord>, StoreError> {
        let rows = sqlx::query(&format!(
            "SELECT {SESSION_COLS} FROM auth_sessions WHERE expires_at > ? ORDER BY last_seen_at DESC"
        ))
        .bind(now_ms())
        .fetch_all(&self.read_pool)
        .await
        .map_err(backend)?;
        Ok(rows.iter().map(session_row).collect())
    }

    async fn delete_auth_session(&self, id: &str) -> Result<bool, StoreError> {
        let r = sqlx::query("DELETE FROM auth_sessions WHERE id = ?")
            .bind(id)
            .execute(&self.write_pool)
            .await
            .map_err(backend)?;
        Ok(r.rows_affected() > 0)
    }

    async fn delete_all_auth_sessions(&self) -> Result<u64, StoreError> {
        let r = sqlx::query("DELETE FROM auth_sessions")
            .execute(&self.write_pool)
            .await
            .map_err(backend)?;
        Ok(r.rows_affected())
    }

    async fn create_api_token(&self, t: NewApiToken) -> Result<ApiTokenRecord, StoreError> {
        let now = now_ms();
        sqlx::query(
            "INSERT INTO api_tokens (id, name, prefix, token_hash, created_at, expires_at)
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(&t.id)
        .bind(&t.name)
        .bind(&t.prefix)
        .bind(&t.token_hash)
        .bind(now)
        .bind(t.expires_at)
        .execute(&self.write_pool)
        .await
        .map_err(backend)?;
        Ok(ApiTokenRecord {
            id: t.id,
            name: t.name,
            prefix: t.prefix,
            created_at: now,
            last_used_at: None,
            expires_at: t.expires_at,
        })
    }

    async fn find_api_token(&self, token_hash: &str) -> Result<Option<ApiTokenRecord>, StoreError> {
        let row = sqlx::query(&format!(
            "SELECT {TOKEN_COLS} FROM api_tokens
             WHERE token_hash = ? AND (expires_at IS NULL OR expires_at > ?)"
        ))
        .bind(token_hash)
        .bind(now_ms())
        .fetch_optional(&self.read_pool)
        .await
        .map_err(backend)?;
        Ok(row.as_ref().map(token_row))
    }

    async fn touch_api_token(&self, id: &str) -> Result<(), StoreError> {
        sqlx::query("UPDATE api_tokens SET last_used_at = ? WHERE id = ?")
            .bind(now_ms())
            .bind(id)
            .execute(&self.write_pool)
            .await
            .map_err(backend)?;
        Ok(())
    }

    async fn list_api_tokens(&self) -> Result<Vec<ApiTokenRecord>, StoreError> {
        let rows = sqlx::query(&format!(
            "SELECT {TOKEN_COLS} FROM api_tokens ORDER BY created_at DESC"
        ))
        .fetch_all(&self.read_pool)
        .await
        .map_err(backend)?;
        Ok(rows.iter().map(token_row).collect())
    }

    async fn delete_api_token(&self, id: &str) -> Result<bool, StoreError> {
        let r = sqlx::query("DELETE FROM api_tokens WHERE id = ?")
            .bind(id)
            .execute(&self.write_pool)
            .await
            .map_err(backend)?;
        Ok(r.rows_affected() > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn sessions_and_tokens_roundtrip() {
        let s = SqliteSessionStore::in_memory().await.unwrap();
        let far = now_ms() + 60_000;
        s.create_auth_session(NewAuthSession {
            id: "s1".into(),
            token_hash: "h1".into(),
            user_agent: Some("ua".into()),
            ip: Some("1.2.3.4".into()),
            expires_at: far,
        })
        .await
        .unwrap();
        s.create_auth_session(NewAuthSession {
            id: "old".into(),
            token_hash: "h0".into(),
            user_agent: None,
            ip: None,
            expires_at: now_ms() - 1,
        })
        .await
        .unwrap();
        assert_eq!(s.find_auth_session("h1").await.unwrap().unwrap().id, "s1");
        assert!(
            s.find_auth_session("h0").await.unwrap().is_none(),
            "expired"
        );
        assert_eq!(s.list_auth_sessions().await.unwrap().len(), 1);
        s.touch_auth_session("s1", Some("5.6.7.8"), far + 1)
            .await
            .unwrap();
        let rec = s.find_auth_session("h1").await.unwrap().unwrap();
        assert_eq!(rec.ip.as_deref(), Some("5.6.7.8"));
        assert_eq!(rec.expires_at, far + 1);
        assert!(s.delete_auth_session("s1").await.unwrap());
        assert!(!s.delete_auth_session("s1").await.unwrap());

        let t = s
            .create_api_token(NewApiToken {
                id: "t1".into(),
                name: "CI".into(),
                prefix: "oort_pat_ab".into(),
                token_hash: "th".into(),
                expires_at: None,
            })
            .await
            .unwrap();
        assert_eq!(s.find_api_token("th").await.unwrap(), Some(t));
        s.touch_api_token("t1").await.unwrap();
        assert!(s.list_api_tokens().await.unwrap()[0].last_used_at.is_some());
        assert!(s.delete_api_token("t1").await.unwrap());
        assert!(s.find_api_token("th").await.unwrap().is_none());
    }
}
