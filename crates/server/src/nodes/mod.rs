//! Reverse-connected remote nodes (#322): machines without SSH access that run `oort-node`,
//! which dials the server. The hub knows every node's live connection; [`ws`] is the endpoint
//! they dial, [`api`] is `Settings → Remote hosts`.

mod api;
#[cfg(test)]
mod tests;
mod ws;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::Router;
use oort_agent::StoreError;
use oort_node_proto::client::{NodeConn, NodeHandle};
use oort_node_proto::{ControlMessage, ErrorCode, GoodbyeReason, NodeInfo, RemoteError};
use oort_storage::remote_nodes::{RemoteNode, RemoteNodeAbout, RemoteNodeStore};
use sha2::{Digest, Sha256};

use crate::api::ApiError;
use crate::manager::SessionManager;

pub fn routes() -> Router<Arc<SessionManager>> {
    api::routes().route(
        oort_node_proto::WS_PATH.trim_start_matches("/api"),
        axum::routing::get(ws::connect),
    )
}

/// The saved nodes and their connections.
pub struct NodeHub {
    store: Arc<dyn RemoteNodeStore>,
    /// Kept while a node is offline, so what holds a handle works again once it is back.
    handles: Mutex<HashMap<String, Arc<NodeHandle>>>,
    /// Held while a token is checked or withdrawn, so that no connection outlives its token.
    pairing: tokio::sync::Mutex<()>,
}

/// Only hashes of tokens are stored. The tokens are random, so a plain hash is enough.
fn hash(token: &str) -> String {
    use std::fmt::Write;
    Sha256::digest(token.as_bytes())
        .iter()
        .fold(String::new(), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
}

fn about(info: &NodeInfo) -> RemoteNodeAbout {
    RemoteNodeAbout {
        os: info.os.clone(),
        arch: info.arch.clone(),
        version: info.version.clone(),
        capabilities: info.capabilities.names().map(str::to_string).collect(),
        declared_roots: info.declared_roots.clone(),
        default_path: info.default_path.clone(),
        read_only: info.read_only,
    }
}

impl NodeHub {
    pub fn new(store: Arc<dyn RemoteNodeStore>) -> Self {
        Self {
            store,
            handles: Mutex::default(),
            pairing: tokio::sync::Mutex::default(),
        }
    }

    pub fn store(&self) -> &Arc<dyn RemoteNodeStore> {
        &self.store
    }

    fn handle(&self, node: &RemoteNode) -> Arc<NodeHandle> {
        let mut handles = self.handles.lock().expect("node handles");
        let h = handles
            .entry(node.id.clone())
            .or_insert_with(|| Arc::new(NodeHandle::new(&node.id, &node.name)));
        h.set_name(&node.name);
        Arc::clone(h)
    }

    /// A saved node, connected or not.
    pub async fn get(&self, id: &str) -> Result<Arc<NodeHandle>, ApiError> {
        match self.store.get_remote_node(id).await {
            Ok(n) => Ok(self.handle(&n)),
            Err(StoreError::NotFound(_)) => {
                Err(ApiError::BadRequest(format!("unknown remote node `{id}`")))
            }
            Err(e) => Err(e.into()),
        }
    }

    /// A node by id or name.
    pub async fn find(&self, wanted: &str) -> Result<Arc<NodeHandle>, ApiError> {
        let nodes = self.store.list_remote_nodes().await?;
        nodes
            .iter()
            .find(|n| n.id == wanted)
            .or_else(|| nodes.iter().find(|n| n.name == wanted))
            .map(|n| self.handle(n))
            .ok_or_else(|| ApiError::BadRequest(format!("unknown remote node `{wanted}`")))
    }

    /// The live connection of a node.
    pub fn connection(&self, id: &str) -> Option<Arc<NodeConn>> {
        let handles = self.handles.lock().expect("node handles");
        handles.get(id).and_then(|h| h.online())
    }

    /// Withdraws a node's token and ends its connection.
    async fn revoke(&self, id: &str) -> Result<RemoteNode, ApiError> {
        let _pairing = self.pairing.lock().await;
        let node = self.store.revoke_remote_node(id).await?;
        self.disconnect(id);
        Ok(node)
    }

    async fn delete(&self, id: &str) -> Result<(), ApiError> {
        let _pairing = self.pairing.lock().await;
        let node = self.store.get_remote_node(id).await?;
        self.store
            .delete_remote_node(id)
            .await
            .map_err(|e| match e {
                StoreError::Conflict(_) => ApiError::Conflict(format!(
                    "`{}` is still used by a project root; detach it first",
                    node.name
                )),
                e => e.into(),
            })?;
        self.disconnect(id);
        self.handles.lock().expect("node handles").remove(id);
        Ok(())
    }

    fn disconnect(&self, id: &str) {
        let conn = {
            let handles = self.handles.lock().expect("node handles");
            handles.get(id).and_then(|h| h.take())
        };
        if let Some(c) = conn {
            goodbye(&c, GoodbyeReason::Revoked);
        }
    }
}

fn goodbye(conn: &NodeConn, reason: GoodbyeReason) {
    conn.mux.send(&ControlMessage::Goodbye { reason });
    conn.mux.close();
}

/// A refusal of a node as the API reports it.
pub fn api_error(e: RemoteError) -> ApiError {
    match e.code {
        ErrorCode::InvalidArguments | ErrorCode::NotFound | ErrorCode::Unsupported => {
            ApiError::BadRequest(e.message)
        }
        ErrorCode::Denied => ApiError::Forbidden(e.message),
        ErrorCode::AlreadyExists | ErrorCode::Offline => ApiError::Conflict(e.message),
        ErrorCode::Cancelled | ErrorCode::Failed => ApiError::BadGateway(e.message),
    }
}

/// The form in which a directory of a node is stored. A node that is offline cannot check it;
/// it then only has to be an absolute path.
pub async fn workspace_path(node: &NodeHandle, path: &str) -> Result<String, ApiError> {
    let path = path.trim();
    if path.is_empty() || path.chars().any(char::is_control) {
        return Err(ApiError::BadRequest(format!("invalid path `{path}`")));
    }
    if node.online().is_some() {
        return oort_tools::node::resolve_node_root(node, path)
            .await
            .map_err(api_error);
    }
    if !is_absolute(path) || path.split(['/', '\\']).any(|c| c == "..") {
        return Err(ApiError::BadRequest(format!(
            "remote node `{}` is offline, so `{path}` must be an absolute path without `..`",
            node.name()
        )));
    }
    let short = path.trim_end_matches('/');
    Ok(if short.is_empty() { "/" } else { short }.to_string())
}

/// Absolute on the node's system, which can be another one than the server's.
fn is_absolute(path: &str) -> bool {
    let b = path.as_bytes();
    path.starts_with('/')
        || path.starts_with(r"\\")
        || matches!(b, [d, b':', b'/' | b'\\', ..] if d.is_ascii_alphabetic())
}
