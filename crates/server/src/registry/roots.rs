//! Where a session's workspace roots are: on this machine, on an SSH host (#100) or on a
//! reverse-connected node (#322).

use std::sync::Arc;

use oort_agent::Lineage;
use oort_storage::projects::ProjectRoot;
use oort_storage::ssh_hosts::SshHost;
use oort_tools::{NodeWorkspaceBackend, RemoteRoot, SshWorkspaceBackend};
use oort_workbench::NamedLocalRoot;

use super::Registry;
use crate::api::ApiError;
use crate::manager::{canonical_workspace, remote_workspace_path};

/// The machine a workspace path belongs to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Place {
    #[default]
    Local,
    /// A saved SSH host, by id.
    Ssh(String),
    /// A remote node, by id.
    Node(String),
}

impl Place {
    /// From the two ids of a request; empty ones count as absent.
    pub fn new(ssh_host_id: Option<&str>, remote_node_id: Option<&str>) -> Result<Self, ApiError> {
        let id = |v: Option<&str>| {
            v.map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        match (id(ssh_host_id), id(remote_node_id)) {
            (None, None) => Ok(Self::Local),
            (Some(h), None) => Ok(Self::Ssh(h)),
            (None, Some(n)) => Ok(Self::Node(n)),
            (Some(_), Some(_)) => Err(ApiError::BadRequest(
                "a workspace is on an SSH host or on a remote node, not on both".into(),
            )),
        }
    }

    fn stored(ssh_host_id: &Option<String>, remote_node_id: &Option<String>) -> Self {
        match (ssh_host_id, remote_node_id) {
            (_, Some(n)) => Self::Node(n.clone()),
            (Some(h), None) => Self::Ssh(h.clone()),
            (None, None) => Self::Local,
        }
    }

    /// Where a standalone session's `workspace_root` is.
    pub fn of_session(l: &Lineage) -> Self {
        Self::stored(&l.workspace_ssh_host_id, &l.remote_node_id)
    }

    pub fn of_root(r: &ProjectRoot) -> Self {
        Self::stored(&r.ssh_host_id, &r.remote_node_id)
    }

    pub fn is_local(&self) -> bool {
        *self == Self::Local
    }

    pub fn ssh_host_id(&self) -> Option<String> {
        match self {
            Self::Ssh(h) => Some(h.clone()),
            _ => None,
        }
    }

    pub fn remote_node_id(&self) -> Option<String> {
        match self {
            Self::Node(n) => Some(n.clone()),
            _ => None,
        }
    }
}

/// The transport target of a saved SSH host.
pub fn ssh_target(h: &SshHost) -> oort_tools::SshTarget {
    oort_tools::SshTarget {
        id: h.id.clone(),
        name: h.name.clone(),
        host: h.host.clone(),
        port: h.port,
        username: h.username.clone(),
        identity_file: h.identity_file.clone(),
        proxy_jump: h.proxy_jump.clone(),
        strict_host_key: oort_tools::StrictHostKey::parse(&h.strict_host_key).unwrap_or_default(),
    }
}

/// A session's `workspace_root` when it is a local directory (not on another machine): its Git
/// worktree (#106) while it has one.
pub fn local_workspace_root(lineage: &Lineage) -> Option<std::path::PathBuf> {
    (!lineage.is_remote())
        .then(|| effective_workspace_root(lineage).map(Into::into))
        .flatten()
}

/// The directory the session's tools use for `workspace_root`: the worktree (#106) that
/// isolates it, else `workspace_root` itself (which always keeps the source repository).
pub fn effective_workspace_root(lineage: &Lineage) -> Option<String> {
    match (&lineage.worktree, &lineage.workspace_root) {
        (Some(w), Some(root)) if !lineage.is_remote() && *root == w.source_path => {
            Some(w.path.clone())
        }
        _ => lineage.workspace_root.clone(),
    }
}

/// Serves the root the session's worktree (#106) isolates from the worktree directory.
pub fn apply_worktree(lineage: &Lineage, roots: &mut [oort_workbench::NamedLocalRoot]) {
    let Some(w) = &lineage.worktree else { return };
    if let Some(r) = roots.iter_mut().find(|r| {
        !r.is_remote() && r.alias == w.root_alias && r.path == std::path::Path::new(&w.source_path)
    }) {
        r.path = std::path::PathBuf::from(&w.path);
    }
}

/// The tool dispatcher over `roots` (`None` without roots).
pub fn workspace_set_from(
    roots: &[oort_workbench::NamedLocalRoot],
) -> Option<Arc<oort_tools::WorkspaceSet>> {
    if roots.is_empty() {
        return None;
    }
    Some(Arc::new(oort_tools::WorkspaceSet::from_roots(
        roots
            .iter()
            .map(|r| oort_tools::NamedRoot {
                alias: r.alias.clone(),
                is_primary: r.is_primary,
                read_only: r.read_only,
                backend: r.backend(),
            })
            .collect(),
    )))
}

impl Registry {
    /// The transport target of a saved SSH host.
    pub async fn ssh_target(&self, id: &str) -> Result<Arc<oort_tools::SshTarget>, ApiError> {
        let host = self.ssh_hosts.get_ssh_host(id).await.map_err(|e| match e {
            oort_agent::StoreError::NotFound(_) => {
                ApiError::BadRequest(format!("unknown SSH host `{id}`"))
            }
            other => other.into(),
        })?;
        Ok(Arc::new(ssh_target(&host)))
    }

