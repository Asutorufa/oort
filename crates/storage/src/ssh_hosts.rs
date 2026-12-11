//! Saved SSH hosts for remote workspaces (#100). Only connection settings are stored; keys
//! stay in ssh-agent / FIDO2 tokens / `IdentityFile` paths.

use async_trait::async_trait;
use chrono::{SecondsFormat, Utc};
use oort_agent::StoreError;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use sqlx::sqlite::SqliteRow;

use crate::{SqliteSessionStore, classify, found};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SshHost {
    pub id: String,
    /// Display label (`gpu-box`), unique.
    pub name: String,
    /// Hostname, IP address or `~/.ssh/config` alias.
    pub host: String,
    pub port: Option<u16>,
    pub username: Option<String>,
    pub identity_file: Option<String>,
    pub proxy_jump: Option<String>,
    pub default_path: Option<String>,
    /// `yes` (default) or `accept-new`.
    pub strict_host_key: String,
    pub created_at: String,
    pub updated_at: String,
}

/// Fields of a host to create or replace.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SshHostInput {
    pub name: String,
    pub host: String,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub identity_file: Option<String>,
    #[serde(default)]
    pub proxy_jump: Option<String>,
    #[serde(default)]
    pub default_path: Option<String>,
    #[serde(default)]
    pub strict_host_key: Option<String>,
}

#[async_trait]
pub trait SshHostStore: Send + Sync {
    async fn list_ssh_hosts(&self) -> Result<Vec<SshHost>, StoreError>;
    async fn get_ssh_host(&self, id: &str) -> Result<SshHost, StoreError>;
    async fn create_ssh_host(&self, input: SshHostInput) -> Result<SshHost, StoreError>;
    async fn update_ssh_host(&self, id: &str, input: SshHostInput) -> Result<SshHost, StoreError>;
    /// Fails with `Conflict` while a project root still uses the host.
    async fn delete_ssh_host(&self, id: &str) -> Result<(), StoreError>;
    /// Binds (or unbinds) a standalone session's `workspace_root` to a host.
    async fn set_session_ssh_host(
        &self,
        session_id: &str,
        ssh_host_id: Option<&str>,
    ) -> Result<(), StoreError>;
}

fn from_row(r: &SqliteRow) -> SshHost {
    SshHost {
        id: r.get("id"),
        name: r.get("name"),
        host: r.get("host"),
        port: r
            .get::<Option<i64>, _>("port")
            .and_then(|p| u16::try_from(p).ok()),
        username: r.get("username"),
        identity_file: r.get("identity_file"),
        proxy_jump: r.get("proxy_jump"),
        default_path: r.get("default_path"),
        strict_host_key: r.get("strict_host_key"),
        created_at: r.get("created_at"),
        updated_at: r.get("updated_at"),
    }
}

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn strict(input: &SshHostInput) -> &str {
    input.strict_host_key.as_deref().unwrap_or("yes")
}

#[async_trait]
impl SshHostStore for SqliteSessionStore {
    async fn list_ssh_hosts(&self) -> Result<Vec<SshHost>, StoreError> {
        let rows = sqlx::query("SELECT * FROM ssh_hosts ORDER BY name COLLATE NOCASE")
            .fetch_all(&self.read_pool)
            .await
            .map_err(classify)?;
        Ok(rows.iter().map(from_row).collect())
    }

