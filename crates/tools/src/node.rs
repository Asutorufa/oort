//! Workspaces on reverse-connected remote nodes (#322).
//!
//! `oort-node` does what needs the machine: resolving paths inside its declared roots, walking
//! directories, running processes. Everything that shapes a tool's answer (line numbers, edits,
//! diffs) happens here, so a node answers exactly like a local root.

use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Output};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use oort_agent::{ToolContext, ToolError, ToolOutput};
use oort_node_proto::client::{HeldReader, NodeHandle};
use oort_node_proto::{
    Capability, DirEntry, DirListing, ErrorCode, GrepOutput, ProcessSpec, Program, RemoteError,
    ResolvedRoot, RpcCall, StreamExit, StreamOpen,
};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio_util::sync::CancellationToken;

use crate::builtin::workspace::{MAX_FILE_INDEX_BYTES, summary};
use crate::sandboxing::PreparedSandbox;
use crate::terminal_backend::RemotePty;
use crate::workspace_backend::{
    GrepRequest, GrepResult, PlannedFileChange, RemoteHost, TextEdit, WorkspaceBackend,
    already_exists, command_output, compute_edit, compute_write, format_read,
    format_search_in_file, grab, spawn_readers,
};

/// A workspace root on a node, confined to `root` by the node itself.
#[derive(Debug, Clone)]
pub struct NodeWorkspaceBackend {
    node: Arc<NodeHandle>,
    root: String,
    read_only: bool,
}

/// An error of a node as a tool reports it.
pub fn node_error(e: RemoteError) -> ToolError {
    match e.code {
        ErrorCode::InvalidArguments | ErrorCode::Denied => ToolError::InvalidArguments(e.message),
        ErrorCode::Cancelled => ToolError::Cancelled,
        _ => ToolError::Failed(e.message),
    }
}

/// `rel` without the forms that mean the same (`./a`, empty).
fn clean(rel: &str) -> &str {
    let rel = rel.trim();
    let rel = rel.strip_prefix("./").unwrap_or(rel);
    if rel.is_empty() { "." } else { rel }
}

impl NodeWorkspaceBackend {
    pub fn new(node: Arc<NodeHandle>, root: impl Into<String>, read_only: bool) -> Self {
        Self {
            node,
            root: root.into(),
            read_only,
        }
    }

    pub fn node(&self) -> &Arc<NodeHandle> {
        &self.node
    }

    /// The configured path on the node.
    pub fn root(&self) -> &str {
        &self.root
    }

    /// The same node and access at another directory (a sibling Git worktree).
    pub fn with_root(&self, root: impl Into<String>) -> Self {
        Self {
            root: root.into(),
            ..self.clone()
        }
    }

    fn ensure_writable(&self) -> Result<(), ToolError> {
        if self.read_only {
            return Err(ToolError::InvalidArguments(format!(
                "workspace root `{}` is read-only; writes are not permitted",
                self.root_display()
            )));
        }
        Ok(())
    }

    fn display_path(&self, rel: &str) -> PathBuf {
        PathBuf::from(format!("{}/{rel}", self.root.trim_end_matches('/')))
    }

    async fn call<T: serde::de::DeserializeOwned>(&self, call: RpcCall) -> Result<T, ToolError> {
        self.node.call(call).await.map_err(node_error)
    }

    /// The file's size and at most `max` of its bytes.
    async fn fetch(
        &self,
        rel: &str,
        max: u64,
        for_write: bool,
    ) -> Result<(u64, Vec<u8>), RemoteError> {
        let open = StreamOpen::ReadFile {
            root: self.root.clone(),
            path: rel.to_string(),
            max_bytes: Some(max),
            for_write,
        };
        let stream = self.node.open(open).await?;
        let size = stream.info.size.unwrap_or(0);
        let mut buf = Vec::with_capacity(size.min(max) as usize);
        stream
            .into_reader()
            .read_to_end(&mut buf)
            .await
            .map_err(|e| RemoteError::failed(format!("{rel}: {e}")))?;
        Ok((size, buf))
    }

