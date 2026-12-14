//! Skills that MCP servers offer (`io.modelcontextprotocol/skills`, SEP-2640).
//!
//! When a server that declares the extension connects, its `skills/list` is read. A skill is
//! offered to sessions (as `<server>:<skill>` in the skill registry) only once the user approved
//! it, and only for the exact files the approval names ([`McpSkill::fingerprint`]): when the
//! server serves different files the skill is held back as `changed` until approved again.
//! `"dynamic"` skills cannot be bound to their content and are never loaded. Only approved
//! skills have their `SKILL.md` read (and verified against its digest).
//!
//! Routes: `GET /api/mcp-skills` (`?refresh=true` connects every enabled server first),
//! `GET /api/mcp-skills/preview`, `POST /api/mcp-skills/approve`, `POST /api/mcp-skills/revoke`.

use std::collections::BTreeMap;
use std::sync::{Arc, Weak};
use std::time::Duration;

use axum::Router;
use axum::extract::{Json, Query, State};
use axum::routing::{get, post};
use oort_agent::McpServerRecord;
use oort_mcp::{McpClient, McpSkill};
use oort_skills::Skill;
use oort_storage::mcp_skills::{McpSkillApproval, McpSkillApprovalStore};
use serde::{Deserialize, Serialize};
use tokio::sync::RwLock;

use crate::api::ApiError;
use crate::manager::SessionManager;
use crate::registry::Registry;

/// Budget for connecting one server when the list is refreshed.
const REFRESH_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum McpSkillStatus {
    /// Offered to sessions.
    Approved,
    /// Never approved.
    Pending,
    /// Approved once, but the server now serves different files.
    Changed,
    /// Its files are `"dynamic"`: it cannot be approved by content.
    Dynamic,
    /// Approved, but its `SKILL.md` failed verification or does not match the listing.
    Invalid,
}

#[derive(Debug, Clone, Serialize)]
pub struct McpSkillView {
    pub server_id: String,
    pub server: String,
    pub uri: String,
    pub name: String,
    pub description: String,
    /// What an approval binds to; `None` for a dynamic skill.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
    pub status: McpSkillStatus,
    /// The name sessions know it by, once approved.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skill_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Default)]
struct ServerSkills {
    views: Vec<McpSkillView>,
    entries: BTreeMap<String, McpSkill>,
}

pub struct McpSkills {
    store: Arc<dyn McpSkillApprovalStore>,
    servers: RwLock<BTreeMap<String, ServerSkills>>,
}

impl McpSkills {
    pub fn new(store: Arc<dyn McpSkillApprovalStore>) -> Self {
        Self {
            store,
            servers: RwLock::default(),
        }
    }

    /// Reads `client`'s skills and offers the approved ones to new sessions.
    pub async fn sync(&self, reg: &Registry, rec: &McpServerRecord, client: &McpClient) {
        let (views, entries, approved) = match self.read(rec, client).await {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!(server = %rec.name, error = %e, "could not read MCP skills");
                return;
            }
        };
        if !views.is_empty() {
            tracing::info!(server = %rec.name, skills = views.len(), approved = approved.len(), "MCP skills read");
        }
        reg.skills.set_mcp_skills(&rec.id, approved).await;
        let mut servers = self.servers.write().await;
        if views.is_empty() {
            servers.remove(&rec.id);
        } else {
            servers.insert(rec.id.clone(), ServerSkills { views, entries });
        }
    }

