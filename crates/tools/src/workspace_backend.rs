//! Unified `WorkspaceBackend` trait, `LocalWorkspaceBackend`, and multi-root `WorkspaceSet`
//! dispatcher (#62, aligned with #100 for future remote SSH backends).

use std::collections::VecDeque;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use globset::{GlobBuilder, GlobMatcher};
use ignore::WalkBuilder;
use oort_agent::{ToolContext, ToolError, ToolOutput};
use tokio::io::AsyncReadExt;
use tokio_util::sync::CancellationToken;

use crate::builtin::MAX_RAW_OUTPUT_BYTES;
use crate::builtin::workspace::{
    MAX_FILE_INDEX_BYTES, replace_exact, resolve_existing, resolve_for_write, summary,
};
use crate::sandboxing::{self, PreparedSandbox};

const FRAME_BYTES: usize = 512;

/// Planned write or edit on a workspace file (used for both execution and approval previews).
#[derive(Debug, Clone)]
pub struct PlannedFileChange {
    pub path: PathBuf,
    pub display_path: String,
    pub created: bool,
    pub old: String,
    pub new: String,
}

/// Parameters for a `grep` search across a workspace backend.
#[derive(Debug, Clone)]
pub struct GrepRequest {
    pub pattern: String,
    pub path: Option<String>,
    pub include: Option<String>,
    pub literal: bool,
    pub case_sensitive: bool,
    pub context_lines: usize,
    pub max_matches: usize,
}

/// Result of a `grep` search on one backend.
#[derive(Debug, Clone, Default)]
pub struct GrepResult {
    pub output: String,
    pub matches: usize,
    pub more: bool,
    pub partial: usize,
}

/// Transport-agnostic workspace backend (implemented locally now; SSH backend in #100).
#[async_trait]
pub trait WorkspaceBackend: Send + Sync {
    /// Human-readable display of this root (e.g. `/path/to/repo` or `ssh://host/path`).
    fn root_display(&self) -> String;
    /// Canonical local filesystem path, or `None` for remote backends (used by MCP `roots/list`).
    fn local_path(&self) -> Option<&Path>;
    /// Whether this root lives on a remote host (e.g. SSH).
    fn is_remote(&self) -> bool {
        false
    }
    /// Whether writes/edits are prohibited on this root.
    fn read_only(&self) -> bool;

    async fn read_file(
        &self,
        rel: &str,
        offset: usize,
        limit: usize,
        max_bytes: usize,
    ) -> Result<String, ToolError>;

    async fn search_in_file(
        &self,
        rel: &str,
        pattern: &str,
        context_lines: usize,
        max_matches: usize,
    ) -> Result<String, ToolError>;

    async fn plan_write(
        &self,
        rel: &str,
        content: Option<&str>,
        old_string: Option<&str>,
        new_string: Option<&str>,
        replace_all: bool,
    ) -> Result<PlannedFileChange, ToolError>;

    async fn write_file(
        &self,
        rel: &str,
        content: Option<&str>,
        old_string: Option<&str>,
        new_string: Option<&str>,
        replace_all: bool,
    ) -> Result<String, ToolError>;

    async fn plan_edit(
        &self,
        rel: &str,
        old_text: &str,
        new_text: &str,
        replace_all: bool,
    ) -> Result<PlannedFileChange, ToolError>;

    async fn edit_file(
        &self,
        rel: &str,
        old_text: &str,
        new_text: &str,
        replace_all: bool,
    ) -> Result<String, ToolError>;

    async fn glob(
        &self,
        pattern: &str,
        path: Option<&str>,
        prefix: Option<&str>,
        cancel: CancellationToken,
    ) -> Result<Vec<String>, ToolError>;

    async fn grep(
        &self,
        req: GrepRequest,
        prefix: Option<&str>,
        cancel: CancellationToken,
    ) -> Result<GrepResult, ToolError>;

    /// Runs `cmd` via the shell; `sandbox` is the OS sandbox to wrap it in (local roots).
    async fn run_command(
        &self,
        cmd: &str,
        cwd_rel: Option<&str>,
        timeout: Duration,
        max_output_bytes: usize,
        sandbox: Option<&PreparedSandbox>,
        ctx: ToolContext,
    ) -> Result<ToolOutput, ToolError>;
}

