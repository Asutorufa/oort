//! External ACP agents (#118) and which sessions they drive.

use std::collections::BTreeMap;

use async_trait::async_trait;
use chrono::{SecondsFormat, Utc};
use oort_agent::StoreError;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::Row;
use sqlx::sqlite::SqliteRow;

use crate::{SqliteSessionStore, classify, found};

/// How Oort reaches an agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AcpTransport {
    /// A local process speaking ACP over stdio.
    Stdio {
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
        #[serde(default = "yes")]
        inherit_env: bool,
        #[serde(default)]
        env_remove: Vec<String>,
        /// Working directory when the session has no `workspace_root`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd_override: Option<String>,
    },
    /// The same over SSH stdio on a saved host (#100).
    Ssh {
        ssh_host_id: String,
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd_override: Option<String>,
    },
    /// The same on a reverse-connected node (#322).
    Node {
        remote_node_id: String,
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd_override: Option<String>,
    },
    /// A remote ACP server over Streamable HTTP.
    Http {
        url: String,
        #[serde(default)]
        headers: BTreeMap<String, String>,
        #[serde(default)]
        tls_insecure_skip_verify: bool,
    },
    /// A remote ACP server over WebSocket.
    Ws {
        url: String,
        #[serde(default)]
        headers: BTreeMap<String, String>,
        #[serde(default)]
        tls_insecure_skip_verify: bool,
    },
}

impl AcpTransport {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Stdio { .. } => "stdio",
            Self::Ssh { .. } => "ssh",
            Self::Node { .. } => "node",
            Self::Http { .. } => "http",
            Self::Ws { .. } => "ws",
        }
    }
}

fn yes() -> bool {
    true
}

/// How `session/request_permission` is answered.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionPolicy {
    /// Always show Oort's approval card.
    #[default]
    Ask,
    /// Allow read-only kinds (`read`, `search`, `think`, `fetch`) and ask for the rest.
    AutoAllowReadonly,
    /// Allow everything: the agent's own settings decide what it asks about.
    Delegate,
}

/// Which of Oort's MCP servers are passed in `session/new.mcpServers`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ForwardMcp {
    None,
    All,
    #[default]
    Selected,
}

/// Wire protocol spoken with an external coding agent (#176).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExternalAgentProtocol {
    /// Agent Client Protocol (ACP) — default for existing agent records.
    #[default]
    Acp,
    /// OpenAI Codex native `codex app-server` JSON-RPC protocol over stdio.
    CodexAppServer,
}

impl ExternalAgentProtocol {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Acp => "acp",
            Self::CodexAppServer => "codex_app_server",
        }
    }
}

/// Which sessions an external agent may inspect or control when session-control is enabled (#230).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionControlTargetScope {
    /// Only sessions belonging to the same project as the caller (default).
    #[default]
    SameProject,
    /// Any Oort session across all projects.
    All,
}

/// Session-control scopes granted to an external agent via the internal MCP bridge (#230).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExternalSessionControl {
    /// Disabled (default).
    #[default]
    Off,
    /// Read-only inspection (`list_sessions`, `read_session_messages`, `wait_session`).
    ReadOnly,
    /// Full session orchestration (`list_sessions`, `read_session_messages`, `create_session`,
    /// `send_message`, `stop_session`, `wait_session`).
    Control,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcpOptions {
    /// Wire protocol used to talk to this agent (`acp` by default, or `codex_app_server`).
    #[serde(default)]
    pub protocol: ExternalAgentProtocol,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
    /// Thinking / reasoning effort for new chats (the agent's `thought_level`-category option,
    /// such as Codex's `reasoning_effort`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_thought_level: Option<String>,
    #[serde(default)]
    pub permission_policy: PermissionPolicy,
    #[serde(default)]
    pub forward_mcp: ForwardMcp,
    #[serde(default)]
    pub forward_mcp_ids: Vec<String>,
    /// Offer Oort's own `memory_*`, `render_widget` and `render_canvas` as an MCP server.
    #[serde(default)]
    pub expose_oort_internal_mcp: bool,
    /// Expose Oort session-control tools through the internal MCP bridge (#230).
    #[serde(default)]
    pub session_control: ExternalSessionControl,
    /// Target session isolation when `session_control` is enabled (#230).
    #[serde(default)]
    pub session_control_scope: SessionControlTargetScope,
    #[serde(default = "startup_timeout")]
    pub startup_timeout_secs: u64,
    /// `0` keeps the process until the server stops.
    #[serde(default = "idle_ttl")]
    pub idle_ttl_secs: u64,
    #[serde(default = "yes")]
    pub auto_restart: bool,
    /// Runs a local stdio agent inside the command sandbox (#103) with this driver.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox_driver: Option<String>,
    /// Offer `terminal/*`: the agent's commands run in Oort's command PTYs (#126).
    #[serde(default = "yes")]
    pub delegate_terminal: bool,
    /// Offer `fs/read_text_file` and `fs/write_text_file` in the session workspace (#126).
    #[serde(default = "yes")]
    pub delegate_fs: bool,
    /// For an SSH agent with `expose_oort_internal_mcp`: forward a port on the remote host to
    /// Oort's loopback (`ssh -R`) so the agent reaches the internal MCP bridge (#126).
    #[serde(default)]
    pub ssh_reverse_mcp: bool,
    /// The remote port of that forward (default: Oort's own port).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_reverse_port: Option<u16>,
}

