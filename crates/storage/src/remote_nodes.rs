//! Reverse-connected remote nodes (#322) and the one-time tokens that pair them. Tokens are
//! only stored as hashes.

use async_trait::async_trait;
use chrono::{DateTime, SecondsFormat, Utc};
use oort_agent::StoreError;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use sqlx::sqlite::SqliteRow;

use crate::{SqliteSessionStore, classify, found};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteNode {
    pub id: String,
    /// Display label, unique.
    pub name: String,
    /// False once its token was revoked.
    pub paired: bool,
    #[serde(flatten)]
    pub about: RemoteNodeAbout,
    pub last_seen_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// What a node said about itself when it last connected.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteNodeAbout {
    pub os: String,
    pub arch: String,
    pub version: String,
    pub capabilities: Vec<String>,
    pub declared_roots: Vec<String>,
    /// Where browsing starts; the user can choose another one below a declared root.
    pub default_path: Option<String>,
    pub read_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewNodeEnrollment {
    pub token_hash: String,
    /// `None` takes the name the node suggests.
    pub name: Option<String>,
    /// Pairs an existing node again.
    pub node_id: Option<String>,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct RemoteNodePatch {
    #[serde(default)]
    pub name: Option<String>,
    /// An empty path goes back to the node's own default at its next connection.
    #[serde(default)]
    pub default_path: Option<String>,
}

#[async_trait]
pub trait RemoteNodeStore: Send + Sync {
    async fn list_remote_nodes(&self) -> Result<Vec<RemoteNode>, StoreError>;
    async fn get_remote_node(&self, id: &str) -> Result<RemoteNode, StoreError>;
    async fn update_remote_node(
        &self,
        id: &str,
        patch: RemoteNodePatch,
    ) -> Result<RemoteNode, StoreError>;
    /// Fails with `Conflict` while a project root still uses the node.
    async fn delete_remote_node(&self, id: &str) -> Result<(), StoreError>;
    /// Makes the node's token invalid; the node stays, to be paired again.
    async fn revoke_remote_node(&self, id: &str) -> Result<RemoteNode, StoreError>;
    async fn create_node_enrollment(&self, new: NewNodeEnrollment) -> Result<(), StoreError>;
    /// Uses up an enrollment token and stores the node with its own token. `NotFound` for an
    /// unknown, used or expired one.
    async fn redeem_node_enrollment(
        &self,
        enrollment_hash: &str,
        token_hash: &str,
        suggested_name: &str,
        about: RemoteNodeAbout,
    ) -> Result<RemoteNode, StoreError>;
    /// The node if `token_hash` is its current token; `about` is what it says now.
    async fn authenticate_remote_node(
        &self,
        id: &str,
        token_hash: &str,
        about: RemoteNodeAbout,
    ) -> Result<RemoteNode, StoreError>;
    async fn touch_remote_node(&self, id: &str) -> Result<(), StoreError>;
    /// Binds a standalone session's `workspace_root` to a node (instead of an SSH host), or
    /// unbinds it.
    async fn set_session_remote_node(
        &self,
        session_id: &str,
        remote_node_id: Option<&str>,
    ) -> Result<(), StoreError>;
}

fn stamp(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn now() -> String {
    stamp(Utc::now())
}

fn json(v: &[String]) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "[]".into())
}

fn from_row(r: &SqliteRow) -> Result<RemoteNode, StoreError> {
    let list = |field: &str| {
        serde_json::from_str::<Vec<String>>(r.get::<&str, _>(field))
            .map_err(|e| StoreError::Corrupt(format!("remote_nodes.{field}: {e}")))
    };
    Ok(RemoteNode {
        id: r.get("id"),
        name: r.get("name"),
        paired: r.get::<Option<&str>, _>("token_hash").is_some(),
        about: RemoteNodeAbout {
            os: r.get("os"),
            arch: r.get("arch"),
            version: r.get("version"),
            capabilities: list("capabilities_json")?,
            declared_roots: list("declared_roots_json")?,
            default_path: r.get("default_path"),
            read_only: r.get("read_only"),
        },
        last_seen_at: r.get("last_seen_at"),
        created_at: r.get("created_at"),
        updated_at: r.get("updated_at"),
    })
}

fn required(row: Option<SqliteRow>, id: &str) -> Result<RemoteNode, StoreError> {
    from_row(&row.ok_or_else(|| StoreError::NotFound(id.to_string()))?)
}

/// Whether `path` is one of `roots` or written like something below it.
fn below(path: &str, roots: &[String]) -> bool {
    roots.iter().any(|r| {
        path.strip_prefix(r.trim_end_matches(['/', '\\']))
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '\\']))
    })
}