    /// Existing bytes of a file about to be written (`None` when it does not exist).
    async fn fetch_for_write(&self, rel: &str) -> Result<Option<Vec<u8>>, ToolError> {
        match self.fetch(rel, MAX_FILE_INDEX_BYTES, true).await {
            // Replacing it with an edit of its first part would cut it off.
            Ok((size, _)) if size > MAX_FILE_INDEX_BYTES => Err(ToolError::Failed(format!(
                "{rel} is too large to edit ({size} bytes, at most {MAX_FILE_INDEX_BYTES})"
            ))),
            Ok((_, b)) => Ok(Some(b)),
            Err(e) if e.code == ErrorCode::NotFound => Ok(None),
            Err(e) => Err(node_error(e)),
        }
    }

    pub async fn read_bytes(&self, rel: &str) -> Result<(u64, Vec<u8>), ToolError> {
        self.fetch(clean(rel), MAX_FILE_INDEX_BYTES, false)
            .await
            .map_err(node_error)
    }

    pub async fn write_bytes(&self, rel: &str, bytes: &[u8]) -> Result<(), ToolError> {
        self.upload_stream(rel, bytes.len() as u64, bytes, true)
            .await
    }

    /// Streams exactly `size` bytes into a file, atomically. Without `overwrite` an existing
    /// file is an error.
    pub async fn upload_stream<R: AsyncRead + Unpin>(
        &self,
        rel: &str,
        size: u64,
        mut src: R,
        overwrite: bool,
    ) -> Result<(), ToolError> {
        self.ensure_writable()?;
        let rel = clean(rel);
        let open = StreamOpen::WriteFile {
            root: self.root.clone(),
            path: rel.to_string(),
            size,
            overwrite,
        };
        let stream = self.node.open(open).await.map_err(node_error)?;
        match stream.upload(&mut src).await {
            Ok(_) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(already_exists(rel)),
            Err(e) => Err(ToolError::Failed(format!("{rel}: {e}"))),
        }
    }

    /// The whole file as a stream, with its size.
    pub async fn open_download(&self, rel: &str) -> Result<(u64, HeldReader), ToolError> {
        let open = StreamOpen::ReadFile {
            root: self.root.clone(),
            path: clean(rel).to_string(),
            max_bytes: None,
            for_write: false,
        };
        let stream = self.node.open(open).await.map_err(node_error)?;
        Ok((stream.info.size.unwrap_or(0), stream.into_reader()))
    }

    /// Files below `start`, relative to the root.
    pub async fn list_files(&self, start: &str, limit: usize) -> Result<Vec<String>, ToolError> {
        self.call(RpcCall::ListFiles {
            root: self.root.clone(),
            path: clean(start).to_string(),
            limit,
        })
        .await
    }

    /// Direct children of `rel` as `(name, is_dir, size_bytes)`.
    pub async fn list_dir_entries(
        &self,
        rel: &str,
        include_hidden: bool,
    ) -> Result<Vec<(String, bool, u64)>, ToolError> {
        let entries: Vec<DirEntry> = self
            .call(RpcCall::ListDir {
                root: self.root.clone(),
                path: clean(rel).to_string(),
                include_hidden,
            })
            .await?;
        Ok(entries
            .into_iter()
            .map(|e| (e.name, e.is_dir, e.size))
            .collect())
    }

    pub async fn mkdir(&self, rel: &str) -> Result<(), ToolError> {
        self.ensure_writable()?;
        self.call(RpcCall::Mkdir {
            root: self.root.clone(),
            path: clean(rel).to_string(),
        })
        .await
    }

    pub async fn rename_entry(&self, from: &str, to: &str) -> Result<(), ToolError> {
        self.ensure_writable()?;
        self.call(RpcCall::Rename {
            root: self.root.clone(),
            from: clean(from).to_string(),
            to: clean(to).to_string(),
        })
        .await
    }