    /// `path` as it is stored for a workspace at `place`, checked as far as possible.
    pub async fn workspace_path(&self, place: &Place, path: &str) -> Result<String, ApiError> {
        match place {
            Place::Local => canonical_workspace(path),
            Place::Ssh(id) => {
                self.ssh_target(id).await?;
                remote_workspace_path(path)
            }
            Place::Node(id) => {
                let node = self.nodes.get(id).await?;
                crate::nodes::workspace_path(&node, path).await
            }
        }
    }

    /// The remote side of a root (`None` for a local one). Fails when the host or node no longer
    /// exists; a node may be offline.
    pub async fn remote_root(
        &self,
        place: &Place,
        path: &str,
        read_only: bool,
    ) -> Result<Option<RemoteRoot>, ApiError> {
        Ok(match place {
            Place::Local => None,
            Place::Ssh(id) => {
                let target = self.ssh_target(id).await?;
                let b = SshWorkspaceBackend::new(target, path, read_only);
                Some(RemoteRoot::Ssh(Arc::new(b)))
            }
            Place::Node(id) => {
                let node = self.nodes.get(id).await?;
                let b = NodeWorkspaceBackend::new(node, path, read_only);
                Some(RemoteRoot::Node(Arc::new(b)))
            }
        })
    }

    /// A session's only root.
    pub async fn single_root(&self, place: &Place, path: &str) -> Result<NamedLocalRoot, ApiError> {
        Ok(NamedLocalRoot {
            remote: self.remote_root(place, path, false).await?,
            ..NamedLocalRoot::local(String::new(), path.into(), true, false)
        })
    }

    /// Every named root of a Project whose machine still exists.
    pub async fn named_roots_for_project(
        &self,
        project: &oort_storage::projects::Project,
    ) -> Vec<NamedLocalRoot> {
        let mut out = Vec::with_capacity(project.roots.len());
        for r in &project.roots {
            match self
                .remote_root(&Place::of_root(r), &r.path, r.read_only)
                .await
            {
                Ok(remote) => out.push(NamedLocalRoot {
                    alias: r.alias.clone(),
                    path: r.path.clone().into(),
                    is_primary: r.is_primary,
                    read_only: r.read_only,
                    remote,
                }),
                Err(e) => tracing::warn!(root = %r.alias, error = %e, "skipping a remote root"),
            }
        }
        out
    }

    /// The named roots of a session: its Project's roots, else its (local or remote)
    /// `workspace_root`.
    pub async fn named_roots_for_lineage(&self, lineage: &Lineage) -> Vec<NamedLocalRoot> {
        if let Some(pid) = lineage.project_id.as_deref()
            && let Ok(project) = self.projects.get_project(pid).await
        {
            let mut roots = self.named_roots_for_project(&project).await;
            if !roots.is_empty() {
                apply_worktree(lineage, &mut roots);
                return roots;
            }
        }
        // A standalone session that mounted its preset's folders.
        if !lineage.workspace_roots.is_empty() {
            let mut roots = crate::preset_roots::named(&lineage.workspace_roots);
            apply_worktree(lineage, &mut roots);
            return roots;
        }
        let Some(root) = effective_workspace_root(lineage) else {
            return Vec::new();
        };
        match self.single_root(&Place::of_session(lineage), &root).await {
            Ok(r) => vec![r],
            Err(e) => {
                tracing::warn!(error = %e, "the workspace's remote host is gone");
                Vec::new()
            }
        }
    }

    /// Resolves a [`oort_tools::WorkspaceSet`] from a session's [`Lineage`] (Project roots or
    /// `workspace_root`).
    pub async fn workspace_set_for_lineage(
        &self,
        lineage: &Lineage,
    ) -> Option<Arc<oort_tools::WorkspaceSet>> {
        workspace_set_from(&self.named_roots_for_lineage(lineage).await)
    }
}