const SET_ABOUT: &str = "os = ?, arch = ?, version = ?, capabilities_json = ?, \
     declared_roots_json = ?, read_only = ?, default_path = ?, last_seen_at = ?, updated_at = ?";

/// Binds [`SET_ABOUT`]; a default path the user chose stays while the node still exposes it.
fn bind_about<'q>(
    q: sqlx::query::Query<'q, sqlx::Sqlite, sqlx::sqlite::SqliteArguments<'q>>,
    about: RemoteNodeAbout,
    chosen: Option<String>,
) -> sqlx::query::Query<'q, sqlx::Sqlite, sqlx::sqlite::SqliteArguments<'q>> {
    let path = chosen
        .filter(|p| below(p, &about.declared_roots))
        .or(about.default_path);
    let ts = now();
    q.bind(about.os)
        .bind(about.arch)
        .bind(about.version)
        .bind(json(&about.capabilities))
        .bind(json(&about.declared_roots))
        .bind(about.read_only)
        .bind(path)
        .bind(ts.clone())
        .bind(ts)
}

#[async_trait]
impl RemoteNodeStore for SqliteSessionStore {
    async fn list_remote_nodes(&self) -> Result<Vec<RemoteNode>, StoreError> {
        sqlx::query("SELECT * FROM remote_nodes ORDER BY name COLLATE NOCASE")
            .fetch_all(&self.read_pool)
            .await
            .map_err(classify)?
            .iter()
            .map(from_row)
            .collect()
    }

