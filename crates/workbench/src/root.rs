//! A workspace root the workbench, tools and mentions work in.

use std::path::PathBuf;
use std::sync::Arc;

/// One workspace root with its alias and access metadata (#62). `path` is local unless `ssh`
/// is set, in which case it is the remote path on that host (#100).
#[derive(Debug, Clone)]
pub struct NamedLocalRoot {
    pub alias: String,
    pub path: PathBuf,
    pub is_primary: bool,
    pub read_only: bool,
    pub ssh: Option<Arc<oort_tools::SshWorkspaceBackend>>,
}

impl NamedLocalRoot {
    pub fn local(alias: String, path: PathBuf, is_primary: bool, read_only: bool) -> Self {
        Self {
            alias,
            path,
            is_primary,
            read_only,
            ssh: None,
        }
    }

    /// The SSH host's display name for remote roots.
    pub fn ssh_host(&self) -> Option<String> {
        self.ssh.as_ref().map(|b| b.target().name.clone())
    }

    /// The tool backend serving this root.
    pub fn backend(&self) -> Arc<dyn oort_tools::WorkspaceBackend> {
        match &self.ssh {
            Some(b) => b.clone(),
            None => Arc::new(oort_tools::LocalWorkspaceBackend::new(
                self.path.clone(),
                self.read_only,
            )),
        }
    }
}
