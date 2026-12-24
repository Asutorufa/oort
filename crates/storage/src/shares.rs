//! Snapshots shared by link (`shared_snapshots`, #305).

use async_trait::async_trait;
use oort_agent::StoreError;
use sqlx::Row;
use sqlx::sqlite::SqliteRow;

use crate::{SqliteSessionStore, backend, classify};

/// A shared link, without what it shows.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SharedSnapshot {
    pub id: String,
    pub token: String,
    /// `conversation`, `canvas`, `bot`, `preset` or `prompt_template`.
    pub kind: String,
    pub title: String,
    pub size_bytes: i64,
    pub created_at: i64,
    pub expires_at: Option<i64>,
    pub revoked_at: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct NewSharedSnapshot<'a> {
    pub id: &'a str,
    pub token: &'a str,
    pub kind: &'a str,
    pub title: &'a str,
    pub payload_json: &'a str,
    pub created_at: i64,
    pub expires_at: Option<i64>,
}

#[async_trait]
pub trait ShareStore: Send + Sync {
    async fn insert_share(&self, share: NewSharedSnapshot<'_>) -> Result<(), StoreError>;
    /// Newest first.
    async fn list_shares(&self) -> Result<Vec<SharedSnapshot>, StoreError>;
    /// What a link shows at `now`; `None` if it is unknown, expired or revoked.
    async fn open_share(&self, token: &str, now: i64) -> Result<Option<String>, StoreError>;
    /// Changes when a link ends; `false` if there is none that could still be changed.
    async fn set_share_expiry(&self, id: &str, expires_at: Option<i64>)
    -> Result<bool, StoreError>;
    /// Ends a link for good; its entry stays. `false` if there is none to end.
    async fn revoke_share(&self, id: &str, now: i64) -> Result<bool, StoreError>;
    async fn delete_share(&self, id: &str) -> Result<bool, StoreError>;
}

fn row(r: &SqliteRow) -> SharedSnapshot {
    SharedSnapshot {
        id: r.get("id"),
        token: r.get("token"),
        kind: r.get("kind"),
        title: r.get("title"),
        size_bytes: r.get("size_bytes"),
        created_at: r.get("created_at"),
        expires_at: r.get("expires_at"),
        revoked_at: r.get("revoked_at"),
    }
}

#[async_trait]
impl ShareStore for SqliteSessionStore {
    async fn insert_share(&self, s: NewSharedSnapshot<'_>) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO shared_snapshots \
             (id, token, kind, title, payload_json, created_at, expires_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(s.id)
        .bind(s.token)
        .bind(s.kind)
        .bind(s.title)
        .bind(s.payload_json)
        .bind(s.created_at)
        .bind(s.expires_at)
        .execute(&self.write_pool)
        .await
        .map_err(classify)?;
        Ok(())
    }

    async fn list_shares(&self) -> Result<Vec<SharedSnapshot>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, token, kind, title, length(CAST(payload_json AS BLOB)) AS size_bytes, \
             created_at, expires_at, revoked_at \
             FROM shared_snapshots ORDER BY created_at DESC, rowid DESC",
        )
        .fetch_all(&self.read_pool)
        .await
        .map_err(backend)?;
        Ok(rows.iter().map(row).collect())
    }

    async fn open_share(&self, token: &str, now: i64) -> Result<Option<String>, StoreError> {
        sqlx::query_scalar(
            "SELECT payload_json FROM shared_snapshots \
             WHERE token = ? AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at > ?)",
        )
        .bind(token)
        .bind(now)
        .fetch_optional(&self.read_pool)
        .await
        .map_err(backend)
    }

    async fn set_share_expiry(
        &self,
        id: &str,
        expires_at: Option<i64>,
    ) -> Result<bool, StoreError> {
        let done = sqlx::query(
            "UPDATE shared_snapshots SET expires_at = ? WHERE id = ? AND revoked_at IS NULL",
        )
        .bind(expires_at)
        .bind(id)
        .execute(&self.write_pool)
        .await
        .map_err(classify)?;
        Ok(done.rows_affected() > 0)
    }

    async fn revoke_share(&self, id: &str, now: i64) -> Result<bool, StoreError> {
        let done = sqlx::query(
            "UPDATE shared_snapshots SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL",
        )
        .bind(now)
        .bind(id)
        .execute(&self.write_pool)
        .await
        .map_err(classify)?;
        Ok(done.rows_affected() > 0)
    }

    async fn delete_share(&self, id: &str) -> Result<bool, StoreError> {
        let done = sqlx::query("DELETE FROM shared_snapshots WHERE id = ?")
            .bind(id)
            .execute(&self.write_pool)
            .await
            .map_err(classify)?;
        Ok(done.rows_affected() > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_link_ends_and_never_changes() {
        let store = SqliteSessionStore::in_memory().await.unwrap();
        let share = |id: &'static str, token: &'static str, expires_at| NewSharedSnapshot {
            id,
            token,
            kind: "canvas",
            title: "Demo",
            payload_json: "{\"é\":1}",
            created_at: 10,
            expires_at,
        };
        store.insert_share(share("a", "ta", None)).await.unwrap();
        store
            .insert_share(share("b", "tb", Some(100)))
            .await
            .unwrap();
        assert!(store.insert_share(share("c", "ta", None)).await.is_err());

        let list = store.list_shares().await.unwrap();
        assert_eq!(
            list.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
            ["b", "a"]
        );
        assert_eq!(list[0].size_bytes, 8);

        let open = async |token: &str, now| store.open_share(token, now).await.unwrap().is_some();
        assert!(open("ta", 1_000).await && open("tb", 99).await);
        assert!(!open("tb", 100).await && !open("other", 0).await);
        assert!(store.set_share_expiry("b", Some(200)).await.unwrap());
        assert!(open("tb", 150).await);

        for column in ["payload_json", "token", "title"] {
            let sql = format!("UPDATE shared_snapshots SET {column} = 'x' WHERE id = 'a'");
            let r = sqlx::query(&sql).execute(&store.write_pool).await;
            assert!(r.unwrap_err().to_string().contains("cannot be changed"));
        }

        assert!(store.revoke_share("a", 50).await.unwrap());
        assert!(!open("ta", 51).await);
        assert!(!store.revoke_share("a", 60).await.unwrap());
        assert!(!store.set_share_expiry("a", None).await.unwrap());
        let undo = sqlx::query("UPDATE shared_snapshots SET revoked_at = NULL WHERE id = 'a'")
            .execute(&store.write_pool)
            .await;
        assert!(undo.is_err());
        assert_eq!(store.list_shares().await.unwrap()[1].revoked_at, Some(50));

        assert!(store.delete_share("a").await.unwrap());
        assert!(!store.delete_share("a").await.unwrap());
        assert_eq!(store.list_shares().await.unwrap().len(), 1);
    }
}
