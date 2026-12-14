//! Approvals of skills that MCP servers offer (see `oort_skills::SkillSource::Mcp`).

use async_trait::async_trait;
use oort_agent::StoreError;
use serde::{Deserialize, Serialize};
use sqlx::Row;

use crate::SqliteSessionStore;

/// The user approved skill `uri` of server `server_id` with the files `fingerprint` names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpSkillApproval {
    pub server_id: String,
    pub uri: String,
    pub fingerprint: String,
    pub approved_at: i64,
}

#[async_trait]
pub trait McpSkillApprovalStore: Send + Sync {
    async fn list_mcp_skill_approvals(&self) -> Result<Vec<McpSkillApproval>, StoreError>;
    /// Records (or replaces) the approval of one skill.
    async fn approve_mcp_skill(&self, approval: &McpSkillApproval) -> Result<(), StoreError>;
    async fn revoke_mcp_skill(&self, server_id: &str, uri: &str) -> Result<(), StoreError>;
}

fn backend(e: sqlx::Error) -> StoreError {
    StoreError::Backend(e.to_string())
}

#[async_trait]
impl McpSkillApprovalStore for SqliteSessionStore {
    async fn list_mcp_skill_approvals(&self) -> Result<Vec<McpSkillApproval>, StoreError> {
        let rows = sqlx::query(
            "SELECT server_id, uri, fingerprint, approved_at FROM mcp_skill_approvals
             ORDER BY server_id, uri",
        )
        .fetch_all(&self.read_pool)
        .await
        .map_err(backend)?;
        Ok(rows
            .into_iter()
            .map(|r| McpSkillApproval {
                server_id: r.get("server_id"),
                uri: r.get("uri"),
                fingerprint: r.get("fingerprint"),
                approved_at: r.get("approved_at"),
            })
            .collect())
    }

    async fn approve_mcp_skill(&self, a: &McpSkillApproval) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO mcp_skill_approvals (server_id, uri, fingerprint, approved_at)
             VALUES (?, ?, ?, ?)
             ON CONFLICT(server_id, uri) DO UPDATE SET
               fingerprint = excluded.fingerprint,
               approved_at = excluded.approved_at",
        )
        .bind(&a.server_id)
        .bind(&a.uri)
        .bind(&a.fingerprint)
        .bind(a.approved_at)
        .execute(&self.write_pool)
        .await
        .map_err(backend)?;
        Ok(())
    }

    async fn revoke_mcp_skill(&self, server_id: &str, uri: &str) -> Result<(), StoreError> {
        sqlx::query("DELETE FROM mcp_skill_approvals WHERE server_id = ? AND uri = ?")
            .bind(server_id)
            .bind(uri)
            .execute(&self.write_pool)
            .await
            .map_err(backend)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oort_agent::{ConfigStore, McpAuth, McpServerRecord, McpTransportKind};

    #[tokio::test]
    async fn approvals_roundtrip_and_go_with_their_server() {
        let s = SqliteSessionStore::in_memory().await.unwrap();
        s.create_mcp_server(&McpServerRecord {
            id: "srv".into(),
            name: "srv".into(),
            transport: McpTransportKind::Stdio,
            url: None,
            command: Some("x".into()),
            args: vec![],
            env: Default::default(),
            headers: Default::default(),
            auth: McpAuth::None,
            is_enabled: true,
            created_at: 0,
            updated_at: 0,
        })
        .await
        .unwrap();
        let a = McpSkillApproval {
            server_id: "srv".into(),
            uri: "skill://a/SKILL.md".into(),
            fingerprint: "sha256:1".into(),
            approved_at: 1,
        };
        s.approve_mcp_skill(&a).await.unwrap();
        let b = McpSkillApproval {
            fingerprint: "sha256:2".into(),
            approved_at: 2,
            ..a.clone()
        };
        s.approve_mcp_skill(&b).await.unwrap();
        assert_eq!(s.list_mcp_skill_approvals().await.unwrap(), vec![b]);
        s.revoke_mcp_skill("srv", "skill://a/SKILL.md")
            .await
            .unwrap();
        assert!(s.list_mcp_skill_approvals().await.unwrap().is_empty());

        s.approve_mcp_skill(&a).await.unwrap();
        s.delete_mcp_server("srv").await.unwrap();
        assert!(s.list_mcp_skill_approvals().await.unwrap().is_empty());
    }
}
