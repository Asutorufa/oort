//! - `GET    /api/nodes`             — saved nodes with their live status
//! - `GET    /api/nodes/{id}`        — one of them
//! - `PATCH  /api/nodes/{id}`        — rename it, choose where browsing starts
//! - `DELETE /api/nodes/{id}`        — remove it (409 while a project root uses it)
//! - `POST   /api/nodes/{id}/revoke` — withdraw its token and end its connection
//! - `POST   /api/nodes/enroll`      — a one-time token and the command that uses it

use std::sync::Arc;
use std::time::SystemTime;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Json, Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::routing::{get, post};
use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use oort_storage::remote_nodes::{NewNodeEnrollment, RemoteNode, RemoteNodePatch};
use serde::{Deserialize, Serialize};

use super::{NodeHub, hash, workspace_path};
use crate::api::ApiError;
use crate::manager::SessionManager;

type AppState = Arc<SessionManager>;
type ApiResult<T> = Result<Json<T>, ApiError>;

const ENROLLMENT_MINUTES: i64 = 15;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/nodes", get(list))
        .route("/nodes/enroll", post(enroll))
        .route("/nodes/{id}", get(one).patch(update).delete(delete))
        .route("/nodes/{id}/revoke", post(revoke))
}

#[derive(Debug, Serialize)]
struct NodeView {
    #[serde(flatten)]
    node: RemoteNode,
    online: bool,
    connected_at: Option<String>,
    /// Round trip of the last heartbeat.
    latency_ms: Option<u32>,
}

fn stamp(t: impl Into<DateTime<Utc>>) -> String {
    t.into().to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn view(hub: &NodeHub, mut node: RemoteNode) -> NodeView {
    let conn = hub.connection(&node.id);
    if conn.is_some() {
        node.last_seen_at = Some(stamp(SystemTime::now()));
    }
    NodeView {
        online: conn.is_some(),
        connected_at: conn.as_ref().map(|c| stamp(c.since)),
        latency_ms: conn.and_then(|c| c.latency_ms()),
        node,
    }
}

/// A display name, `None` for an unusable one.
pub(super) fn clean_name(name: &str) -> Option<String> {
    let name = name.trim();
    let ok = !name.is_empty() && name.chars().count() <= 64 && !name.chars().any(char::is_control);
    ok.then(|| name.to_string())
}

fn valid_name(name: &str) -> Result<String, ApiError> {
    clean_name(name)
        .ok_or_else(|| ApiError::BadRequest("the name must be 1 to 64 printable characters".into()))
}

async fn list(State(m): State<AppState>) -> ApiResult<Vec<NodeView>> {
    let hub = &m.registry().nodes;
    let nodes = hub.store().list_remote_nodes().await?;
    Ok(Json(nodes.into_iter().map(|n| view(hub, n)).collect()))
}

async fn one(State(m): State<AppState>, Path(id): Path<String>) -> ApiResult<NodeView> {
    let hub = &m.registry().nodes;
    Ok(Json(view(hub, hub.store().get_remote_node(&id).await?)))
}

async fn update(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Json(patch): Json<RemoteNodePatch>,
) -> ApiResult<NodeView> {
    let hub = &m.registry().nodes;
    hub.store().get_remote_node(&id).await?;
    let node = hub.get(&id).await?;
    let default_path = match patch.default_path.as_deref().map(str::trim) {
        // Back to what the node suggests, which is known while it is connected.
        Some("") => Some(
            node.online()
                .and_then(|c| c.info.default_path.clone())
                .unwrap_or_default(),
        ),
        Some(p) => Some(workspace_path(&node, p).await?),
        None => None,
    };
    let patch = RemoteNodePatch {
        name: patch.name.as_deref().map(valid_name).transpose()?,
        default_path,
    };
    let saved = hub.store().update_remote_node(&id, patch).await?;
    node.set_name(&saved.name);
    Ok(Json(view(hub, saved)))
}

async fn delete(State(m): State<AppState>, Path(id): Path<String>) -> Result<StatusCode, ApiError> {
    m.registry().nodes.delete(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn revoke(State(m): State<AppState>, Path(id): Path<String>) -> ApiResult<NodeView> {
    let hub = &m.registry().nodes;
    Ok(Json(view(hub, hub.revoke(&id).await?)))
}

#[derive(Debug, Default, Deserialize)]
struct EnrollRequest {
    /// Without one, the node takes its host name.
    #[serde(default)]
    name: Option<String>,
    /// Pairs this node again instead of adding one.
    #[serde(default)]
    node_id: Option<String>,
}

#[derive(Debug, Serialize)]
struct Enrollment {
    /// Shown once; works once.
    token: String,
    expires_at: String,
    server_url: String,
    /// To run on the machine, in the directory to expose.
    command: String,
}

async fn enroll(
    State(m): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Enrollment> {
    let req: EnrollRequest = crate::routes::optional_body(&body)?;
    let store = m.registry().nodes.store();
    if let Some(id) = &req.node_id {
        store.get_remote_node(id).await?;
    }
    let name = req.name.filter(|n| !n.trim().is_empty());
    let name = name.as_deref().map(valid_name).transpose()?;
    let server_url = server_url(m.registry().public_url.as_deref(), &headers)?;
    let token = format!("oort_enroll_{}", oort_mcp::oauth::random_token(24));
    let expires_at = Utc::now() + TimeDelta::minutes(ENROLLMENT_MINUTES);
    store
        .create_node_enrollment(NewNodeEnrollment {
            token_hash: hash(&token),
            name,
            node_id: req.node_id,
            expires_at,
        })
        .await?;
    Ok(Json(Enrollment {
        command: format!("oort-node connect --server {server_url} --token {token}"),
        expires_at: stamp(expires_at),
        server_url,
        token,
    }))
}

/// Where the user's machines reach this server: the configured public URL, else the address the
/// browser uses. It ends up in a command line, hence the parsing.
fn server_url(public: Option<&str>, headers: &HeaderMap) -> Result<String, ApiError> {
    let header = |name| headers.get(name).and_then(|v| v.to_str().ok());
    let origin = header(header::ORIGIN).filter(|o| *o != "null");
    let url = match (public, origin, header(header::HOST)) {
        (Some(u), ..) => u.to_string(),
        (None, Some(o), _) => o.to_string(),
        (None, None, Some(h)) => format!("http://{h}"),
        (None, None, None) => String::new(),
    };
    reqwest::Url::parse(&url)
        .ok()
        .filter(|u| matches!(u.scheme(), "http" | "https") && u.has_host())
        .filter(|u| {
            !u.as_str()
                .contains([' ', '\'', '"', '`', '$', ';', '&', '|', '(', ')'])
        })
        .map(|u| u.as_str().trim_end_matches('/').to_string())
        .ok_or_else(|| {
            ApiError::BadRequest(
                "this server's address is unknown; set the public URL (--public-url)".into(),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_connect_command_uses_a_reachable_address() {
        let mut h = HeaderMap::new();
        assert!(server_url(None, &h).is_err());
        h.insert("host", "10.0.0.2:3000".parse().unwrap());
        assert_eq!(server_url(None, &h).unwrap(), "http://10.0.0.2:3000");
        h.insert("origin", "https://oort.example".parse().unwrap());
        assert_eq!(server_url(None, &h).unwrap(), "https://oort.example");
        assert_eq!(
            server_url(Some("https://a.b/oort/"), &h).unwrap(),
            "https://a.b/oort"
        );
        h.insert("origin", "http://a;reboot".parse().unwrap());
        assert!(server_url(None, &h).is_err());
    }
}
