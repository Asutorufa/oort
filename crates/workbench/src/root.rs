//! A workspace root the workbench, tools and mentions work in.

use std::path::PathBuf;
use std::sync::Arc;

use oort_tools::{RemoteHost, RemoteRoot};

/// One workspace root with its alias and access metadata (#62). `path` is local unless
/// `remote` is set, in which case it is a path on that machine (#100, #322).
#[derive(Debug, Clone)]
pub struct NamedLocalRoot {
    pub alias: String,
    pub path: PathBuf,
    pub is_primary: bool,
    pub read_only: bool,
    pub remote: Option<RemoteRoot>,
}

impl NamedLocalRoot {
    pub fn local(alias: String, path: PathBuf, is_primary: bool, read_only: bool) -> Self {
        Self {
            alias,
            path,
            is_primary,
            read_only,
            remote: None,
        }
    }

    /// The SSH host's display name for remote roots.
    pub fn ssh_host(&self) -> Option<String> {
        Some(self.host()?.ssh_host()?.to_string())
    }

    /// The remote node's name for roots on one.
    pub fn remote_node(&self) -> Option<String> {
        Some(self.host()?.remote_node()?.to_string())
    }

    pub fn is_remote(&self) -> bool {
        self.remote.is_some()
    }

    fn host(&self) -> Option<RemoteHost> {
        self.remote.as_ref().map(RemoteRoot::host)
    }

    /// The tool backend serving this root.
    pub fn backend(&self) -> Arc<dyn oort_tools::WorkspaceBackend> {
        match &self.remote {
            Some(r) => r.backend(),
            None => Arc::new(oort_tools::LocalWorkspaceBackend::new(
                self.path.clone(),
                self.read_only,
            )),
        }
    }
}