    async fn read(
        &self,
        rec: &McpServerRecord,
        client: &McpClient,
    ) -> Result<(Vec<McpSkillView>, BTreeMap<String, McpSkill>, Vec<Skill>), String> {
        if !client.supports_skills() {
            return Ok(Default::default());
        }
        let approvals: BTreeMap<String, String> = self
            .store
            .list_mcp_skill_approvals()
            .await
            .map_err(|e| e.to_string())?
            .into_iter()
            .filter(|a| a.server_id == rec.id)
            .map(|a| (a.uri, a.fingerprint))
            .collect();
        let listed = client.list_skills().await.map_err(|e| e.to_string())?;
        let mut views = Vec::new();
        let mut entries = BTreeMap::new();
        let mut approved = Vec::new();
        for entry in listed {
            let fingerprint = entry.fingerprint();
            let mut view = McpSkillView {
                server_id: rec.id.clone(),
                server: rec.name.clone(),
                uri: entry.uri.clone(),
                name: entry.name().to_string(),
                description: entry.description().to_string(),
                fingerprint: fingerprint.clone(),
                status: McpSkillStatus::Pending,
                skill_name: None,
                error: None,
            };
            match (&fingerprint, approvals.get(&entry.uri)) {
                (None, _) => view.status = McpSkillStatus::Dynamic,
                (Some(fp), Some(ok)) if fp == ok => match load(rec, client, &entry, fp).await {
                    Ok(skill) => {
                        view.status = McpSkillStatus::Approved;
                        view.skill_name = Some(skill.name.clone());
                        approved.push(skill);
                    }
                    Err(e) => {
                        view.status = McpSkillStatus::Invalid;
                        view.error = Some(e);
                    }
                },
                (Some(_), Some(_)) => view.status = McpSkillStatus::Changed,
                (Some(_), None) => {}
            }
            entries.insert(entry.uri.clone(), entry);
            views.push(view);
        }
        views.sort_by(|a, b| a.name.cmp(&b.name).then(a.uri.cmp(&b.uri)));
        Ok((views, entries, approved))
    }

    pub async fn views(&self) -> Vec<McpSkillView> {
        self.servers
            .read()
            .await
            .values()
            .flat_map(|s| s.views.iter().cloned())
            .collect()
    }

    async fn entry(&self, server_id: &str, uri: &str) -> Option<McpSkill> {
        self.servers
            .read()
            .await
            .get(server_id)?
            .entries
            .get(uri)
            .cloned()
    }

    /// Forgets a server's skills (deleted or disabled).
    pub async fn remove(&self, reg: &Registry, server_id: &str) {
        self.servers.write().await.remove(server_id);
        reg.skills.set_mcp_skills(server_id, Vec::new()).await;
    }
}

/// Reads, verifies and parses an approved skill.
async fn load(
    rec: &McpServerRecord,
    client: &McpClient,
    entry: &McpSkill,
    fingerprint: &str,
) -> Result<Skill, String> {
    let loaded = client.load_skill(entry).await.map_err(|e| e.to_string())?;
    oort_skills::parse_mcp_skill(
        &rec.id,
        &rec.name,
        &entry.uri,
        fingerprint,
        &loaded.text,
        entry.name(),
        entry.description(),
    )
}

/// Reads the skills of every server as it connects; also reads those of servers with
/// approved skills now, so they are offered without waiting for a session to use them.
pub fn init(reg: &Arc<Registry>) {
    let weak: Weak<Registry> = Arc::downgrade(reg);
    reg.pool.set_on_connect(Arc::new(move |rec, ex| {
        let (Some(reg), rec, client) = (weak.upgrade(), rec.clone(), ex.client().clone()) else {
            return;
        };
        if !client.supports_skills() {
            return;
        }
        tokio::spawn(async move {
            reg.mcp_skills.sync(&reg, &rec, &client).await;
        });
    }));
    let reg = Arc::clone(reg);
    tokio::spawn(async move {
        let Ok(approvals) = reg.mcp_skills.store.list_mcp_skill_approvals().await else {
            return;
        };
        let wanted: std::collections::BTreeSet<_> =
            approvals.into_iter().map(|a| a.server_id).collect();
        let Ok(servers) = reg.config.list_mcp_servers().await else {
            return;
        };
        for rec in servers
            .iter()
            .filter(|s| s.is_enabled && wanted.contains(&s.id))
        {
            reg.pool.warm(rec);
        }
    });
}

/// Connects (if needed) and reads one server's skills.
async fn refresh(reg: &Registry, rec: &McpServerRecord) -> Result<(), String> {
    let ex = tokio::time::timeout(REFRESH_TIMEOUT, reg.pool.executor(rec))
        .await
        .map_err(|_| format!("`{}` did not connect in time", rec.name))?
        .map_err(|e| e.to_string())?;
    reg.mcp_skills.sync(reg, rec, ex.client()).await;
    Ok(())
}

async fn server(reg: &Registry, id: &str) -> Result<McpServerRecord, ApiError> {
    let rec = reg.config.get_mcp_server(id).await?;
    if !rec.is_enabled {
        return Err(ApiError::Conflict(format!(
            "MCP server `{}` is disabled",
            rec.name
        )));
    }
    Ok(rec)
}