fn startup_timeout() -> u64 {
    30
}

fn idle_ttl() -> u64 {
    900
}

impl Default for AcpOptions {
    fn default() -> Self {
        Self {
            protocol: ExternalAgentProtocol::default(),
            default_mode: None,
            default_model: None,
            default_thought_level: None,
            permission_policy: PermissionPolicy::default(),
            forward_mcp: ForwardMcp::default(),
            forward_mcp_ids: Vec::new(),
            expose_oort_internal_mcp: false,
            session_control: ExternalSessionControl::default(),
            session_control_scope: SessionControlTargetScope::default(),
            startup_timeout_secs: startup_timeout(),
            idle_ttl_secs: idle_ttl(),
            auto_restart: true,
            sandbox_driver: None,
            delegate_terminal: true,
            delegate_fs: true,
            ssh_reverse_mcp: false,
            ssh_reverse_port: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpAgentRecord {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub transport: AcpTransport,
    pub options: AcpOptions,
    /// What the last successful `Test` reported (`agentInfo`, capabilities, modes).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe: Option<Value>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpAgentInput {
    pub name: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    pub transport: AcpTransport,
    #[serde(default)]
    pub options: AcpOptions,
}

/// Runtime fields of a session row.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcpSessionBinding {
    /// `native` or `acp`.
    pub backend: String,
    pub acp_agent_id: Option<String>,
    pub acp_session_id: Option<String>,
    pub acp_mode: Option<String>,
    /// Config option id → the value the user chose (a value id string, or a boolean).
    #[serde(default)]
    pub acp_config: BTreeMap<String, Value>,
    /// What the agent last reported with `usage_update` (`used`, `size`, `cost`).
    #[serde(default)]
    pub acp_usage: Option<Value>,
    /// `seq` of the last message the agent has taken in a turn that completed.
    #[serde(default)]
    pub acp_consumed_seq: Option<i64>,
}

impl AcpSessionBinding {
    pub fn is_acp(&self) -> bool {
        self.backend == "acp"
    }
}

#[async_trait]
pub trait AcpStore: Send + Sync {
    async fn list_acp_agents(&self) -> Result<Vec<AcpAgentRecord>, StoreError>;
    async fn get_acp_agent(&self, id: &str) -> Result<AcpAgentRecord, StoreError>;
    async fn create_acp_agent(&self, input: AcpAgentInput) -> Result<AcpAgentRecord, StoreError>;
    async fn update_acp_agent(
        &self,
        id: &str,
        input: AcpAgentInput,
    ) -> Result<AcpAgentRecord, StoreError>;
    async fn delete_acp_agent(&self, id: &str) -> Result<(), StoreError>;
    async fn set_acp_probe(&self, id: &str, probe: &Value) -> Result<(), StoreError>;
    /// `backend = 'native'` for an unknown or native session.
    async fn acp_binding(&self, session_id: &str) -> Result<AcpSessionBinding, StoreError>;
    /// Marks the session as driven by `agent_id`.
    async fn bind_acp_session(&self, session_id: &str, agent_id: &str) -> Result<(), StoreError>;
    async fn set_acp_session_id(
        &self,
        session_id: &str,
        acp_session_id: Option<&str>,
    ) -> Result<(), StoreError>;
    async fn set_acp_mode(&self, session_id: &str, mode: Option<&str>) -> Result<(), StoreError>;
    /// Records the user's choice for one config option (`None` forgets it).
    async fn set_acp_config(
        &self,
        session_id: &str,
        config_id: &str,
        value: Option<&Value>,
    ) -> Result<(), StoreError>;
    /// Records the agent's latest `usage_update`.
    async fn set_acp_usage(&self, session_id: &str, usage: &Value) -> Result<(), StoreError>;
    /// Records that a completed turn took every message up to `seq`; never moves back.
    async fn set_acp_consumed_seq(&self, session_id: &str, seq: i64) -> Result<(), StoreError>;
    /// The Oort sessions bound to `agent_id`, by the agent's session id (imported or created).
    async fn acp_sessions_of(&self, agent_id: &str)
    -> Result<BTreeMap<String, String>, StoreError>;
    /// A title the agent announced (`session_info_update`). Applied while the title is not the
    /// user's own (`default` or `auto`, which ACP sessions only get from the agent) and only to
    /// top-level sessions; returns whether it changed.
    async fn set_agent_title(&self, session_id: &str, title: &str) -> Result<bool, StoreError>;
}

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn corrupt(field: &str, e: serde_json::Error) -> StoreError {
    StoreError::Corrupt(format!("acp_agents.{field}: {e}"))
}

fn from_row(r: &SqliteRow) -> Result<AcpAgentRecord, StoreError> {
    let transport: String = r.get("transport_json");
    let options: String = r.get("options_json");
    let probe: Option<String> = r.get("probe_json");
    Ok(AcpAgentRecord {
        id: r.get("id"),
        name: r.get("name"),
        enabled: r.get::<i64, _>("enabled") != 0,
        transport: serde_json::from_str(&transport).map_err(|e| corrupt("transport_json", e))?,
        options: serde_json::from_str(&options).map_err(|e| corrupt("options_json", e))?,
        probe: probe.and_then(|p| serde_json::from_str(&p).ok()),
        created_at: r.get("created_at"),
        updated_at: r.get("updated_at"),
    })
}

fn json(v: &impl Serialize) -> Result<String, StoreError> {
    serde_json::to_string(v).map_err(|e| StoreError::Backend(e.to_string()))
}

#[async_trait]
impl AcpStore for SqliteSessionStore {
    async fn list_acp_agents(&self) -> Result<Vec<AcpAgentRecord>, StoreError> {
        let rows = sqlx::query("SELECT * FROM acp_agents ORDER BY name COLLATE NOCASE")
            .fetch_all(&self.read_pool)
            .await
            .map_err(classify)?;
        rows.iter().map(from_row).collect()
    }

    async fn get_acp_agent(&self, id: &str) -> Result<AcpAgentRecord, StoreError> {
        sqlx::query("SELECT * FROM acp_agents WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.read_pool)
            .await
            .map_err(classify)?
            .map(|r| from_row(&r))
            .transpose()?
            .ok_or_else(|| StoreError::NotFound(id.to_string()))
    }

    async fn create_acp_agent(&self, input: AcpAgentInput) -> Result<AcpAgentRecord, StoreError> {
        let id = uuid::Uuid::now_v7().to_string();
        let ts = now();
        let row = sqlx::query(
            "INSERT INTO acp_agents (id, name, enabled, transport_type, transport_json, \
             options_json, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?) RETURNING *",
        )
        .bind(&id)
        .bind(&input.name)
        .bind(i64::from(input.enabled))
        .bind(input.transport.kind())
        .bind(json(&input.transport)?)
        .bind(json(&input.options)?)
        .bind(&ts)
        .bind(&ts)
        .fetch_one(&self.write_pool)
        .await
        .map_err(classify)?;
        from_row(&row)
    }

    async fn update_acp_agent(
        &self,
        id: &str,
        input: AcpAgentInput,
    ) -> Result<AcpAgentRecord, StoreError> {
        sqlx::query(
            "UPDATE acp_agents SET name = ?, enabled = ?, transport_type = ?, transport_json = ?, \
             options_json = ?, updated_at = ? WHERE id = ? RETURNING *",
        )
        .bind(&input.name)
        .bind(i64::from(input.enabled))
        .bind(input.transport.kind())
        .bind(json(&input.transport)?)
        .bind(json(&input.options)?)
        .bind(now())
        .bind(id)
        .fetch_optional(&self.write_pool)
        .await
        .map_err(classify)?
        .map(|r| from_row(&r))
        .transpose()?
        .ok_or_else(|| StoreError::NotFound(id.to_string()))
    }

    async fn delete_acp_agent(&self, id: &str) -> Result<(), StoreError> {
        let done = sqlx::query("DELETE FROM acp_agents WHERE id = ?")
            .bind(id)
            .execute(&self.write_pool)
            .await
            .map_err(classify)?;
        found(done.rows_affected(), id)
    }

    async fn set_acp_probe(&self, id: &str, probe: &Value) -> Result<(), StoreError> {
        let done = sqlx::query("UPDATE acp_agents SET probe_json = ? WHERE id = ?")
            .bind(probe.to_string())
            .bind(id)
            .execute(&self.write_pool)
            .await
            .map_err(classify)?;
        found(done.rows_affected(), id)
    }

    async fn acp_binding(&self, session_id: &str) -> Result<AcpSessionBinding, StoreError> {
        let row = sqlx::query(
            "SELECT backend, acp_agent_id, acp_session_id, acp_mode, acp_config, acp_usage, \
             acp_consumed_seq FROM sessions WHERE id = ?",
        )
        .bind(session_id)
        .fetch_optional(&self.read_pool)
        .await
        .map_err(classify)?;
        Ok(match row {
            Some(r) => AcpSessionBinding {
                backend: r.get("backend"),
                acp_agent_id: r.get("acp_agent_id"),
                acp_session_id: r.get("acp_session_id"),
                acp_mode: r.get("acp_mode"),
                acp_config: r
                    .get::<Option<String>, _>("acp_config")
                    .and_then(|j| serde_json::from_str(&j).ok())
                    .unwrap_or_default(),
                acp_usage: r
                    .get::<Option<String>, _>("acp_usage")
                    .and_then(|j| serde_json::from_str(&j).ok()),
                acp_consumed_seq: r.get("acp_consumed_seq"),
            },
            None => AcpSessionBinding {
                backend: "native".into(),
                ..Default::default()
            },
        })
    }

    async fn bind_acp_session(&self, session_id: &str, agent_id: &str) -> Result<(), StoreError> {
        let done =
            sqlx::query("UPDATE sessions SET backend = 'acp', acp_agent_id = ? WHERE id = ?")
                .bind(agent_id)
                .bind(session_id)
                .execute(&self.write_pool)
                .await
                .map_err(classify)?;
        found(done.rows_affected(), session_id)
    }

    async fn set_acp_session_id(
        &self,
        session_id: &str,
        acp_session_id: Option<&str>,
    ) -> Result<(), StoreError> {
        let done = sqlx::query("UPDATE sessions SET acp_session_id = ? WHERE id = ?")
            .bind(acp_session_id)
            .bind(session_id)
            .execute(&self.write_pool)
            .await
            .map_err(classify)?;
        found(done.rows_affected(), session_id)
    }

    async fn set_acp_mode(&self, session_id: &str, mode: Option<&str>) -> Result<(), StoreError> {
        let done = sqlx::query("UPDATE sessions SET acp_mode = ? WHERE id = ?")
            .bind(mode)
            .bind(session_id)
            .execute(&self.write_pool)
            .await
            .map_err(classify)?;
        found(done.rows_affected(), session_id)
    }

    async fn set_acp_config(
        &self,
        session_id: &str,
        config_id: &str,
        value: Option<&Value>,
    ) -> Result<(), StoreError> {
        let mut config = self.acp_binding(session_id).await?.acp_config;
        match value {
            Some(v) => config.insert(config_id.to_string(), v.clone()),
            None => config.remove(config_id),
        };
        let json = (!config.is_empty())
            .then(|| serde_json::to_string(&config))
            .transpose()
            .map_err(|e| StoreError::Backend(e.to_string()))?;
        let done = sqlx::query("UPDATE sessions SET acp_config = ? WHERE id = ?")
            .bind(&json)
            .bind(session_id)
            .execute(&self.write_pool)
            .await
            .map_err(classify)?;
        found(done.rows_affected(), session_id)
    }

    async fn set_acp_usage(&self, session_id: &str, usage: &Value) -> Result<(), StoreError> {
        let done = sqlx::query("UPDATE sessions SET acp_usage = ? WHERE id = ?")
            .bind(usage.to_string())
            .bind(session_id)
            .execute(&self.write_pool)
            .await
            .map_err(classify)?;
        found(done.rows_affected(), session_id)
    }

    async fn set_acp_consumed_seq(&self, session_id: &str, seq: i64) -> Result<(), StoreError> {
        let done = sqlx::query(
            "UPDATE sessions SET acp_consumed_seq = MAX(COALESCE(acp_consumed_seq, -1), ?) \
             WHERE id = ?",
        )
        .bind(seq)
        .bind(session_id)
        .execute(&self.write_pool)
        .await
        .map_err(classify)?;
        found(done.rows_affected(), session_id)
    }

    async fn acp_sessions_of(
        &self,
        agent_id: &str,
    ) -> Result<BTreeMap<String, String>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, acp_session_id FROM sessions \
             WHERE acp_agent_id = ? AND acp_session_id IS NOT NULL",
        )
        .bind(agent_id)
        .fetch_all(&self.read_pool)
        .await
        .map_err(classify)?;
        Ok(rows
            .iter()
            .map(|r| {
                (
                    r.get::<String, _>("acp_session_id"),
                    r.get::<String, _>("id"),
                )
            })
            .collect())
    }

    async fn set_agent_title(&self, session_id: &str, title: &str) -> Result<bool, StoreError> {
        let done = sqlx::query(
            "UPDATE sessions SET title = ?, title_source = 'auto' \
             WHERE id = ? AND title_source IN ('default', 'auto') AND title != ? \
             AND parent_session_id IS NULL",
        )
        .bind(title)
        .bind(session_id)
        .bind(title)
        .execute(&self.write_pool)
        .await
        .map_err(classify)?;
        Ok(done.rows_affected() > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oort_agent::{AgentState, NewSession, SessionStore};

    fn input(name: &str) -> AcpAgentInput {
        AcpAgentInput {
            name: name.into(),
            enabled: true,
            transport: AcpTransport::Stdio {
                command: "codex-acp".into(),
                args: vec![],
                env: [(
                    "OPENAI_API_KEY".to_string(),
                    "${OPENAI_API_KEY}".to_string(),
                )]
                .into(),
                inherit_env: true,
                env_remove: vec![],
                cwd_override: None,
            },
            options: AcpOptions::default(),
        }
    }

    #[tokio::test]
    async fn agent_crud_and_session_binding() {
        let store = SqliteSessionStore::in_memory().await.unwrap();
        let a = store.create_acp_agent(input("Codex")).await.unwrap();
        assert_eq!(a.transport.kind(), "stdio");
        assert_eq!(a.options.idle_ttl_secs, 900);
        assert!(store.create_acp_agent(input("Codex")).await.is_err());

        let mut changed = input("Codex (remote)");
        changed.transport = AcpTransport::Ws {
            url: "ws://127.0.0.1:8787/acp".into(),
            headers: BTreeMap::new(),
            tls_insecure_skip_verify: false,
        };
        let b = store.update_acp_agent(&a.id, changed).await.unwrap();
        assert_eq!(b.transport.kind(), "ws");
        store
            .set_acp_probe(&a.id, &serde_json::json!({"loadSession": true}))
            .await
            .unwrap();
        assert!(store.get_acp_agent(&a.id).await.unwrap().probe.is_some());
        assert_eq!(store.list_acp_agents().await.unwrap().len(), 1);

        let state = AgentState::without_tools("", vec![]);
        let sid = store
            .create_session(NewSession::default(), &state)
            .await
            .unwrap();
        assert!(!store.acp_binding(&sid).await.unwrap().is_acp());
        store.bind_acp_session(&sid, &a.id).await.unwrap();
        store.set_acp_session_id(&sid, Some("acp_1")).await.unwrap();
        store.set_acp_mode(&sid, Some("plan")).await.unwrap();
        let bind = store.acp_binding(&sid).await.unwrap();
        assert!(bind.is_acp());
        assert_eq!(bind.acp_session_id.as_deref(), Some("acp_1"));
        assert_eq!(bind.acp_mode.as_deref(), Some("plan"));
        store
            .set_acp_config(&sid, "model", Some(&serde_json::json!("big")))
            .await
            .unwrap();
        store
            .set_acp_config(&sid, "fast", Some(&serde_json::json!(true)))
            .await
            .unwrap();
        store.set_acp_config(&sid, "fast", None).await.unwrap();
        let bind = store.acp_binding(&sid).await.unwrap();
        assert_eq!(
            bind.acp_config,
            BTreeMap::from([("model".to_string(), serde_json::json!("big"))])
        );

        assert_eq!(bind.acp_consumed_seq, None);
        for (seq, kept) in [(0, 0), (4, 4), (2, 4)] {
            store.set_acp_consumed_seq(&sid, seq).await.unwrap();
            let bind = store.acp_binding(&sid).await.unwrap();
            assert_eq!(bind.acp_consumed_seq, Some(kept));
        }
        assert!(store.set_acp_consumed_seq("nope", 0).await.is_err());

        store.delete_acp_agent(&a.id).await.unwrap();
        assert_eq!(store.acp_binding(&sid).await.unwrap().acp_agent_id, None);
    }
}
