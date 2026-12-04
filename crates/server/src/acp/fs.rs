//! Client-side filesystem for ACP agents (#126): `fs/read_text_file` and
//! `fs/write_text_file`, confined to the session's local workspace. Reads are answered at once;
//! writes follow the approval policy (the runner shows a diff card when it asks).

use oort_acp::client::{FsReadRequestHandle, FsWriteRequestHandle};
use oort_acp::protocol::{ReadTextFileResponse, WriteTextFileRequest, WriteTextFileResponse};
use serde_json::{Value, json};

use super::runner::Runner;

/// Largest file the agent may read or write through `fs/*`.
const MAX_FS_BYTES: u64 = 10 * 1024 * 1024;

impl Runner {
    /// The directory `fs/*` requests are confined to: the session's worktree or workspace on
    /// this machine.
    pub(super) fn fs_root(&self) -> Result<std::path::PathBuf, String> {
        if self.lineage.workspace_ssh_host_id.is_some() && self.lineage.worktree.is_none() {
            return Err("fs/* is not available for SSH workspaces".into());
        }
        let root = self
            .lineage
            .worktree
            .as_ref()
            .map(|w| std::path::PathBuf::from(&w.path))
            .or_else(|| {
                self.lineage
                    .workspace_root
                    .as_ref()
                    .map(std::path::PathBuf::from)
            })
            .ok_or_else(|| "this session has no workspace folder for fs/*".to_string())?;
        root.canonicalize()
            .map_err(|e| format!("workspace {}: {e}", root.display()))
    }

    /// `path` resolved inside [`Self::fs_root`]. A file that does not exist yet resolves through
    /// its nearest existing ancestor, so a write cannot escape through `..` or a symlink.
    pub(super) fn fs_path(&self, path: &std::path::Path) -> Result<std::path::PathBuf, String> {
        resolve_inside(&self.fs_root()?, path)
    }

    pub(super) fn handle_fs_read(&self, req: FsReadRequestHandle) {
        let path = match self.fs_path(&req.request.path) {
            Ok(p) => p,
            Err(e) => return req.fail(e),
        };
        let (line, limit) = (req.request.line, req.request.limit);
        tokio::spawn(async move {
            match read_text(&path, line, limit).await {
                Ok(content) => req.respond(ReadTextFileResponse::new(content)),
                Err(e) => req.fail(e),
            }
        });
    }

    /// Writes what an `fs/write_text_file` asked for; returns the bytes written.
    pub(super) async fn fs_write(&self, w: &WriteTextFileRequest) -> Result<usize, String> {
        if w.content.len() as u64 > MAX_FS_BYTES {
            return Err(format!(
                "content is larger than {} MiB",
                MAX_FS_BYTES / 1024 / 1024
            ));
        }
        let path = self.fs_path(&w.path)?;
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        tokio::fs::write(&path, &w.content)
            .await
            .map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(w.content.len())
    }

    /// Writes now (the policy allows it) and answers the agent.
    pub(super) async fn fs_write_now(&self, w: FsWriteRequestHandle) {
        match self.fs_write(&w.request).await {
            Ok(_) => w.respond(WriteTextFileResponse::new()),
            Err(e) => w.fail(e),
        }
    }

    /// The approval card of an `fs/write_text_file`: the change as a diff.
    pub(super) async fn fs_write_preview(&self, w: &WriteTextFileRequest) -> Value {
        let shown = w.path.display().to_string();
        let old = match self.fs_path(&w.path) {
            Ok(p) => tokio::fs::read_to_string(&p).await.ok(),
            Err(_) => None,
        };
        json!({
            "kind": "diff",
            "path": shown,
            "created": old.is_none(),
            "diff": oort_tools::builtin::workspace::unified_diff(
                &shown,
                old.as_deref().unwrap_or(""),
                &w.content,
            ),
            "title": "fs/write_text_file",
            "acp_kind": "edit",
            "acp_options": [
                {"optionId": "allow_once", "name": "Allow write", "kind": "allow_once"},
                {"optionId": "reject_once", "name": "Deny", "kind": "reject_once"}
            ],
            "locations": [{ "path": shown }],
            "fs_scope": self.fs_root().ok().map(|r| r.display().to_string()),
        })
    }
}

/// `path` (absolute, or relative to `root`) inside the canonical `root`. Missing components are
/// allowed below the nearest existing ancestor, which must itself be inside `root`.
fn resolve_inside(
    root: &std::path::Path,
    path: &std::path::Path,
) -> Result<std::path::PathBuf, String> {
    use std::path::Component;
    let candidate = if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    };
    let invalid = || format!("{} is not a valid path", candidate.display());
    let mut existing = candidate.as_path();
    let mut rest: Vec<std::ffi::OsString> = Vec::new();
    let base = loop {
        match existing.canonicalize() {
            Ok(c) => break c,
            Err(_) => {
                let name = existing.file_name().ok_or_else(invalid)?;
                rest.push(name.to_os_string());
                existing = existing.parent().ok_or_else(invalid)?;
            }
        }
    };
    let mut out = base;
    for part in rest.iter().rev() {
        let p = std::path::Path::new(part);
        if p.components().any(|c| !matches!(c, Component::Normal(_))) {
            return Err(invalid());
        }
        out.push(part);
    }
    if !out.starts_with(root) {
        return Err(format!(
            "{} is outside the workspace {}",
            candidate.display(),
            root.display()
        ));
    }
    Ok(out)
}

/// A text file's content from 1-based `line`, at most `limit` lines.
async fn read_text(
    path: &std::path::Path,
    line: Option<u32>,
    limit: Option<u32>,
) -> Result<String, String> {
    let meta = tokio::fs::metadata(path)
        .await
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("{} is not a file", path.display()));
    }
    if meta.len() > MAX_FS_BYTES {
        return Err(format!(
            "{} is larger than {} MiB",
            path.display(),
            MAX_FS_BYTES / 1024 / 1024
        ));
    }
    let bytes = tokio::fs::read(path)
        .await
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let text =
        String::from_utf8(bytes).map_err(|_| format!("{} is not a text file", path.display()))?;
    if line.is_none() && limit.is_none() {
        return Ok(text);
    }
    let skip = line.map_or(0, |l| l.saturating_sub(1) as usize);
    let take = limit.map_or(usize::MAX, |l| l as usize);
    Ok(text.split_inclusive('\n').skip(skip).take(take).collect())
}
