use std::sync::Arc;

use async_trait::async_trait;
use oort_agent::{ToolContext, ToolError, ToolOutput};
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio_util::sync::CancellationToken;

use super::*;
use crate::builtin::MAX_RAW_OUTPUT_BYTES;
use crate::builtin::workspace::{MAX_FILE_INDEX_BYTES, summary};
use crate::sandboxing::PreparedSandbox;
use crate::workspace_backend::{
    GrepRequest, GrepResult, PlannedFileChange, WorkspaceBackend, command_output, compute_edit,
    compute_write, format_read, format_search_in_file, glob_matcher, grab, spawn_readers,
};

// ----- the workspace backend -----------------------------------------------------------------

/// A workspace root on a remote host, confined to `root`.
#[derive(Debug, Clone)]
pub struct SshWorkspaceBackend {
    pub(super) target: Arc<SshTarget>,
    pub(super) root: String,
    read_only: bool,
}

impl SshWorkspaceBackend {
    pub fn new(target: Arc<SshTarget>, root: impl Into<String>, read_only: bool) -> Self {
        Self {
            target,
            root: root.into(),
            read_only,
        }
    }

    pub fn target(&self) -> &SshTarget {
        &self.target
    }

    /// The configured remote root path.
    pub fn root(&self) -> &str {
        &self.root
    }

    /// Returns a clone of this backend pointed at another remote directory on the same host,
    /// preserving the target and `read_only` flag (used for sibling Git worktrees).
    pub fn with_root(&self, root: impl Into<String>) -> Self {
        Self {
            target: Arc::clone(&self.target),
            root: root.into(),
            read_only: self.read_only,
        }
    }

    pub(super) fn ensure_writable(&self) -> Result<(), ToolError> {
        if self.read_only {
            return Err(ToolError::InvalidArguments(format!(
                "workspace root `{}` is read-only; writes are not permitted",
                self.root_display()
            )));
        }
        Ok(())
    }

    pub(super) fn check_rel(rel: &str) -> Result<String, ToolError> {
        let rel = rel.trim();
        let rel = rel.strip_prefix("./").unwrap_or(rel);
        let rel = if rel.is_empty() { "." } else { rel };
        if rel.contains('\0') || rel.contains('\n') {
            return Err(ToolError::InvalidArguments(format!("{rel}: invalid path")));
        }
        if rel.starts_with('/') || rel.split('/').any(|c| c == "..") {
            return Err(ToolError::InvalidArguments(format!(
                "{rel} is outside the workspace"
            )));
        }
        Ok(rel.to_string())
    }

    fn display_path(&self, rel: &str) -> PathBuf {
        PathBuf::from(format!("{}/{rel}", self.root.trim_end_matches('/')))
    }

    async fn script(
        &self,
        body: &str,
        args: &[&str],
        stdin: Option<&[u8]>,
    ) -> Result<Vec<u8>, ToolError> {
        let mut all = vec![self.root.as_str()];
        all.extend_from_slice(args);
        self.target.exec_ok(&script(body), &all, stdin).await
    }

    /// Size and first [`MAX_FILE_INDEX_BYTES`] of an existing regular file.
    async fn fetch(&self, rel: &str) -> Result<(u64, Vec<u8>), ToolError> {
        self.fetch_at_most(rel, MAX_FILE_INDEX_BYTES).await
    }

    /// The file's size and at most `max` of its bytes.
    async fn fetch_at_most(&self, rel: &str, max: u64) -> Result<(u64, Vec<u8>), ToolError> {
        let max = max.to_string();
        let raw = self.script(READ, &[rel, &max], None).await?;
        let nl = raw
            .iter()
            .position(|b| *b == b'\n')
            .ok_or_else(|| ToolError::Failed(format!("{rel}: unexpected remote output")))?;
        let size = String::from_utf8_lossy(&raw[..nl])
            .trim()
            .parse::<u64>()
            .unwrap_or(0);
        Ok((size, raw[nl + 1..].to_vec()))
    }

    /// Existing bytes of a file about to be written (`None` when it does not exist).
    async fn fetch_for_write(&self, rel: &str) -> Result<Option<Vec<u8>>, ToolError> {
        let max = MAX_FILE_INDEX_BYTES.to_string();
        let raw = self.script(READ_FOR_WRITE, &[rel, &max], None).await?;
        match raw.split_first() {
            Some((b'N', _)) => Ok(None),
            Some((b'E', rest)) => Ok(Some(rest.strip_prefix(b"\n").unwrap_or(rest).to_vec())),
            _ => Err(ToolError::Failed(format!(
                "{rel}: unexpected remote output"
            ))),
        }
    }