/// One named root inside a [`WorkspaceSet`].
#[derive(Clone)]
pub struct NamedRoot {
    pub alias: String,
    pub is_primary: bool,
    pub read_only: bool,
    pub backend: Arc<dyn WorkspaceBackend>,
}

/// Multi-root (or degenerate single-root) workspace dispatcher.
#[derive(Clone)]
pub struct WorkspaceSet {
    roots: Vec<NamedRoot>,
}

impl WorkspaceSet {
    /// Wraps a single local directory for backward-compatible single-root sessions.
    pub fn single_local(root: PathBuf) -> Self {
        Self {
            roots: vec![NamedRoot {
                alias: String::new(),
                is_primary: true,
                read_only: false,
                backend: Arc::new(LocalWorkspaceBackend::new(root, false)),
            }],
        }
    }

    /// Constructs a workspace set from named roots.
    pub fn from_roots(roots: Vec<NamedRoot>) -> Self {
        Self { roots }
    }

    pub fn is_empty(&self) -> bool {
        self.roots.is_empty()
    }

    pub fn is_multi_root(&self) -> bool {
        self.roots.len() > 1
    }

    pub fn roots(&self) -> &[NamedRoot] {
        &self.roots
    }

    pub fn primary(&self) -> Option<&NamedRoot> {
        self.roots
            .iter()
            .find(|r| r.is_primary)
            .or_else(|| self.roots.first())
    }

    pub fn by_alias(&self, alias: &str) -> Option<&NamedRoot> {
        let clean = alias.trim().trim_start_matches('@');
        if clean.is_empty() {
            return self.primary();
        }
        self.roots.iter().find(|r| r.alias == clean)
    }

    /// Resolves `(explicit_root, raw_path)` to `(NamedRoot, relative_path_inside_root)`.
    pub fn resolve_target<'a>(
        &'a self,
        explicit_root: Option<&str>,
        raw_path: &'a str,
    ) -> Result<(&'a NamedRoot, &'a str), ToolError> {
        let trimmed = raw_path.trim();
        let unprefixed = trimmed.strip_prefix('@').unwrap_or(trimmed);

        if let Some(alias) = explicit_root.map(str::trim).filter(|s| !s.is_empty()) {
            let root = self.by_alias(alias).ok_or_else(|| {
                ToolError::InvalidArguments(format!("unknown workspace root `{alias}`"))
            })?;
            let rel = strip_alias_prefix(unprefixed, &root.alias);
            return Ok((root, rel));
        }

        for root in &self.roots {
            if root.alias.is_empty() {
                continue;
            }
            if unprefixed == root.alias {
                return Ok((root, "."));
            }
            if let Some(rest) = unprefixed
                .strip_prefix(&root.alias)
                .and_then(|r| r.strip_prefix('/'))
            {
                return Ok((root, if rest.is_empty() { "." } else { rest }));
            }
        }

        let primary = self
            .primary()
            .ok_or_else(|| ToolError::Failed("no workspace root configured".into()))?;
        Ok((primary, trimmed))
    }

    /// Resolves the root and optional relative cwd for `run_command`.
    pub fn resolve_command_root<'a>(
        &'a self,
        explicit_root: Option<&str>,
        cwd: Option<&'a str>,
    ) -> Result<(&'a NamedRoot, Option<&'a str>), ToolError> {
        if let Some(alias) = explicit_root.map(str::trim).filter(|s| !s.is_empty()) {
            let root = self.by_alias(alias).ok_or_else(|| {
                ToolError::InvalidArguments(format!("unknown workspace root `{alias}`"))
            })?;
            let rel = cwd
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|c| strip_alias_prefix(c.strip_prefix('@').unwrap_or(c), &root.alias));
            return Ok((root, rel.filter(|r| *r != ".")));
        }
        if let Some(c) = cwd.map(str::trim).filter(|s| !s.is_empty()) {
            let (root, rel) = self.resolve_target(None, c)?;
            return Ok((root, (rel != ".").then_some(rel)));
        }
        let primary = self
            .primary()
            .ok_or_else(|| ToolError::Failed("no workspace root configured".into()))?;
        Ok((primary, None))
    }
}

fn strip_alias_prefix<'a>(path: &'a str, alias: &str) -> &'a str {
    if alias.is_empty() {
        return path;
    }
    if path == alias {
        return ".";
    }
    path.strip_prefix(alias)
        .and_then(|r| r.strip_prefix('/'))
        .unwrap_or(path)
}