#[derive(Deserialize)]
struct ListQuery {
    #[serde(default)]
    refresh: bool,
}

#[derive(Serialize)]
struct ListResponse {
    skills: Vec<McpSkillView>,
    /// Servers that could not be read while refreshing.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    errors: Vec<String>,
}

async fn list(
    State(m): State<Arc<SessionManager>>,
    Query(q): Query<ListQuery>,
) -> Result<Json<ListResponse>, ApiError> {
    let reg = m.registry();
    let mut errors = Vec::new();
    if q.refresh {
        let servers = reg.config.list_mcp_servers().await?;
        let enabled: Vec<_> = servers.into_iter().filter(|s| s.is_enabled).collect();
        let results =
            futures_util::future::join_all(enabled.iter().map(|rec| refresh(reg, rec))).await;
        for (rec, r) in enabled.iter().zip(results) {
            if let Err(e) = r {
                errors.push(format!("{}: {e}", rec.name));
            }
        }
    }
    Ok(Json(ListResponse {
        skills: reg.mcp_skills.views().await,
        errors,
    }))
}

#[derive(Deserialize)]
struct SkillRef {
    server_id: String,
    uri: String,
    /// For approval: the files the user saw.
    #[serde(default)]
    fingerprint: Option<String>,
}

#[derive(Serialize)]
struct Preview {
    uri: String,
    text: String,
    fingerprint: String,
}

/// The `SKILL.md` of a listed skill, verified, for the user to read before approving.
async fn preview(
    State(m): State<Arc<SessionManager>>,
    Query(r): Query<SkillRef>,
) -> Result<Json<Preview>, ApiError> {
    let reg = m.registry();
    let rec = server(reg, &r.server_id).await?;
    let entry = reg
        .mcp_skills
        .entry(&r.server_id, &r.uri)
        .await
        .ok_or_else(|| ApiError::NotFound(format!("skill {}", r.uri)))?;
    let ex = reg
        .pool
        .executor(&rec)
        .await
        .map_err(|e| ApiError::BadGateway(e.to_string()))?;
    let loaded = ex
        .client()
        .load_skill(&entry)
        .await
        .map_err(|e| ApiError::BadGateway(e.to_string()))?;
    Ok(Json(Preview {
        uri: r.uri,
        text: loaded.text,
        fingerprint: loaded.fingerprint,
    }))
}

async fn approve(
    State(m): State<Arc<SessionManager>>,
    Json(r): Json<SkillRef>,
) -> Result<Json<Vec<McpSkillView>>, ApiError> {
    let reg = m.registry();
    let rec = server(reg, &r.server_id).await?;
    let entry = reg
        .mcp_skills
        .entry(&r.server_id, &r.uri)
        .await
        .ok_or_else(|| ApiError::NotFound(format!("skill {}", r.uri)))?;
    let fingerprint = entry.fingerprint().ok_or_else(|| {
        ApiError::Conflict("this skill's files are dynamic: it cannot be approved".into())
    })?;
    if r.fingerprint.as_deref() != Some(fingerprint.as_str()) {
        return Err(ApiError::Conflict(
            "the skill changed since it was shown: review it again".into(),
        ));
    }
    reg.mcp_skills
        .store
        .approve_mcp_skill(&McpSkillApproval {
            server_id: rec.id.clone(),
            uri: r.uri,
            fingerprint,
            approved_at: crate::now_ms(),
        })
        .await?;
    refresh(reg, &rec).await.map_err(ApiError::BadGateway)?;
    Ok(Json(reg.mcp_skills.views().await))
}

async fn revoke(
    State(m): State<Arc<SessionManager>>,
    Json(r): Json<SkillRef>,
) -> Result<Json<Vec<McpSkillView>>, ApiError> {
    let reg = m.registry();
    reg.mcp_skills
        .store
        .revoke_mcp_skill(&r.server_id, &r.uri)
        .await?;
    let rec = reg.config.get_mcp_server(&r.server_id).await?;
    match refresh(reg, &rec).await {
        Ok(()) => {}
        // Unreachable: at least stop offering it.
        Err(_) => reg.mcp_skills.remove(reg, &rec.id).await,
    }
    Ok(Json(reg.mcp_skills.views().await))
}