    async fn upload(&self, rel: &str, content: &str) -> Result<(), ToolError> {
        self.ensure_writable()?;
        self.script(WRITE, &[rel], Some(content.as_bytes()))
            .await
            .map(|_| ())
    }

    /// Files below `start` (relative to the root), sorted.
    pub async fn list_files(&self, start: &str, limit: usize) -> Result<Vec<String>, ToolError> {
        let start = Self::check_rel(start)?;
        let raw = self
            .script(FILES, &[&start, &limit.to_string()], None)
            .await?;
        let base = if start == "." {
            String::new()
        } else {
            format!("{}/", start.trim_end_matches('/'))
        };
        let mut files: Vec<String> = String::from_utf8_lossy(&raw)
            .lines()
            .filter(|l| !l.is_empty())
            .map(|l| format!("{base}{}", l.strip_prefix("./").unwrap_or(l)))
            .collect();
        files.sort();
        Ok(files)
    }

    /// Reads up to `max` bytes of a file for `@` mentions (`None` when unreadable).
    pub async fn read_bytes(&self, rel: &str) -> Result<(u64, Vec<u8>), ToolError> {
        let rel = Self::check_rel(rel)?;
        self.fetch(&rel).await
    }

    /// `git <args>` in the root (`None` when ssh or the root fails).
    pub async fn git(&self, args: &[&str]) -> Option<std::process::Output> {
        self.git_with_stdin(args, None).await
    }

    /// `git <args>` in the root with optional stdin payload (e.g. `git apply --cached`).
    pub async fn git_with_stdin(
        &self,
        args: &[&str],
        stdin: Option<&[u8]>,
    ) -> Option<std::process::Output> {
        let mut all = vec![self.root.as_str()];
        all.extend_from_slice(args);
        self.target
            .exec(GIT, &all, stdin, Duration::from_secs(20))
            .await
            .ok()
    }

    /// Writes raw bytes atomically to a file inside the remote root (#166).
    pub async fn write_bytes(&self, rel: &str, bytes: &[u8]) -> Result<(), ToolError> {
        self.ensure_writable()?;
        let rel = Self::check_rel(rel)?;
        self.script(WRITE, &[&rel], Some(bytes)).await.map(|_| ())
    }

    /// Lists direct children of `rel` as `(name, is_dir, size_bytes)` (#166).
    pub async fn list_dir_entries(
        &self,
        rel: &str,
        include_hidden: bool,
    ) -> Result<Vec<(String, bool, u64)>, ToolError> {
        let rel = Self::check_rel(rel)?;
        let inc = if include_hidden { "1" } else { "0" };
        let raw = self.script(LIST_TREE, &[&rel, inc], None).await?;
        let mut entries = Vec::new();
        for line in String::from_utf8_lossy(&raw).lines() {
            let mut parts = line.splitn(3, '\t');
            let (Some(kind), Some(size), Some(name)) = (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            if name.is_empty() {
                continue;
            }
            entries.push((
                name.to_string(),
                kind == "d",
                size.parse::<u64>().unwrap_or(0),
            ));
        }
        Ok(entries)
    }

    /// Creates a directory (and parents) inside the remote root (#166).
    pub async fn mkdir(&self, rel: &str) -> Result<(), ToolError> {
        self.ensure_writable()?;
        let rel = Self::check_rel(rel)?;
        self.script(MKDIR, &[&rel], None).await.map(|_| ())
    }

    /// Renames or moves a file/directory within the remote root (#166).
    pub async fn rename_entry(&self, from: &str, to: &str) -> Result<(), ToolError> {
        self.ensure_writable()?;
        let from = Self::check_rel(from)?;
        let to = Self::check_rel(to)?;
        self.script(RENAME, &[&from, &to], None).await.map(|_| ())
    }

    /// Deletes a file or directory inside the remote root (#166).
    pub async fn delete_entry(&self, rel: &str, recursive: bool) -> Result<(), ToolError> {
        self.ensure_writable()?;
        let rel = Self::check_rel(rel)?;
        let rec = if recursive { "1" } else { "0" };
        self.script(DELETE, &[&rel, rec], None).await.map(|_| ())
    }
}

/// One `rg --json` line as `name:line: text` (matches) or `name-line- text` (context).
pub(super) fn rg_json_line(line: &str, prefix: Option<&str>) -> Option<(bool, String)> {
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    let kind = v.get("type")?.as_str()?;
    let is_match = match kind {
        "match" => true,
        "context" => false,
        _ => return None,
    };
    let data = v.get("data")?;
    let path = data.get("path")?.get("text")?.as_str()?;
    let path = path.strip_prefix("./").unwrap_or(path);
    let line_no = data.get("line_number")?.as_u64()?;
    let text = data
        .get("lines")
        .and_then(|l| l.get("text"))
        .and_then(|t| t.as_str())
        .unwrap_or("")
        .trim_end_matches(['\n', '\r']);
    let name = match prefix.filter(|p| !p.is_empty()) {
        Some(p) => format!("{p}/{path}"),
        None => path.to_string(),
    };
    let sep = if is_match { ':' } else { '-' };
    Some((is_match, format!("{name}{sep}{line_no}{sep} {text}\n")))
}

/// One `grep -rnH` line (`path:12:text` / `path-12-text`) in the same format.
pub(super) fn grep_line(line: &str, prefix: Option<&str>) -> Option<(bool, String)> {
    if line == "--" {
        return None;
    }
    let line = line.strip_prefix("./").unwrap_or(line);
    // Find `<sep><digits><sep>` after the path.
    let bytes = line.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if b != b':' && b != b'-' {
            continue;
        }
        let rest = &line[i + 1..];
        let digits = rest.chars().take_while(char::is_ascii_digit).count();
        if digits == 0 || rest.as_bytes().get(digits) != Some(&b) {
            continue;
        }
        let path = &line[..i];
        let num = &rest[..digits];
        let text = &rest[digits + 1..];
        let name = match prefix.filter(|p| !p.is_empty()) {
            Some(p) => format!("{p}/{path}"),
            None => path.to_string(),
        };
        let sep = b as char;
        return Some((b == b':', format!("{name}{sep}{num}{sep} {text}\n")));
    }
    None
}