// ----- LocalWorkspaceBackend -----------------------------------------------------------------

/// Local filesystem implementation of [`WorkspaceBackend`].
#[derive(Debug, Clone)]
pub struct LocalWorkspaceBackend {
    root: PathBuf,
    read_only: bool,
}

impl LocalWorkspaceBackend {
    pub fn new(root: PathBuf, read_only: bool) -> Self {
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

fn glob_matcher(pattern: &str) -> Result<GlobMatcher, ToolError> {
    let pattern = pattern.strip_prefix("./").unwrap_or(pattern);
    if pattern.starts_with('/') || pattern.split('/').any(|s| s == "..") {
        return Err(ToolError::InvalidArguments(format!(
            "glob `{pattern}` must be relative and may not contain `..`"
        )));
    }
    GlobBuilder::new(pattern)
        .literal_separator(true)
        .build()
        .map(|g| g.compile_matcher())
        .map_err(|e| ToolError::InvalidArguments(format!("invalid glob: {e}")))
}

fn start_dir(root: &Path, rel: Option<&str>) -> Result<PathBuf, ToolError> {
    let rel = rel.filter(|s| !s.trim().is_empty()).unwrap_or(".");
    let start = resolve_existing(root, rel)?;
    let inside = start.strip_prefix(root).unwrap_or(&start);
    if inside.components().any(|c| c.as_os_str() == ".git") {
        return Err(ToolError::InvalidArguments(format!(
            "{rel}: .git is not searched"
        )));
    }
    Ok(start)
}

fn walk(start: &Path) -> impl Iterator<Item = PathBuf> {
    let in_repo = start.ancestors().any(|d| d.join(".git").exists());
    WalkBuilder::new(start)
        .hidden(false)
        .follow_links(false)
        .require_git(in_repo)
        .filter_entry(|e| e.file_name() != ".git")
        .sort_by_file_name(|a, b| a.cmp(b))
        .build()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_some_and(|t| t.is_file()))
        .map(ignore::DirEntry::into_path)
}

fn display_rel(root: &Path, path: &Path, prefix: Option<&str>) -> String {
    let rel = path
        .strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/");
    match prefix.filter(|p| !p.is_empty()) {
        Some(p) => format!("{p}/{rel}"),
        None => rel,
    }
}

struct Capture {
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

fn kill_group(pid: Option<u32>) {
    #[cfg(unix)]
    if let Some(pid) = pid {
        // SAFETY: plain syscall; the group was created for this child (`process_group(0)`).
        unsafe {
            libc::killpg(pid as libc::pid_t, libc::SIGKILL);
        }
    }
    #[cfg(not(unix))]
    let _ = pid;
}

struct SearchAcc {
    re: regex::Regex,
    context: usize,
    max: usize,
    out: String,
    matches: usize,
    more: bool,
    partial: usize,
}

impl SearchAcc {
    fn file(&mut self, path: &Path, name: &str) -> std::io::Result<bool> {
        let mut open = std::fs::File::options();
        open.read(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::custom_flags(&mut open, libc::O_NOFOLLOW);
        let file = open.open(path)?;
        let mut buf = Vec::new();
        file.take(MAX_FILE_INDEX_BYTES + 1).read_to_end(&mut buf)?;
        if buf.iter().take(8192).any(|b| *b == 0) {
            return Ok(false);
        }
        if buf.len() as u64 > MAX_FILE_INDEX_BYTES {
            buf.truncate(MAX_FILE_INDEX_BYTES as usize);
            self.partial += 1;
        }
        let text = String::from_utf8_lossy(&buf);
        let lines: Vec<&str> = text.lines().collect();

        let mut hits = Vec::new();
        for (i, line) in lines.iter().enumerate() {
            if !self.re.is_match(line) {
                continue;
            }
            if self.matches >= self.max {
                self.more = true;
                break;
            }
            self.matches += 1;
            hits.push(i);
        }

        let mut next = 0;
        for (n, &hit) in hits.iter().enumerate() {
            let from = hit.saturating_sub(self.context).max(next);
            let to = (hit + self.context + 1).min(lines.len());
            if self.context > 0 && !self.out.is_empty() && (n == 0 || from > next) {
                self.out.push_str("--\n");
            }
            for (i, line) in lines.iter().enumerate().take(to).skip(from) {
                if self.out.len() >= MAX_RAW_OUTPUT_BYTES {
                    self.more = true;
                    return Ok(true);
                }
                let sep = if hits.binary_search(&i).is_ok() {
                    ':'
                } else {
                    '-'
                };
                self.out
                    .push_str(&format!("{name}{sep}{}{sep} {line}\n", i + 1));
            }
            next = next.max(to);
        }
        Ok(true)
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
        if buf.iter().take(8192).any(|b| *b == 0) {
            return Err(ToolError::Failed(format!("{rel} looks like a binary file")));
        }
        let text = String::from_utf8_lossy(&buf);
        let lines: Vec<&str> = text.lines().collect();
        let total_lines = lines.len();
        let mut out = String::new();
        let mut shown_end = offset.saturating_sub(1);
        for (i, l) in lines.iter().enumerate().skip(offset - 1).take(limit) {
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

    async fn search_in_file(
        &self,
        rel: &str,
        pattern: &str,
        context_lines: usize,
        max_matches: usize,
    ) -> Result<String, ToolError> {
        let re = regex::Regex::new(pattern)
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
        if buf.iter().take(8192).any(|b| *b == 0) {
            return Err(ToolError::Failed(format!("{rel} looks like a binary file")));
        }
        let text = String::from_utf8_lossy(&buf);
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
        let new = match (content, old_string) {
            (Some(c), None) => c.to_string(),
            (None, Some(from)) => {
                let to = new_string.ok_or_else(|| {
                    ToolError::InvalidArguments("missing string argument `new_string`".into())
                })?;
                replace_exact(&old, from, to, replace_all, rel, "old_string")?
            }
            _ => {
                return Err(ToolError::InvalidArguments(
                    "pass either `content` or `old_string` + `new_string`".into(),
                ));
            }
        };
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

    async fn plan_edit(
        &self,
        rel: &str,
        old_text: &str,
        new_text: &str,
        replace_all: bool,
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
        if bytes.iter().take(8192).any(|b| *b == 0) {
            return Err(failed("is a binary file".into()));
        }
        let old = String::from_utf8(bytes).map_err(|_| failed("is not UTF-8 text".into()))?;
        let new = replace_exact(&old, old_text, new_text, replace_all, rel, "old_text")?;
        if new == old {
            return Err(ToolError::InvalidArguments(
                "old_text and new_text are identical".into(),
            ));
        }
        Ok(PlannedFileChange {
            path,
            display_path: rel.to_string(),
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
        let matcher = glob_matcher(pattern)?;
        let start = start_dir(&root, path)?;
        if !start.is_dir() {
            return Err(ToolError::InvalidArguments(
                "`path` must be a directory".into(),
            ));
        }
        let prefix = prefix.map(str::to_string);
        tokio::task::spawn_blocking(move || {
            let mut found = Vec::new();
            for p in walk(&start) {
                if cancel.is_cancelled() {
                    return Err(ToolError::Cancelled);
                }
                if p.strip_prefix(&start).is_ok_and(|r| matcher.is_match(r)) {
                    found.push(display_rel(&root, &p, prefix.as_deref()));
                }
            }
            found.sort();
            Ok(found)
        })
        .await
        .map_err(|e| ToolError::Failed(e.to_string()))?
    }

    async fn grep(
        &self,
        req: GrepRequest,
        prefix: Option<&str>,
        cancel: CancellationToken,
    ) -> Result<GrepResult, ToolError> {
        let root = self.root.clone();
        let source = if req.literal {
            regex::escape(&req.pattern)
        } else {
            req.pattern.clone()
        };
        let re = regex::RegexBuilder::new(&source)
            .case_insensitive(!req.case_sensitive)
            .build()
            .map_err(|e| {
                ToolError::InvalidArguments(format!("invalid regex `{}`: {e}", req.pattern))
            })?;
        let by_name = req.include.as_deref().is_some_and(|g| !g.contains('/'));
        let include = req.include.as_deref().map(glob_matcher).transpose()?;
        let start = start_dir(&root, req.path.as_deref())?;
        let prefix = prefix.map(str::to_string);
        let mut search = SearchAcc {
            re,
            context: req.context_lines,
            max: req.max_matches,
            out: String::new(),
            matches: 0,
            more: false,
            partial: 0,
        };
        tokio::task::spawn_blocking(move || {
            let single = start.is_file();
            let base = match start.parent() {
                Some(parent) if single => parent,
                _ => start.as_path(),
            };
            for path in walk(&start) {
                if cancel.is_cancelled() {
                    return Err(ToolError::Cancelled);
                }
                if let Some(m) = &include {
                    let target = if by_name {
                        path.file_name().map(Path::new)
                    } else {
                        path.strip_prefix(base).ok()
                    };
                    if !target.is_some_and(|t| m.is_match(t)) {
                        continue;
                    }
                }
                let name = display_rel(&root, &path, prefix.as_deref());
                match search.file(&path, &name) {
                    Ok(false) if single => {
                        return Err(ToolError::Failed(format!(
                            "{name} looks like a binary file"
                        )));
                    }
                    Err(e) if single => return Err(ToolError::Failed(format!("{name}: {e}"))),
                    _ => {}
                }
                if search.more {
                    break;
                }
            }
            Ok(GrepResult {
                output: search.out,
                matches: search.matches,
                more: search.more,
                partial: search.partial,
            })
        })
        .await
        .map_err(|e| ToolError::Failed(e.to_string()))?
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
        let mut out = child.stdout.take().expect("piped");
        let mut err = child.stderr.take().expect("piped");
        let streamed_bytes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let truncated_notified = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stream_limit = max_output_bytes.saturating_sub(FRAME_BYTES) / 2;
        const MAX_LIVE_STREAM_BYTES: usize = 128 * 1024;
        let out_ctx = ctx.clone();
        let out_streamed = Arc::clone(&streamed_bytes);
        let out_trunc = Arc::clone(&truncated_notified);
        let read_out = tokio::spawn(async move {
            let mut b = Capture::new(stream_limit);
            let mut buf = [0u8; 4096];
            while let Ok(n) = out.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                b.push(&buf[..n]);
                let prev = out_streamed.fetch_add(n, std::sync::atomic::Ordering::Relaxed);
                if prev < MAX_LIVE_STREAM_BYTES {
                    let keep = (MAX_LIVE_STREAM_BYTES - prev).min(n);
                    out_ctx.emit_output("stdout", &String::from_utf8_lossy(&buf[..keep]));
                } else if !out_trunc.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    out_ctx.emit_output("stdout", "\n…[live output truncated]…\n");
                }
            }
            b
        });
        let err_ctx = ctx.clone();
        let err_streamed = Arc::clone(&streamed_bytes);
        let err_trunc = Arc::clone(&truncated_notified);
        let read_err = tokio::spawn(async move {
            let mut b = Capture::new(stream_limit);
            let mut buf = [0u8; 4096];
            while let Ok(n) = err.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                b.push(&buf[..n]);
                let prev = err_streamed.fetch_add(n, std::sync::atomic::Ordering::Relaxed);
                if prev < MAX_LIVE_STREAM_BYTES {
                    let keep = (MAX_LIVE_STREAM_BYTES - prev).min(n);
                    err_ctx.emit_output("stderr", &String::from_utf8_lossy(&buf[..keep]));
                } else if !err_trunc.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    err_ctx.emit_output("stderr", "\n…[live output truncated]…\n");
                }
            }
            b
        });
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
        let grab = |h: tokio::task::JoinHandle<Capture>| async move {
            match tokio::time::timeout(Duration::from_secs(2), h).await {
                Ok(Ok(c)) => c.into_text(),
                _ => String::new(),
            }
        };
        let stdout = grab(read_out).await;
        let stderr = grab(read_err).await;
        let exit_code = status.and_then(|s| s.code());

        let mut text = String::new();
        if let Some(h) = sandboxing::header(sandbox) {
            text.push_str(&h);
            text.push('\n');
        }
        text.push_str(&format!(
            "exit_code: {}, timed_out: {timed_out}",
            exit_code.map_or_else(|| "null".into(), |c| c.to_string())
        ));
        let failed = timed_out || exit_code != Some(0);
        let hint = if failed && !timed_out {
            sandboxing::block_hint(sandbox, &format!("{stdout}\n{stderr}")).map(|(_, h)| h)
        } else {
            None
        };
        for (name, body) in [("stdout", stdout), ("stderr", stderr)] {
            if !body.is_empty() {
                text.push_str(&format!("\n[{name}]\n{body}"));
            }
        }
        if let Some(h) = hint {
            text.push_str(&format!("\n{h}"));
        }
        Ok(if failed {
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
        })
    }
}