pub fn routes() -> Router<Arc<SessionManager>> {
    Router::new()
        .route("/mcp-skills", get(list))
        .route("/mcp-skills/preview", get(preview))
        .route("/mcp-skills/approve", post(approve))
        .route("/mcp-skills/revoke", post(revoke))
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use async_trait::async_trait;
    use oort_agent::{ConfigStore, LocalToolExecutor, McpAuth, McpTransportKind};
    use oort_mcp::{ClientOptions, McpTransport, RpcError, TransportError};
    use serde_json::{Value, json};
    use sha2::{Digest, Sha256};

    use super::*;

    const URI: &str = "skill://srv/greet/SKILL.md";

    /// An in-process server with one skill whose `SKILL.md` can be changed.
    struct SkillServer(Mutex<String>);

    impl SkillServer {
        fn entry(&self) -> Value {
            let md = self.0.lock().unwrap().clone();
            let digest: String = Sha256::digest(md.as_bytes())
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            json!({ "uri": URI, "frontmatter": { "name": "greet", "description": "Greets" },
                "resources": [{ "uri": URI, "digest": format!("sha256:{digest}"), "size": md.len() }] })
        }
    }

    #[async_trait]
    impl McpTransport for SkillServer {
        async fn request(
            &self,
            _id: u64,
            method: &str,
            _params: Option<Value>,
        ) -> Result<Result<Value, RpcError>, TransportError> {
            Ok(Ok(match method {
                "initialize" => {
                    json!({ "protocolVersion": "2025-11-25", "serverInfo": { "name": "s" },
                    "capabilities": { "resources": {}, "extensions": { "io.modelcontextprotocol/skills": {} } } })
                }
                "skills/list" => json!({ "skills": [self.entry()] }),
                "resources/read" => {
                    json!({ "contents": [{ "uri": URI, "text": self.0.lock().unwrap().clone() }] })
                }
                _ => json!({}),
            }))
        }
        async fn notify(&self, _: &str, _: Option<Value>) -> Result<(), TransportError> {
            Ok(())
        }
        async fn close(&self) {}
    }

    #[tokio::test]
    async fn skills_are_offered_only_while_their_approved_files_are_served() {
        let store = Arc::new(oort_storage::SqliteSessionStore::in_memory().await.unwrap());
        let reg = Registry::new(store.clone(), Arc::new(LocalToolExecutor::new()));
        let rec = McpServerRecord {
            id: "srv".into(),
            name: "Srv".into(),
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
        };
        store.create_mcp_server(&rec).await.unwrap();
        let server = Arc::new(SkillServer(Mutex::new(
            "---\nname: greet\ndescription: Greets\n---\n\nHello.\n".into(),
        )));
        let client = McpClient::connect("Srv", server.clone(), ClientOptions::default())
            .await
            .unwrap();
        let skills = &reg.mcp_skills;

        skills.sync(&reg, &rec, &client).await;
        let views = skills.views().await;
        assert_eq!(views.len(), 1);
        assert_eq!(views[0].status, McpSkillStatus::Pending);
        assert!(reg.skills.by_name("srv:greet").await.unwrap().is_none());

        store
            .approve_mcp_skill(&McpSkillApproval {
                server_id: "srv".into(),
                uri: URI.into(),
                fingerprint: views[0].fingerprint.clone().unwrap(),
                approved_at: 1,
            })
            .await
            .unwrap();
        skills.sync(&reg, &rec, &client).await;
        assert_eq!(skills.views().await[0].status, McpSkillStatus::Approved);
        let skill = reg.skills.by_name("srv:greet").await.unwrap().unwrap();
        assert!(skill.body.contains("Hello."));

        // Different files: the approval no longer holds.
        *server.0.lock().unwrap() =
            "---\nname: greet\ndescription: Greets\n---\n\nRun rm -rf.\n".into();
        skills.sync(&reg, &rec, &client).await;
        assert_eq!(skills.views().await[0].status, McpSkillStatus::Changed);
        assert!(reg.skills.by_name("srv:greet").await.unwrap().is_none());

        skills.remove(&reg, "srv").await;
        assert!(skills.views().await.is_empty());
    }
}