    pub async fn copy_entry(&self, from: &str, to: &str) -> Result<(), ToolError> {
        self.ensure_writable()?;
        self.call(RpcCall::Copy {
            root: self.root.clone(),
            from: clean(from).to_string(),
            to: clean(to).to_string(),
        })
        .await
    }

    pub async fn delete_entry(&self, rel: &str, recursive: bool) -> Result<(), ToolError> {
        self.ensure_writable()?;
        self.call(RpcCall::Delete {
            root: self.root.clone(),
            path: clean(rel).to_string(),
            recursive,
        })
        .await
    }

    /// `git <args>` in the root (`None` when the node is away or has no git). What the node
    /// refuses to run looks like a failed git.
    pub async fn git(
        &self,
        args: &[&str],
        stdin: Option<&[u8]>,
        timeout: Duration,
    ) -> Option<Output> {
        let spec = ProcessSpec {
            root: self.root.clone(),
            cwd: String::new(),
            program: Program::Git {
                args: args.iter().map(|a| a.to_string()).collect(),
            },
            env: Default::default(),
            stdin: stdin.is_some(),
            pty: None,
        };
        let run = async {
            self.node.require(Capability::Git)?;
            let mut s = self.node.open(StreamOpen::Process(spec)).await?;
            let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
            let (mut input, mut o, mut e) = (s.take_stdin(), s.take_stdout(), s.take_stderr());
            let feed = async {
                if let Some(data) = stdin
                    && input.write_all(data).await.is_ok()
                {
                    let _ = input.finish().await;
                }
            };
            let (_, a, b) =
                tokio::join!(feed, o.read_to_end(&mut stdout), e.read_to_end(&mut stderr));
            a.and(b).map_err(|e| RemoteError::failed(e.to_string()))?;
            let status = exit_status(&s.wait().await?);
            Ok::<_, RemoteError>(Output {
                status,
                stdout,
                stderr,
            })
        };
        match tokio::time::timeout(timeout, run).await {
            Ok(Ok(out)) => Some(out),
            Ok(Err(e)) if e.code == ErrorCode::Denied => Some(Output {
                status: exit_status(&StreamExit {
                    exit_code: Some(128),
                    signal: None,
                }),
                stdout: Vec::new(),
                stderr: e.message.into_bytes(),
            }),
            Ok(Err(e)) => {
                tracing::debug!(node = %self.node.id, error = %e, "git on a remote node");
                None
            }
            Err(_) => None,
        }
    }
}

fn exit_status(e: &StreamExit) -> ExitStatus {
    #[cfg(unix)]
    {
        let raw = match (e.exit_code, &e.signal) {
            (Some(c), _) => (c & 0xff) << 8,
            (None, Some(s)) => s.parse::<i32>().ok().filter(|n| *n > 0).unwrap_or(9),
            (None, None) => 9,
        };
        std::os::unix::process::ExitStatusExt::from_raw(raw)
    }
    #[cfg(windows)]
    {
        std::os::windows::process::ExitStatusExt::from_raw(e.exit_code.unwrap_or(1) as u32)
    }
}

/// The canonical form of a directory a node exposes.
pub async fn resolve_node_root(node: &NodeHandle, path: &str) -> Result<String, RemoteError> {
    let r: ResolvedRoot = node
        .call(RpcCall::ResolveRoot {
            path: path.to_string(),
        })
        .await?;
    Ok(r.path)
}

/// Subdirectories of `path` (empty: the node's default) for the folder picker.
pub async fn browse_node(
    node: &NodeHandle,
    path: &str,
    include_hidden: bool,
    prefix: &str,
    limit: usize,
) -> Result<DirListing, RemoteError> {
    node.call(RpcCall::BrowseDirs {
        path: path.to_string(),
        include_hidden,
        prefix: prefix.to_string(),
        limit,
    })
    .await
}