    async fn get_remote_node(&self, id: &str) -> Result<RemoteNode, StoreError> {
        let row = sqlx::query("SELECT * FROM remote_nodes WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.read_pool)
            .await
            .map_err(classify)?;
        required(row, id)
    }

    async fn update_remote_node(
        &self,
        id: &str,
        patch: RemoteNodePatch,
    ) -> Result<RemoteNode, StoreError> {
        let path = patch.default_path;
        let row = sqlx::query(
            "UPDATE remote_nodes SET name = COALESCE(?, name), \
             default_path = CASE WHEN ? THEN ? ELSE default_path END, updated_at = ? \
             WHERE id = ? RETURNING *",
        )
        .bind(patch.name)
        .bind(path.is_some())
        .bind(path.filter(|p| !p.is_empty()))
        .bind(now())
        .bind(id)
        .fetch_optional(&self.write_pool)
        .await
        .map_err(classify)?;
        required(row, id)
    }

    async fn delete_remote_node(&self, id: &str) -> Result<(), StoreError> {
        let done = sqlx::query("DELETE FROM remote_nodes WHERE id = ?")
            .bind(id)
            .execute(&self.write_pool)
            .await
            .map_err(classify)?;
        found(done.rows_affected(), id)
    }

    async fn revoke_remote_node(&self, id: &str) -> Result<RemoteNode, StoreError> {
        let row = sqlx::query(
            "UPDATE remote_nodes SET token_hash = NULL, updated_at = ? WHERE id = ? RETURNING *",
        )
        .bind(now())
        .bind(id)
        .fetch_optional(&self.write_pool)
        .await
        .map_err(classify)?;
        required(row, id)
    }

    async fn create_node_enrollment(&self, new: NewNodeEnrollment) -> Result<(), StoreError> {
        sqlx::query("DELETE FROM node_enrollments WHERE expires_at <= ?")
            .bind(now())
            .execute(&self.write_pool)
            .await
            .map_err(classify)?;
        sqlx::query(
            "INSERT INTO node_enrollments (token_hash, name, node_id, created_at, expires_at) \
             VALUES (?, ?, ?, ?, ?)",
        )
        .bind(new.token_hash)
        .bind(new.name)
        .bind(new.node_id)
        .bind(now())
        .bind(stamp(new.expires_at))
        .execute(&self.write_pool)
        .await
        .map_err(classify)?;
        Ok(())
    }

    async fn redeem_node_enrollment(
        &self,
        enrollment_hash: &str,
        token_hash: &str,
        suggested_name: &str,
        about: RemoteNodeAbout,
    ) -> Result<RemoteNode, StoreError> {
        let mut tx = self.write_pool.begin().await.map_err(classify)?;
        let used = sqlx::query(
            "DELETE FROM node_enrollments WHERE token_hash = ? AND expires_at > ? \
             RETURNING name, node_id",
        )
        .bind(enrollment_hash)
        .bind(now())
        .fetch_optional(&mut *tx)
        .await
        .map_err(classify)?
        .ok_or_else(|| StoreError::NotFound("enrollment token".into()))?;

        let id = match used.get::<Option<String>, _>("node_id") {
            Some(id) => id,
            None => {
                let wanted: Option<String> = used.get("name");
                let wanted = wanted.as_deref().unwrap_or(suggested_name);
                let mut name = wanted.to_string();
                let mut n = 2;
                while sqlx::query("SELECT 1 FROM remote_nodes WHERE name = ?")
                    .bind(&name)
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(classify)?
                    .is_some()
                {
                    name = format!("{wanted}-{n}");
                    n += 1;
                }
                let id = uuid::Uuid::now_v7().to_string();
                sqlx::query(
                    "INSERT INTO remote_nodes (id, name, created_at, updated_at) \
                     VALUES (?1, ?2, ?3, ?3)",
                )
                .bind(&id)
                .bind(&name)
                .bind(now())
                .execute(&mut *tx)
                .await
                .map_err(classify)?;
                id
            }
        };
        let sql =
            format!("UPDATE remote_nodes SET {SET_ABOUT}, token_hash = ? WHERE id = ? RETURNING *");
        let row = bind_about(sqlx::query(&sql), about, None)
            .bind(token_hash)
            .bind(&id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(classify)?;
        let node = required(row, &id)?;
        tx.commit().await.map_err(classify)?;
        Ok(node)
    }

    async fn authenticate_remote_node(
        &self,
        id: &str,
        token_hash: &str,
        about: RemoteNodeAbout,
    ) -> Result<RemoteNode, StoreError> {
        let chosen = self.get_remote_node(id).await?.about.default_path;
        let sql = format!(
            "UPDATE remote_nodes SET {SET_ABOUT} WHERE id = ? AND token_hash = ? RETURNING *"
        );
        let row = bind_about(sqlx::query(&sql), about, chosen)
            .bind(id)
            .bind(token_hash)
            .fetch_optional(&self.write_pool)
            .await
            .map_err(classify)?;
        required(row, id)
    }

    async fn touch_remote_node(&self, id: &str) -> Result<(), StoreError> {
        let done = sqlx::query("UPDATE remote_nodes SET last_seen_at = ? WHERE id = ?")
            .bind(now())
            .bind(id)
            .execute(&self.write_pool)
            .await
            .map_err(classify)?;
        found(done.rows_affected(), id)
    }

    async fn set_session_remote_node(
        &self,
        session_id: &str,
        remote_node_id: Option<&str>,
    ) -> Result<(), StoreError> {
        let done = sqlx::query(
            "UPDATE sessions SET remote_node_id = ?1, workspace_ssh_host_id = \
             CASE WHEN ?1 IS NULL THEN workspace_ssh_host_id END WHERE id = ?2",
        )
        .bind(remote_node_id)
        .bind(session_id)
        .execute(&self.write_pool)
        .await
        .map_err(classify)?;
        found(done.rows_affected(), session_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::projects::{NewProject, NewProjectRoot, ProjectStore, UpdateProjectRoot};
    use crate::ssh_hosts::{SshHostInput, SshHostStore};
    use chrono::TimeDelta;

    fn about(root: &str) -> RemoteNodeAbout {
        RemoteNodeAbout {
            os: "linux".into(),
            capabilities: vec!["files".into()],
            declared_roots: vec![root.into()],
            default_path: Some(root.into()),
            ..Default::default()
        }
    }

    async fn enroll(s: &SqliteSessionStore, hash: &str, node_id: Option<&str>, secs: i64) {
        s.create_node_enrollment(NewNodeEnrollment {
            token_hash: hash.into(),
            name: None,
            node_id: node_id.map(str::to_string),
            expires_at: Utc::now() + TimeDelta::seconds(secs),
        })
        .await
        .unwrap();
    }

    async fn pair(s: &SqliteSessionStore, token: &str) -> RemoteNode {
        enroll(s, "e", None, 60).await;
        s.redeem_node_enrollment("e", token, "box", about("/srv"))
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn enrollment_tokens_work_once_and_expire() {
        let s = SqliteSessionStore::in_memory().await.unwrap();
        let a = pair(&s, "t1").await;
        assert_eq!((a.name.as_str(), a.paired), ("box", true));
        let again = s.redeem_node_enrollment("e", "t2", "box", about("/srv"));
        assert!(matches!(again.await, Err(StoreError::NotFound(_))));
        enroll(&s, "late", None, -1).await;
        let late = s.redeem_node_enrollment("late", "t2", "box", about("/srv"));
        assert!(matches!(late.await, Err(StoreError::NotFound(_))));
        assert_eq!(pair(&s, "t2").await.name, "box-2");
    }

    #[tokio::test]
    async fn a_revoked_node_can_be_paired_again() {
        let s = SqliteSessionStore::in_memory().await.unwrap();
        let n = pair(&s, "t1").await;
        let auth =
            |t: &'static str, root: &'static str| s.authenticate_remote_node(&n.id, t, about(root));
        assert!(auth("t1", "/srv").await.unwrap().last_seen_at.is_some());
        assert!(matches!(
            auth("t9", "/srv").await,
            Err(StoreError::NotFound(_))
        ));
        assert!(!s.revoke_remote_node(&n.id).await.unwrap().paired);
        assert!(matches!(
            auth("t1", "/srv").await,
            Err(StoreError::NotFound(_))
        ));
        enroll(&s, "again", Some(&n.id), 60).await;
        let back = s
            .redeem_node_enrollment("again", "t2", "other", about("/srv"))
            .await
            .unwrap();
        assert_eq!((back.id, back.name), (n.id.clone(), n.name.clone()));

        // A chosen default path stays as long as the node exposes it.
        let patch = RemoteNodePatch {
            name: Some("gpu".into()),
            default_path: Some("/srv/x".into()),
        };
        assert_eq!(
            s.update_remote_node(&n.id, patch).await.unwrap().name,
            "gpu"
        );
        let path = |n: RemoteNode| n.about.default_path.unwrap();
        assert_eq!(path(auth("t2", "/srv").await.unwrap()), "/srv/x");
        assert_eq!(path(auth("t2", "/srv/xy").await.unwrap()), "/srv/xy");
    }

    #[tokio::test]
    async fn a_node_in_use_by_a_project_stays() {
        let s = SqliteSessionStore::in_memory().await.unwrap();
        let n = pair(&s, "t1").await;
        let host = s
            .create_ssh_host(SshHostInput {
                name: "h".into(),
                host: "h".into(),
                ..Default::default()
            })
            .await
            .unwrap();
        let project = s
            .create_project(NewProject {
                name: "p".into(),
                roots: vec![NewProjectRoot {
                    alias: "a".into(),
                    path: "/srv".into(),
                    is_primary: true,
                    read_only: false,
                    sort_order: None,
                    ssh_host_id: None,
                    remote_node_id: Some(n.id.clone()),
                    instructions_enabled: None,
                }],
                ..Default::default()
            })
            .await
            .unwrap();
        let root = &project.roots[0];
        assert_eq!(root.remote_node_id.as_deref(), Some(&*n.id));
        assert!(matches!(
            s.delete_remote_node(&n.id).await,
            Err(StoreError::Conflict(_))
        ));
        // One transport at a time.
        let both = UpdateProjectRoot {
            ssh_host_id: Some(Some(host.id.clone())),
            ..Default::default()
        };
        assert!(
            s.update_project_root(&project.id, &root.id, both)
                .await
                .is_err()
        );
        let local = UpdateProjectRoot {
            remote_node_id: Some(None),
            ..Default::default()
        };
        s.update_project_root(&project.id, &root.id, local)
            .await
            .unwrap();
        s.delete_remote_node(&n.id).await.unwrap();
    }

    #[tokio::test]
    async fn sessions_of_a_deleted_node_do_not_fall_back_to_a_local_path() {
        use oort_agent::{AgentState, Lineage, NewSession, SessionStore};
        let s = SqliteSessionStore::in_memory().await.unwrap();
        let n = pair(&s, "t1").await;
        let new = NewSession {
            lineage: Lineage {
                workspace_root: Some("/srv".into()),
                remote_node_id: Some(n.id.clone()),
                ..Default::default()
            },
            ..Default::default()
        };
        let state = AgentState::without_tools("", vec![]);
        let id = s.create_session(new, &state).await.unwrap();
        let lineage = async || s.list_sessions().await.unwrap().remove(0).lineage;
        assert_eq!(lineage().await.remote_node_id, Some(n.id.clone()));

        let host = s
            .create_ssh_host(SshHostInput {
                name: "h".into(),
                host: "h".into(),
                ..Default::default()
            })
            .await
            .unwrap();
        s.set_session_ssh_host(&id, Some(&host.id)).await.unwrap();
        assert_eq!(lineage().await.remote_node_id, None);
        s.set_session_remote_node(&id, Some(&n.id)).await.unwrap();
        s.set_session_ssh_host(&id, None).await.unwrap();
        let l = lineage().await;
        assert_eq!(
            (l.remote_node_id, l.workspace_ssh_host_id),
            (Some(n.id.clone()), None)
        );

        s.delete_remote_node(&n.id).await.unwrap();
        let l = lineage().await;
        assert_eq!((l.remote_node_id, l.workspace_root), (None, None));
    }
}