#[async_trait]
impl WorkspaceBackend for SshWorkspaceBackend {
    fn root_display(&self) -> String {
        format!("ssh://{}{}", self.target.name, self.root)
    }

    fn local_path(&self) -> Option<&std::path::Path> {
        None
    }

    fn is_remote(&self) -> bool {
        true
    }

    fn remote_host(&self) -> Option<String> {
        Some(self.target.name.clone())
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
        let rel = Self::check_rel(rel)?;
        let (size, buf) = self.fetch(&rel).await?;
        format_read(&rel, &buf, size, offset, limit, max_bytes)
    }

    async fn read_bytes(&self, rel: &str, max_bytes: u64) -> Result<(u64, Vec<u8>), ToolError> {
        let rel = Self::check_rel(rel)?;
        self.fetch_at_most(&rel, max_bytes).await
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
        let rel = Self::check_rel(rel)?;
        let (_, buf) = self.fetch(&rel).await?;
        format_search_in_file(&rel, &buf, pattern, context_lines, max_matches)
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
        let rel = Self::check_rel(rel)?;
        let existing = self.fetch_for_write(&rel).await?;
        let created = existing.is_none();
        let old = match existing {
            Some(b) if b.iter().take(8192).any(|x| *x == 0) => {
                return Err(ToolError::Failed(format!("{rel} is a binary file")));
            }
            Some(b) => String::from_utf8_lossy(&b).into_owned(),
            None => String::new(),
        };
        let new = compute_write(&rel, &old, content, old_string, new_string, replace_all)?;
        Ok(PlannedFileChange {
            path: self.display_path(&rel),
            display_path: rel,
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
        self.upload(&plan.display_path, &plan.new).await?;
        Ok(summary("Wrote", &plan.display_path, &plan.old, &plan.new))
    }

    async fn write_stream(
        &self,
        rel: &str,
        size: u64,
        src: &mut (dyn AsyncRead + Send + Unpin),
        overwrite: bool,
    ) -> Result<String, ToolError> {
        let shown = Self::check_rel(rel)?;
        self.upload_stream(rel, size, src, overwrite).await?;
        Ok(shown)
    }

    async fn plan_edit(
        &self,
        rel: &str,
        old_text: &str,
        new_text: &str,
        replace_all: bool,
    ) -> Result<PlannedFileChange, ToolError> {
        self.ensure_writable()?;
        let rel = Self::check_rel(rel)?;
        let bytes = self
            .fetch_for_write(&rel)
            .await?
            .ok_or_else(|| ToolError::Failed(format!("{rel}: No such file or directory")))?;
        let (old, new) = compute_edit(&rel, bytes, old_text, new_text, replace_all)?;
        Ok(PlannedFileChange {
            path: self.display_path(&rel),
            display_path: rel,
            created: false,
            old,
            new,
        })
    }

    async fn edit_file(
        &self,
        rel: &str,
        old_text: &str,
        new_text: &str,
        replace_all: bool,
    ) -> Result<String, ToolError> {
        let plan = self.plan_edit(rel, old_text, new_text, replace_all).await?;
        self.upload(&plan.display_path, &plan.new).await?;
        Ok(summary("Edited", &plan.display_path, &plan.old, &plan.new))
    }

    async fn glob(
        &self,
        pattern: &str,
        path: Option<&str>,
        prefix: Option<&str>,
        cancel: CancellationToken,
    ) -> Result<Vec<String>, ToolError> {
        let matcher = glob_matcher(pattern)?;
        let start = Self::check_rel(path.unwrap_or("."))?;
        let files = tokio::select! {
            f = self.list_files(&start, MAX_LISTED_FILES) => f?,
            _ = cancel.cancelled() => return Err(ToolError::Cancelled),
        };
        let base = if start == "." {
            String::new()
        } else {
            format!("{}/", start.trim_end_matches('/'))
        };
        let prefix = prefix.filter(|p| !p.is_empty());
        Ok(files
            .into_iter()
            .filter(|f| {
                f.strip_prefix(&base)
                    .is_some_and(|r| matcher.is_match(std::path::Path::new(r)))
            })
            .map(|f| match prefix {
                Some(p) => format!("{p}/{f}"),
                None => f,
            })
            .collect())
    }

    async fn grep(
        &self,
        req: GrepRequest,
        prefix: Option<&str>,
        cancel: CancellationToken,
    ) -> Result<GrepResult, ToolError> {
        if !req.literal {
            regex::Regex::new(&req.pattern).map_err(|e| {
                ToolError::InvalidArguments(format!("invalid regex `{}`: {e}", req.pattern))
            })?;
        }
        let start = Self::check_rel(req.path.as_deref().unwrap_or("."))?;
        let ctx = req.context_lines.to_string();
        let mut rg: Vec<&str> = vec![
            "--json",
            "--hidden",
            "--no-messages",
            "--glob",
            "!.git",
            "-C",
            &ctx,
        ];
        rg.push(if req.case_sensitive { "-s" } else { "-i" });
        if req.literal {
            rg.push("-F");
        }
        if let Some(inc) = req.include.as_deref() {
            rg.push("--glob");
            rg.push(inc);
        }
        rg.extend(["-e", &req.pattern, "--", &start]);
        let mut grep: Vec<&str> = vec!["-rnHI", "--exclude-dir=.git", "-C", &ctx];
        if !req.case_sensitive {
            grep.push("-i");
        }
        grep.push(if req.literal { "-F" } else { "-E" });
        let include_arg;
        if let Some(inc) = req.include.as_deref().filter(|i| !i.contains('/')) {
            include_arg = format!("--include={inc}");
            grep.push(&include_arg);
        }
        grep.extend(["-e", &req.pattern, "--", &start]);

        let mut result = self
            .stream_grep("rg", &rg, rg_json_line, &req, prefix, &cancel)
            .await;
        if let Err(ToolError::Failed(m)) = &result
            && m == "rg-missing"
        {
            result = self
                .stream_grep("grep", &grep, grep_line, &req, prefix, &cancel)
                .await;
        }
        result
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
        let cwd = Self::check_rel(cwd_rel.unwrap_or("."))?;
        let token = uuid::Uuid::now_v7().simple().to_string();
        let remote = remote_sh(&script(RUN), &[&self.root, &cwd, &token, command]);
        let mut child = self
            .target
            .command(&remote)
            .spawn()
            .map_err(|e| ToolError::Failed(format!("ssh: {e} (is OpenSSH installed?)")))?;
        let out = child.stdout.take().expect("piped");
        let err = child.stderr.take().expect("piped");
        let (read_out, read_err) = spawn_readers(out, err, max_output_bytes, &ctx);
        let kill_remote = || async {
            let _ = self
                .target
                .exec(KILL, &[&token], None, Duration::from_secs(15))
                .await;
        };
        let (status, timed_out) = tokio::select! {
            s = child.wait() => (s.ok(), false),
            _ = tokio::time::sleep(timeout) => {
                kill_remote().await;
                let _ = child.kill().await;
                (None, true)
            }
            _ = ctx.cancel.cancelled() => {
                kill_remote().await;
                let _ = child.kill().await;
                let _ = child.wait().await;
                return Err(ToolError::Cancelled);
            }
        };
        let stdout = grab(read_out).await;
        let stderr = grab(read_err).await;
        let exit_code = status.and_then(|s| s.code());
        if exit_code == Some(255) {
            let diag = SshDiagnosis::from_stderr(&stderr);
            return Err(ToolError::Failed(format!(
                "ssh {}: {}",
                self.target.name, diag.message
            )));
        }
        if exit_code == Some(DIE)
            && let Some(msg) = stderr.lines().rev().find_map(|l| l.strip_prefix("oort: "))
        {
            return Err(ToolError::InvalidArguments(msg.to_string()));
        }
        Ok(command_output(
            Some(format!("remote: ssh {} ({})", self.target.name, self.root)),
            exit_code,
            timed_out,
            timeout,
            stdout,
            stderr,
            None,
        ))
    }
}

/// Turns one output line (and the search prefix) into `(is_match, rendered line)`.
pub(super) type GrepLineParser = fn(&str, Option<&str>) -> Option<(bool, String)>;

impl SshWorkspaceBackend {
    /// Streams `rg --json` / `grep` output and stops (dropping ssh) at `max_matches`.
    async fn stream_grep(
        &self,
        tool: &str,
        args: &[&str],
        parse: GrepLineParser,
        req: &GrepRequest,
        prefix: Option<&str>,
        cancel: &CancellationToken,
    ) -> Result<GrepResult, ToolError> {
        let start = Self::check_rel(req.path.as_deref().unwrap_or("."))?;
        let mut all: Vec<&str> = vec![self.root.as_str(), &start, tool];
        all.extend_from_slice(args);
        let mut child = self
            .target
            .command(&remote_sh(&script(GREP), &all))
            .spawn()
            .map_err(|e| ToolError::Failed(format!("ssh: {e}")))?;
        let stdout = child.stdout.take().expect("piped");
        let mut stderr = child.stderr.take().expect("piped");
        let err_task = tokio::spawn(async move {
            let mut s = String::new();
            let _ = tokio::io::AsyncReadExt::read_to_string(&mut stderr, &mut s).await;
            s
        });
        let mut lines = BufReader::new(stdout).lines();
        let mut res = GrepResult::default();
        let mut last_ctx_gap = false;
        let read = async {
            while let Some(line) = lines.next_line().await.transpose() {
                let Ok(line) = line else { break };
                if tool == "grep" && line == "--" {
                    last_ctx_gap = true;
                    continue;
                }
                let Some((is_match, text)) = parse(&line, prefix) else {
                    continue;
                };
                if is_match {
                    if res.matches >= req.max_matches {
                        res.more = true;
                        break;
                    }
                    res.matches += 1;
                }
                if last_ctx_gap && req.context_lines > 0 && !res.output.is_empty() {
                    res.output.push_str("--\n");
                }
                last_ctx_gap = false;
                if res.output.len() + text.len() > MAX_RAW_OUTPUT_BYTES {
                    res.more = true;
                    break;
                }
                res.output.push_str(&text);
            }
        };
        let timed_out = tokio::select! {
            _ = read => false,
            _ = cancel.cancelled() => {
                let _ = child.kill().await;
                return Err(ToolError::Cancelled);
            }
            _ = tokio::time::sleep(Duration::from_secs(120)) => true,
        };
        if timed_out {
            res.more = true;
        }
        if res.more {
            let _ = child.kill().await;
            return Ok(res);
        }
        let status = child.wait().await.ok();
        let code = status.and_then(|s| s.code());
        let err = err_task.await.unwrap_or_default();
        match code {
            Some(0) | Some(1) => Ok(res),
            Some(98) => Err(ToolError::Failed("rg-missing".into())),
            Some(255) => Err(ToolError::Failed(format!(
                "ssh {}: {}",
                self.target.name,
                SshDiagnosis::from_stderr(&err).message
            ))),
            Some(DIE) => Err(ToolError::InvalidArguments(
                err.lines()
                    .rev()
                    .find_map(|l| l.strip_prefix("oort: "))
                    .unwrap_or("remote search failed")
                    .to_string(),
            )),
            // rg/grep exit 2 = partial errors (unreadable files): keep what was found.
            _ if !res.output.is_empty() => Ok(res),
            _ => {
                let msg: String = err.trim().chars().take(2000).collect();
                Err(ToolError::Failed(if msg.is_empty() {
                    "remote search failed".into()
                } else {
                    msg
                }))
            }
        }
    }
}