    async fn get_ssh_host(&self, id: &str) -> Result<SshHost, StoreError> {
        sqlx::query("SELECT * FROM ssh_hosts WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.read_pool)
            .await
            .map_err(classify)?
            .map(|r| from_row(&r))
            .ok_or_else(|| StoreError::NotFound(id.to_string()))
    }

    async fn create_ssh_host(&self, input: SshHostInput) -> Result<SshHost, StoreError> {
        let id = uuid::Uuid::now_v7().to_string();
        let ts = now();
        let row = self
            .run_write("create_ssh_host", || async {
                sqlx::query(
                    "INSERT INTO ssh_hosts (id, name, host, port, username, identity_file, proxy_jump, \
             default_path, strict_host_key, created_at, updated_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING *",
                )
                .bind(&id)
                .bind(&input.name)
                .bind(&input.host)
                .bind(input.port.map(i64::from))
                .bind(&input.username)
                .bind(&input.identity_file)
                .bind(&input.proxy_jump)
                .bind(&input.default_path)
                .bind(strict(&input))
                .bind(&ts)
                .bind(&ts)
                .fetch_one(&self.write_pool)
                .await
                .map_err(classify)
            })
            .await?;
        Ok(from_row(&row))
    }

    async fn update_ssh_host(&self, id: &str, input: SshHostInput) -> Result<SshHost, StoreError> {
        self.run_write("update_ssh_host", || async {
            sqlx::query(
                "UPDATE ssh_hosts SET name = ?, host = ?, port = ?, username = ?, identity_file = ?, \
             proxy_jump = ?, default_path = ?, strict_host_key = ?, updated_at = ? \
             WHERE id = ? RETURNING *",
            )
            .bind(&input.name)
            .bind(&input.host)
            .bind(input.port.map(i64::from))
            .bind(&input.username)
            .bind(&input.identity_file)
            .bind(&input.proxy_jump)
            .bind(&input.default_path)
            .bind(strict(&input))
            .bind(now())
            .bind(id)
            .fetch_optional(&self.write_pool)
            .await
            .map_err(classify)
        })
        .await?
        .map(|r| from_row(&r))
        .ok_or_else(|| StoreError::NotFound(id.to_string()))
    }

    async fn delete_ssh_host(&self, id: &str) -> Result<(), StoreError> {
        let done = self
            .run_write("delete_ssh_host", || async {
                sqlx::query("DELETE FROM ssh_hosts WHERE id = ?")
                    .bind(id)
                    .execute(&self.write_pool)
                    .await
                    .map_err(classify)
            })
            .await?;
        found(done.rows_affected(), id)
    }

    async fn set_session_ssh_host(
        &self,
        session_id: &str,
        ssh_host_id: Option<&str>,
    ) -> Result<(), StoreError> {
        let done = self
            .run_write("set_session_ssh_host", || async {
                sqlx::query("UPDATE sessions SET workspace_ssh_host_id = ? WHERE id = ?")
                    .bind(ssh_host_id)
                    .bind(session_id)
                    .execute(&self.write_pool)
                    .await
                    .map_err(classify)
            })
            .await?;
        found(done.rows_affected(), session_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::projects::{NewProject, NewProjectRoot, ProjectStore};

    fn input(name: &str) -> SshHostInput {
        SshHostInput {
            name: name.into(),
            host: "10.0.0.1".into(),
            port: Some(2222),
            username: Some("ubuntu".into()),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn ssh_host_crud_and_in_use_guard() {
        let s = SqliteSessionStore::in_memory().await.unwrap();
        let h = s.create_ssh_host(input("gpu-box")).await.unwrap();
        assert_eq!(h.strict_host_key, "yes");
        assert_eq!(h.port, Some(2222));
        assert!(matches!(
            s.create_ssh_host(input("gpu-box")).await,
            Err(StoreError::Conflict(_))
        ));

        let mut next = input("gpu-box");
        next.strict_host_key = Some("accept-new".into());
        next.default_path = Some("/srv/train".into());
        let h2 = s.update_ssh_host(&h.id, next).await.unwrap();
        assert_eq!(h2.strict_host_key, "accept-new");
        assert_eq!(h2.default_path.as_deref(), Some("/srv/train"));
        assert_eq!(s.list_ssh_hosts().await.unwrap().len(), 1);

        s.create_project(NewProject {
            name: "p".into(),
            roots: vec![NewProjectRoot {
                alias: "gpu".into(),
                path: "/srv/train".into(),
                is_primary: true,
                read_only: false,
                sort_order: None,
                ssh_host_id: Some(h.id.clone()),
            }],
            ..Default::default()
        })
        .await
        .unwrap();
        assert!(matches!(
            s.delete_ssh_host(&h.id).await,
            Err(StoreError::Conflict(_))
        ));

        let other = s.create_ssh_host(input("spare")).await.unwrap();
        s.delete_ssh_host(&other.id).await.unwrap();
        assert!(matches!(
            s.get_ssh_host(&other.id).await,
            Err(StoreError::NotFound(_))
        ));
    }
}