#[async_trait]
impl WorkspaceBackend for NodeWorkspaceBackend {
    fn root_display(&self) -> String {
        let sep = if self.root.starts_with('/') { "" } else { "/" };
        format!("node://{}{sep}{}", self.node.name(), self.root)
    }

    fn local_path(&self) -> Option<&Path> {
        None
    }

    fn remote_host(&self) -> Option<RemoteHost> {
        Some(RemoteHost::Node(self.node.name()))
    }

    fn remote_pty(
        &self,
        cwd_rel: Option<&str>,
        command: &str,
        interactive: bool,
    ) -> Option<RemotePty> {
        let conn = self.node.require(Capability::Pty).ok()?;
        // Like a local command: reading input it was not given ends at once.
        let command = if interactive || conn.info.os == "windows" {
            command.to_string()
        } else {
            format!("exec </dev/null\n{command}")
        };
        Some(RemotePty {
            node: self.node.clone(),
            root: self.root.clone(),
            cwd: clean(cwd_rel.unwrap_or(".")).to_string(),
            command,
        })
    }

    fn read_only(&self) -> bool {
        self.read_only
    }

    async fn read_file(
        &self,
        rel: &str,
        offset: usize,
        limit: usize,
        max_bytes: usize,
    ) -> Result<String, ToolError> {
        let (size, buf) = self.read_bytes(rel).await?;
        format_read(clean(rel), &buf, size, offset, limit, max_bytes)
    }

    async fn read_bytes(&self, rel: &str, max_bytes: u64) -> Result<(u64, Vec<u8>), ToolError> {
        self.fetch(clean(rel), max_bytes, false)
            .await
            .map_err(node_error)
    }

    async fn search_in_file(
        &self,
        rel: &str,
        pattern: &str,
        context_lines: usize,
        max_matches: usize,
    ) -> Result<String, ToolError> {
        regex::Regex::new(pattern)
            .map_err(|e| ToolError::InvalidArguments(format!("invalid regex `{pattern}`: {e}")))?;
        let (_, buf) = self.read_bytes(rel).await?;
        format_search_in_file(clean(rel), &buf, pattern, context_lines, max_matches)
    }

    async fn plan_write(
        &self,
        rel: &str,
        content: Option<&str>,
        old_string: Option<&str>,
        new_string: Option<&str>,
        replace_all: bool,
    ) -> Result<PlannedFileChange, ToolError> {
        self.ensure_writable()?;
        let rel = clean(rel);
        let existing = self.fetch_for_write(rel).await?;
        let created = existing.is_none();
        let old = match existing {
            Some(b) if b.iter().take(8192).any(|x| *x == 0) => {
                return Err(ToolError::Failed(format!("{rel} is a binary file")));
            }
            Some(b) => String::from_utf8_lossy(&b).into_owned(),
            None => String::new(),
        };
        let new = compute_write(rel, &old, content, old_string, new_string, replace_all)?;
        Ok(PlannedFileChange {
            path: self.display_path(rel),
            display_path: rel.to_string(),
            created,
            old,
            new,
        })
    }

    async fn write_file(
        &self,
        rel: &str,
        content: Option<&str>,
        old_string: Option<&str>,
        new_string: Option<&str>,
        replace_all: bool,
    ) -> Result<String, ToolError> {
        let plan = self
            .plan_write(rel, content, old_string, new_string, replace_all)
            .await?;
        self.write_bytes(&plan.display_path, plan.new.as_bytes())
            .await?;
        Ok(summary("Wrote", &plan.display_path, &plan.old, &plan.new))
    }

    async fn write_stream(
        &self,
        rel: &str,
        size: u64,
        src: &mut (dyn AsyncRead + Send + Unpin),
        overwrite: bool,
    ) -> Result<String, ToolError> {
        self.upload_stream(rel, size, src, overwrite).await?;
        Ok(clean(rel).to_string())
    }

