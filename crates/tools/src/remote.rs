//! A workspace root on another machine, however it is reached: over SSH (#100) or through a
//! reverse-connected node (#322).

use std::pin::Pin;
use std::process::Output;
use std::sync::Arc;
use std::time::Duration;

use oort_agent::ToolError;
use tokio::io::AsyncRead;

use crate::{NodeWorkspaceBackend, RemoteHost, SshWorkspaceBackend, WorkspaceBackend};

#[derive(Debug, Clone)]
pub enum RemoteRoot {
    Ssh(Arc<SshWorkspaceBackend>),
    Node(Arc<NodeWorkspaceBackend>),
}

/// A remote file on its way here; dropping the reader ends the transfer.
pub struct RemoteFile {
    pub size: u64,
    pub reader: Pin<Box<dyn AsyncRead + Send>>,
}

macro_rules! on {
    ($self:expr, $b:ident => $e:expr) => {
        match $self {
            Self::Ssh($b) => $e,
            Self::Node($b) => $e,
        }
    };
}

impl RemoteRoot {
    pub fn host(&self) -> RemoteHost {
        match self {
            Self::Ssh(b) => RemoteHost::Ssh(b.target().name.clone()),
            Self::Node(b) => RemoteHost::Node(b.node().name()),
        }
    }

    /// Id of the remote node it is on, if it is on one.
    pub fn node_id(&self) -> Option<&str> {
        match self {
            Self::Ssh(_) => None,
            Self::Node(b) => Some(&b.node().id),
        }
    }

    /// The path on that machine.
    pub fn root(&self) -> &str {
        on!(self, b => b.root())
    }

    pub fn backend(&self) -> Arc<dyn WorkspaceBackend> {
        on!(self, b => b.clone())
    }

    /// The same machine at another directory.
    pub fn with_root(&self, root: impl Into<String>) -> Self {
        match self {
            Self::Ssh(b) => Self::Ssh(Arc::new(b.with_root(root))),
            Self::Node(b) => Self::Node(Arc::new(b.with_root(root))),
        }
    }

    pub async fn list_files(&self, start: &str, limit: usize) -> Result<Vec<String>, ToolError> {
        on!(self, b => b.list_files(start, limit).await)
    }

    /// Direct children of `rel` as `(name, is_dir, size_bytes)`.
    pub async fn list_dir_entries(
        &self,
        rel: &str,
        include_hidden: bool,
    ) -> Result<Vec<(String, bool, u64)>, ToolError> {
        on!(self, b => b.list_dir_entries(rel, include_hidden).await)
    }

    /// A file's size and its first `MAX_FILE_INDEX_BYTES`.
    pub async fn read_bytes(&self, rel: &str) -> Result<(u64, Vec<u8>), ToolError> {
        on!(self, b => b.read_bytes(rel).await)
    }

    pub async fn write_bytes(&self, rel: &str, bytes: &[u8]) -> Result<(), ToolError> {
        on!(self, b => b.write_bytes(rel, bytes).await)
    }

    pub async fn mkdir(&self, rel: &str) -> Result<(), ToolError> {
        on!(self, b => b.mkdir(rel).await)
    }

    pub async fn rename_entry(&self, from: &str, to: &str) -> Result<(), ToolError> {
        on!(self, b => b.rename_entry(from, to).await)
    }

    pub async fn copy_entry(&self, from: &str, to: &str) -> Result<(), ToolError> {
        match self {
            Self::Ssh(_) => Err(ToolError::Failed(
                "copying entries is not supported on remote SSH workspaces yet".into(),
            )),
            Self::Node(b) => b.copy_entry(from, to).await,
        }
    }

    pub async fn delete_entry(&self, rel: &str, recursive: bool) -> Result<(), ToolError> {
        on!(self, b => b.delete_entry(rel, recursive).await)
    }

    pub async fn open_download(&self, rel: &str) -> Result<RemoteFile, ToolError> {
        match self {
            Self::Ssh(b) => {
                let f = b.open_download(rel).await?;
                Ok(RemoteFile {
                    size: f.size,
                    reader: Box::pin(f),
                })
            }
            Self::Node(b) => {
                let (size, reader) = b.open_download(rel).await?;
                Ok(RemoteFile {
                    size,
                    reader: Box::pin(reader),
                })
            }
        }
    }

    pub async fn upload_stream<R: AsyncRead + Unpin>(
        &self,
        rel: &str,
        size: u64,
        src: R,
        overwrite: bool,
    ) -> Result<(), ToolError> {
        on!(self, b => b.upload_stream(rel, size, src, overwrite).await)
    }

    /// `git <args>` in the root; `None` when it could not run there. SSH has its own, fixed
    /// time limit.
    pub async fn git(
        &self,
        args: &[&str],
        stdin: Option<&[u8]>,
        timeout: Duration,
    ) -> Option<Output> {
        match self {
            Self::Ssh(b) => b.git_with_stdin(args, stdin).await,
            Self::Node(b) => b.git(args, stdin, timeout).await,
        }
    }
}
