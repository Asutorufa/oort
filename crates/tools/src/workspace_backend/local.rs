use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use oort_agent::{ToolContext, ToolError, ToolOutput};
use oort_workspace_fs::{self as fs, display_rel, kill_group};
use tokio::io::AsyncReadExt;
use tokio_util::sync::CancellationToken;

use super::*;
use crate::builtin::workspace::{
    MAX_FILE_INDEX_BYTES, replace_exact, resolve_existing, resolve_for_write, summary,
};
use crate::sandboxing::{self, PreparedSandbox};

// ----- LocalWorkspaceBackend -----------------------------------------------------------------

/// Local filesystem implementation of [`WorkspaceBackend`].
#[derive(Debug, Clone)]
pub struct LocalWorkspaceBackend {
    root: PathBuf,
    read_only: bool,
}

impl LocalWorkspaceBackend {
    /// `root` is kept with symlinks resolved, the form every path it checks is compared in.
    pub fn new(root: PathBuf, read_only: bool) -> Self {
        let root = root.canonicalize().unwrap_or(root);
        Self { root, read_only }
    }

    fn ensure_writable(&self) -> Result<(), ToolError> {
        if self.read_only {
            return Err(ToolError::InvalidArguments(format!(
                "workspace root `{}` is read-only; writes are not permitted",
                self.root.display()
            )));
        }
        Ok(())
    }
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, fs::FsError> + Send + 'static,
) -> Result<T, ToolError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| ToolError::Failed(e.to_string()))?
        .map_err(fs_error)
}

pub(crate) struct Capture {
    head: Vec<u8>,
    tail: VecDeque<u8>,
    half: usize,
    dropped: usize,
}

impl Capture {
    fn new(limit: usize) -> Self {
        Self {
            head: Vec::new(),
            tail: VecDeque::new(),
            half: limit / 2,
            dropped: 0,
        }
    }

    fn push(&mut self, bytes: &[u8]) {
        let (first, rest) = bytes.split_at(bytes.len().min(self.half - self.head.len()));
        self.head.extend_from_slice(first);
        self.tail.extend(rest);
        let excess = self.tail.len().saturating_sub(self.half);
        self.tail.drain(..excess);
        self.dropped += excess;
    }

    fn into_text(mut self) -> String {
        if self.dropped > 0 {
            self.head.extend_from_slice(
                format!(
                    "\n[{} bytes dropped: output exceeded the memory limit]\n",
                    self.dropped
                )
                .as_bytes(),
            );
        }
        self.head.extend(self.tail);
        String::from_utf8_lossy(&self.head).into_owned()
    }
}

#[async_trait]
impl WorkspaceBackend for LocalWorkspaceBackend {
    fn root_display(&self) -> String {
        self.root.display().to_string()
    }

    fn local_path(&self) -> Option<&Path> {
        Some(&self.root)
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
        let path = resolve_existing(&self.root, rel)?;
        let mut f = tokio::fs::File::open(&path)
            .await
            .map_err(|e| ToolError::Failed(format!("{rel}: {e}")))?;
        let size = f.metadata().await.map(|m| m.len()).unwrap_or(0);
        let mut buf = Vec::new();
        (&mut f)
            .take(MAX_FILE_INDEX_BYTES)
            .read_to_end(&mut buf)
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;
        format_read(rel, &buf, size, offset, limit, max_bytes)
    }