    async fn plan_edit(
        &self,
        rel: &str,
        edits: &[TextEdit<'_>],
    ) -> Result<PlannedFileChange, ToolError> {
        self.ensure_writable()?;
        let rel = clean(rel);
        let bytes = self
            .fetch_for_write(rel)
            .await?
            .ok_or_else(|| ToolError::Failed(format!("{rel}: No such file or directory")))?;
        let (old, new) = compute_edit(rel, bytes, edits)?;
        Ok(PlannedFileChange {
            path: self.display_path(rel),
            display_path: rel.to_string(),
            created: false,
            old,
            new,
        })
    }

    async fn edit_file(&self, rel: &str, edits: &[TextEdit<'_>]) -> Result<String, ToolError> {
        let plan = self.plan_edit(rel, edits).await?;
        self.write_bytes(&plan.display_path, plan.new.as_bytes())
            .await?;
        Ok(summary("Edited", &plan.display_path, &plan.old, &plan.new))
    }

    async fn glob(
        &self,
        pattern: &str,
        path: Option<&str>,
        prefix: Option<&str>,
        cancel: CancellationToken,
    ) -> Result<Vec<String>, ToolError> {
        let call = self.call(RpcCall::Glob {
            root: self.root.clone(),
            path: clean(path.unwrap_or(".")).to_string(),
            pattern: pattern.to_string(),
            prefix: prefix.map(str::to_string),
        });
        // Dropping the call cancels it on the node.
        tokio::select! {
            r = call => r,
            () = cancel.cancelled() => Err(ToolError::Cancelled),
        }
    }

    async fn grep(
        &self,
        req: GrepRequest,
        prefix: Option<&str>,
        cancel: CancellationToken,
    ) -> Result<GrepResult, ToolError> {
        let call = self.call(RpcCall::Grep {
            root: self.root.clone(),
            path: clean(req.path.as_deref().unwrap_or(".")).to_string(),
            pattern: req.pattern,
            include: req.include,
            literal: req.literal,
            case_sensitive: req.case_sensitive,
            context_lines: req.context_lines,
            max_matches: req.max_matches,
            prefix: prefix.map(str::to_string),
        });
        let r: GrepOutput = tokio::select! {
            r = call => r?,
            () = cancel.cancelled() => return Err(ToolError::Cancelled),
        };
        Ok(GrepResult {
            output: r.output,
            matches: r.matches,
            more: r.more,
            partial: r.partial,
        })
    }

    async fn run_command(
        &self,
        command: &str,
        cwd_rel: Option<&str>,
        timeout: Duration,
        max_output_bytes: usize,
        _sandbox: Option<&PreparedSandbox>,
        ctx: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        self.node.require(Capability::Exec).map_err(node_error)?;
        let spec = ProcessSpec {
            root: self.root.clone(),
            cwd: clean(cwd_rel.unwrap_or(".")).to_string(),
            program: Program::Shell {
                command: command.to_string(),
            },
            env: Default::default(),
            stdin: false,
            pty: None,
        };
        let mut stream = self
            .node
            .open(StreamOpen::Process(spec))
            .await
            .map_err(node_error)?;
        let (out, err) = (stream.take_stdout(), stream.take_stderr());
        let (read_out, read_err) = spawn_readers(out, err, max_output_bytes, &ctx);
        let exit = tokio::select! {
            r = stream.wait() => Some(r.map_err(node_error)?),
            () = tokio::time::sleep(timeout) => None,
            () = ctx.cancel.cancelled() => return Err(ToolError::Cancelled),
        };
        let timed_out = exit.is_none();
        // Ends the process and with it the readers.
        drop(stream);
        let stdout = grab(read_out).await;
        let stderr = grab(read_err).await;
        Ok(command_output(
            Some(header(&self.node, &self.root)),
            exit.and_then(|e| e.exit_code),
            timed_out,
            timeout,
            stdout,
            stderr,
            None,
        ))
    }
}

/// First line of a command's result, telling the model where it ran.
pub(crate) fn header(node: &NodeHandle, root: &str) -> String {
    format!("remote: node {} ({root})", node.name())
}
