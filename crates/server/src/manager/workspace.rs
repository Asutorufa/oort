//! Which directory, on which machine, a session works in.

use oort_storage::acp::{AcpAgentRecord, AcpTransport};
use oort_workbench::NamedLocalRoot;

use super::{SessionManager, private};
use crate::api::{ApiError, CreateSessionRequest, PatchSessionRequest};
use crate::registry::Place;

/// The one directory an external agent works in.
#[derive(Debug, Default)]
pub(super) struct AgentWorkspace {
    pub path: Option<String>,
    /// The Project root it is.
    pub alias: String,
    pub place: Place,
}

impl SessionManager {
    /// Changes a session's `workspace_root`, the machine it is on, or both.
    pub(super) async fn change_workspace(
        &self,
        id: &str,
        req: &PatchSessionRequest,
    ) -> Result<(), ApiError> {
        let lineage = self.store.load_state(id).await?.meta.lineage;
        let current = Place::of_session(&lineage);
        let place = match (&req.workspace_ssh_host_id, &req.remote_node_id) {
            (None, None) => current.clone(),
            (ssh, node) => Place::new(ssh.as_deref(), node.as_deref())?,
        };
        if place != current {
            private::reject_private(id, "moving to another host")?;
        }
        let root = req.workspace_root.clone().or(lineage.workspace_root);
        let root = match root.as_deref().map(str::trim).filter(|r| !r.is_empty()) {
            Some(r) => Some(self.registry.workspace_path(&place, r).await?),
            None => None,
        };
        // Without a directory there is no machine either.
        let place = if root.is_some() { place } else { Place::Local };
        self.store.set_workspace_root(id, root.as_deref()).await?;
        if !oort_agent::is_private_session(id) {
            let r = &self.registry;
            let (ssh, node) = (place.ssh_host_id(), place.remote_node_id());
            if node.is_none() {
                r.nodes.store().set_session_remote_node(id, None).await?;
                r.ssh_hosts.set_session_ssh_host(id, ssh.as_deref()).await?;
            } else {
                r.nodes
                    .store()
                    .set_session_remote_node(id, node.as_deref())
                    .await?;
            }
        }
        // MCP `roots/list` only ever carries local directories.
        self.registry
            .pool
            .set_workspace_root(root.as_deref().filter(|_| place.is_local()))
            .await;
        Ok(())
    }

    /// Where `agent` works: the Project's primary root on its machine, or the requested folder.
    pub(super) async fn agent_workspace(
        &self,
        agent: &AcpAgentRecord,
        req: &CreateSessionRequest,
        project_roots: &[NamedLocalRoot],
    ) -> Result<AgentWorkspace, ApiError> {
        let node = match &agent.transport {
            AcpTransport::Node { remote_node_id, .. } => Some(remote_node_id.as_str()),
            _ => None,
        };
        if !project_roots.is_empty() {
            let here = |r: &&NamedLocalRoot| match node {
                Some(id) => r.remote.as_ref().and_then(|r| r.node_id()) == Some(id),
                None => !r.is_remote(),
            };
            let mut mine = project_roots.iter().filter(here);
            let root = mine.clone().find(|r| r.is_primary).or_else(|| mine.next());
            return Ok(
                root.map_or_else(AgentWorkspace::default, |r| AgentWorkspace {
                    path: Some(r.path.display().to_string()),
                    alias: r.alias.clone(),
                    place: node.map_or(Place::Local, |id| Place::Node(id.into())),
                }),
            );
        }
        let root = req.workspace_root.as_deref().map(str::trim);
        let Some(root) = root.filter(|r| !r.is_empty()) else {
            return Ok(AgentWorkspace::default());
        };
        let place = Place::new(
            req.workspace_ssh_host_id.as_deref(),
            req.remote_node_id.as_deref(),
        )?;
        // An agent on a node only sees that machine, and nobody else sees the node's folders.
        if place.remote_node_id().as_deref() != node {
            return Err(ApiError::BadRequest(format!(
                "agent `{}` does not run on the machine of the folder `{root}`",
                agent.name
            )));
        }
        Ok(AgentWorkspace {
            path: Some(self.registry.workspace_path(&place, root).await?),
            alias: String::new(),
            place,
        })
    }
}