    async fn read_bytes(&self, rel: &str, max_bytes: u64) -> Result<(u64, Vec<u8>), ToolError> {
        let path = resolve_existing(&self.root, rel)?;
        let mut f = tokio::fs::File::open(&path)
            .await
            .map_err(|e| ToolError::Failed(format!("{rel}: {e}")))?;
        let size = f.metadata().await.map(|m| m.len()).unwrap_or(0);
        let mut buf = Vec::new();
        (&mut f)
            .take(max_bytes)
            .read_to_end(&mut buf)
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;
        Ok((size, buf))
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
        let path = resolve_existing(&self.root, rel)?;
        let mut f = tokio::fs::File::open(&path)
            .await
            .map_err(|e| ToolError::Failed(format!("{rel}: {e}")))?;
        let mut buf = Vec::new();
        (&mut f)
            .take(MAX_FILE_INDEX_BYTES)
            .read_to_end(&mut buf)
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;
        format_search_in_file(rel, &buf, pattern, context_lines, max_matches)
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
        let path = resolve_for_write(&self.root, rel)?;
        let created = !path.exists();
        let old = match tokio::fs::read(&path).await {
            Ok(b) if b.iter().take(8192).any(|x| *x == 0) => {
                return Err(ToolError::Failed(format!("{rel} is a binary file")));
            }
            Ok(b) => String::from_utf8_lossy(&b).into_owned(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(ToolError::Failed(format!("{rel}: {e}"))),
        };
        let new = compute_write(rel, &old, content, old_string, new_string, replace_all)?;
        Ok(PlannedFileChange {
            path,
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
        if let Some(parent) = plan.path.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| ToolError::Failed(e.to_string()))?;
        }
        let norm_rel = plan
            .path
            .strip_prefix(&self.root)
            .unwrap_or(&plan.path)
            .to_string_lossy()
            .to_string();
        let path = resolve_for_write(&self.root, &norm_rel)?;
        tokio::fs::write(&path, &plan.new)
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;
        Ok(summary("Wrote", &norm_rel, &plan.old, &plan.new))
    }

    async fn write_stream(
        &self,
        rel: &str,
        size: u64,
        src: &mut (dyn AsyncRead + Send + Unpin),
        overwrite: bool,
    ) -> Result<String, ToolError> {
        self.ensure_writable()?;
        let path = resolve_for_write(&self.root, rel)?;
        write_local_atomic(&path, size, src, overwrite)
            .await
            .map_err(|e| match e.kind() {
                std::io::ErrorKind::AlreadyExists => already_exists(rel),
                _ => ToolError::Failed(format!("{rel}: {e}")),
            })?;
        Ok(display_rel(&self.root, &path, None))
    }

    async fn plan_edit(
        &self,
        rel: &str,
        edits: &[TextEdit<'_>],
    ) -> Result<PlannedFileChange, ToolError> {
        self.ensure_writable()?;
        let path = resolve_for_write(&self.root, rel)?;
        let failed = |m: String| ToolError::Failed(format!("{rel}: {m}"));
        let meta = tokio::fs::metadata(&path)
            .await
            .map_err(|e| failed(e.to_string()))?;
        if !meta.is_file() {
            return Err(failed("not a regular file".into()));
        }
        let bytes = tokio::fs::read(&path)
            .await
            .map_err(|e| failed(e.to_string()))?;
        let (old, new) = compute_edit(rel, bytes, edits)?;
        Ok(PlannedFileChange {
            path,
            display_path: rel.to_string(),
            created: false,
            old,
            new,
        })
    }

    async fn edit_file(&self, rel: &str, edits: &[TextEdit<'_>]) -> Result<String, ToolError> {
        let plan = self.plan_edit(rel, edits).await?;
        tokio::fs::write(&plan.path, &plan.new)
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;
        let norm_rel = plan
            .path
            .strip_prefix(&self.root)
            .unwrap_or(&plan.path)
            .to_string_lossy();
        Ok(summary("Edited", &norm_rel, &plan.old, &plan.new))
    }

    async fn glob(
        &self,
        pattern: &str,
        path: Option<&str>,
        prefix: Option<&str>,
        cancel: CancellationToken,
    ) -> Result<Vec<String>, ToolError> {
        let root = self.root.clone();
        let pattern = pattern.to_string();
        let (path, prefix) = (path.map(str::to_string), prefix.map(str::to_string));
        blocking(move || fs::glob(&root, &pattern, path.as_deref(), prefix.as_deref(), &cancel))
            .await
    }

    async fn grep(
        &self,
        req: GrepRequest,
        prefix: Option<&str>,
        cancel: CancellationToken,
    ) -> Result<GrepResult, ToolError> {
        let root = self.root.clone();
        let prefix = prefix.map(str::to_string);
        blocking(move || fs::grep(&root, &req, prefix.as_deref(), &cancel)).await
    }

    async fn run_command(
        &self,
        command: &str,
        cwd_rel: Option<&str>,
        timeout: Duration,
        max_output_bytes: usize,
        sandbox: Option<&PreparedSandbox>,
        ctx: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let dir = match cwd_rel.filter(|s| !s.trim().is_empty()) {
            Some(rel) => {
                let d = resolve_existing(&self.root, rel)?;
                if !d.is_dir() {
                    return Err(ToolError::InvalidArguments(format!(
                        "cwd `{rel}` is not a directory"
                    )));
                }
                d
            }
            None => self.root.clone(),
        };
        // `wrapped` keeps temp profiles alive until the child has exited.
        let (mut cmd, wrapped) = sandboxing::shell_command(command, &dir, sandbox)?;
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = cmd
            .spawn()
            .map_err(|e| ToolError::Failed(format!("spawn: {e}")))?;
        let pid = child.id();
        let out = child.stdout.take().expect("piped");
        let err = child.stderr.take().expect("piped");
        let (read_out, read_err) = spawn_readers(out, err, max_output_bytes, &ctx);
        let (status, timed_out) = tokio::select! {
            s = child.wait() => (s.ok(), false),
            _ = tokio::time::sleep(timeout) => {
                kill_group(pid);
                let _ = child.kill().await;
                wrapped.spawn_cleanup();
                (None, true)
            }
            _ = ctx.cancel.cancelled() => {
                kill_group(pid);
                let _ = child.kill().await;
                let _ = child.wait().await;
                wrapped.spawn_cleanup();
                return Err(ToolError::Cancelled);
            }
        };
        drop(wrapped);
        if timed_out {
            let _ = child.wait().await;
        }
        let stdout = grab(read_out).await;
        let stderr = grab(read_err).await;
        let exit_code = status.and_then(|s| s.code());
        let failed = timed_out || exit_code != Some(0);
        let hint = if failed && !timed_out {
            sandboxing::block_hint(sandbox, &format!("{stdout}\n{stderr}")).map(|(_, h)| h)
        } else {
            None
        };
        Ok(command_output(
            sandboxing::header(sandbox),
            exit_code,
            timed_out,
            timeout,
            stdout,
            stderr,
            hint,
        ))
    }
}

// ----- shared pure helpers (local and SSH backends) ------------------------------------------

/// Formats `read_file` output from the first [`MAX_FILE_INDEX_BYTES`] of a file of `size` bytes.
pub(crate) fn format_read(
    rel: &str,
    buf: &[u8],
    size: u64,
    offset: usize,
    limit: usize,
    max_bytes: usize,
) -> Result<String, ToolError> {
    if buf.iter().take(8192).any(|b| *b == 0) {
        return Err(ToolError::Failed(format!("{rel} looks like a binary file")));
    }
    let text = String::from_utf8_lossy(buf);
    let lines: Vec<&str> = text.lines().collect();
    let total_lines = lines.len();
    let mut out = String::new();
    let mut shown_end = offset.saturating_sub(1);
    for (i, l) in lines
        .iter()
        .enumerate()
        .skip(offset.saturating_sub(1))
        .take(limit)
    {
        let formatted = format!("{:>4} | {l}\n", i + 1);
        if !out.is_empty() && out.len() + formatted.len() > max_bytes {
            break;
        }
        out.push_str(&formatted);
        shown_end = i + 1;
    }
    if shown_end < total_lines || size > MAX_FILE_INDEX_BYTES {
        let next_offset = shown_end + 1;
        let total_note = if size > MAX_FILE_INDEX_BYTES {
            format!(
                "{total_lines}+ (first {} MiB indexed)",
                MAX_FILE_INDEX_BYTES / (1024 * 1024)
            )
        } else {
            total_lines.to_string()
        };
        out.push_str(&format!(
            "[Showing lines {offset}-{shown_end} of {total_note} lines. \
             To continue reading, call read_file(path=\"{rel}\", offset={next_offset}, limit={limit}); \
             to locate specific content directly, use search_in_file.]\n"
        ));
    }
    Ok(out)
}

/// Formats `search_in_file` output for a file's (indexed) bytes.
pub(crate) fn format_search_in_file(
    rel: &str,
    buf: &[u8],
    pattern: &str,
    context_lines: usize,
    max_matches: usize,
) -> Result<String, ToolError> {
    let re = regex::Regex::new(pattern)
        .map_err(|e| ToolError::InvalidArguments(format!("invalid regex `{pattern}`: {e}")))?;
    if buf.iter().take(8192).any(|b| *b == 0) {
        return Err(ToolError::Failed(format!("{rel} looks like a binary file")));
    }
    let text = String::from_utf8_lossy(buf);
    let lines: Vec<&str> = text.lines().collect();

    let mut matches = Vec::new();
    let mut total_matches = 0usize;
    for (idx, line) in lines.iter().enumerate() {
        if re.is_match(line) {
            total_matches += 1;
            if matches.len() < max_matches {
                matches.push(idx);
            }
        }
    }
    if matches.is_empty() {
        return Ok(format!(
            "[No matches for `{pattern}` in {rel} ({} lines)]",
            lines.len()
        ));
    }

    let mut out = format!(
        "[Found {total_matches} match(es) in {rel} (showing {})]\n",
        matches.len()
    );
    let mut last_printed: Option<usize> = None;
    for &m in &matches {
        let start = m.saturating_sub(context_lines);
        let end = (m + context_lines + 1).min(lines.len());
        if let Some(prev) = last_printed
            && start > prev + 1
        {
            out.push_str("  ...\n");
        }
        for (i, line) in lines.iter().enumerate().take(end).skip(start) {
            if last_printed.is_some_and(|p| i <= p) {
                continue;
            }
            let marker = if i == m { '>' } else { ' ' };
            out.push_str(&format!("{marker}{:>4} | {line}\n", i + 1));
            last_printed = Some(i);
        }
    }
    if total_matches > matches.len() {
        out.push_str(&format!(
            "[... {} more match(es) omitted; increase max_matches or narrow pattern]\n",
            total_matches - matches.len()
        ));
    }
    Ok(out)
}

/// The new content of a `write_file` call (full `content` or one exact replacement).
pub(crate) fn compute_write(
    rel: &str,
    old: &str,
    content: Option<&str>,
    old_string: Option<&str>,
    new_string: Option<&str>,
    replace_all: bool,
) -> Result<String, ToolError> {
    match (content, old_string) {
        (Some(c), None) => Ok(c.to_string()),
        (None, Some(from)) => {
            let to = new_string.ok_or_else(|| {
                ToolError::InvalidArguments("missing string argument `new_string`".into())
            })?;
            replace_exact(old, from, to, replace_all, rel, "old_string")
        }
        _ => Err(ToolError::InvalidArguments(
            "pass either `content` or `old_string` + `new_string`".into(),
        )),
    }
}

type CaptureHandle = tokio::task::JoinHandle<Capture>;

/// Spawns the stdout/stderr readers of a command: live output is streamed (up to 128 KiB in
/// total) and a head+tail capture of at most `max_output_bytes` is kept.
pub(crate) fn spawn_readers<O, E>(
    out: O,
    err: E,
    max_output_bytes: usize,
    ctx: &ToolContext,
) -> (CaptureHandle, CaptureHandle)
where
    O: tokio::io::AsyncRead + Unpin + Send + 'static,
    E: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    let streamed = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let truncated = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let limit = max_output_bytes.saturating_sub(FRAME_BYTES) / 2;
    (
        pipe_reader(
            out,
            "stdout",
            ctx.clone(),
            streamed.clone(),
            truncated.clone(),
            limit,
        ),
        pipe_reader(err, "stderr", ctx.clone(), streamed, truncated, limit),
    )
}

fn pipe_reader<R: tokio::io::AsyncRead + Unpin + Send + 'static>(
    mut reader: R,
    name: &'static str,
    ctx: ToolContext,
    streamed: Arc<std::sync::atomic::AtomicUsize>,
    truncated: Arc<std::sync::atomic::AtomicBool>,
    limit: usize,
) -> CaptureHandle {
    const MAX_LIVE_STREAM_BYTES: usize = 128 * 1024;
    tokio::spawn(async move {
        let mut b = Capture::new(limit);
        let mut buf = [0u8; 4096];
        while let Ok(n) = reader.read(&mut buf).await {
            if n == 0 {
                break;
            }
            b.push(&buf[..n]);
            let prev = streamed.fetch_add(n, std::sync::atomic::Ordering::Relaxed);
            if prev < MAX_LIVE_STREAM_BYTES {
                let keep = (MAX_LIVE_STREAM_BYTES - prev).min(n);
                ctx.emit_output(name, &String::from_utf8_lossy(&buf[..keep]));
            } else if !truncated.swap(true, std::sync::atomic::Ordering::Relaxed) {
                ctx.emit_output(name, "\n…[live output truncated]…\n");
            }
        }
        b
    })
}

/// The captured text of a reader (empty when it does not finish within 2 s).
pub(crate) async fn grab(h: CaptureHandle) -> String {
    match tokio::time::timeout(Duration::from_secs(2), h).await {
        Ok(Ok(c)) => c.into_text(),
        _ => String::new(),
    }
}

/// The `run_command` result text shared by all backends.
pub(crate) fn command_output(
    header: Option<String>,
    exit_code: Option<i32>,
    timed_out: bool,
    timeout: Duration,
    stdout: String,
    stderr: String,
    hint: Option<String>,
) -> ToolOutput {
    let mut text = String::new();
    if let Some(h) = header {
        text.push_str(&h);
        text.push('\n');
    }
    text.push_str(&format!(
        "exit_code: {}, timed_out: {timed_out}",
        exit_code.map_or_else(|| "null".into(), |c| c.to_string())
    ));
    let failed = timed_out || exit_code != Some(0);
    for (name, body) in [("stdout", stdout), ("stderr", stderr)] {
        if !body.is_empty() {
            text.push_str(&format!("\n[{name}]\n{body}"));
        }
    }
    if let Some(h) = hint {
        text.push_str(&format!("\n{h}"));
    }
    if failed {
        ToolOutput::error(if timed_out {
            format!(
                "Timed out after {}s (process group killed).\n{text}",
                timeout.as_secs()
            )
        } else {
            text
        })
    } else {
        ToolOutput::ok(text)
    }
}
