//! Workspace tools (`read_file`, `search_in_file`, `write_file`, `edit_file`, `run_command`)
//! dispatched through [`crate::WorkspaceSet`] and [`crate::WorkspaceBackend`].
//!
//! Every path is resolved against the target root and re-checked after resolving symlinks,
//! so `..`, absolute paths and links pointing outside are rejected. Writes never follow a
//! symlink and are rejected on `read_only` roots.

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use oort_agent::{LocalTool, LocalToolExecutor, ToolContext, ToolError, ToolOutput};
use serde_json::{Value, json};

use crate::workspace_backend::{NamedRoot, PlannedFileChange, TextEdit};

use super::{BuiltinContext, MAX_RAW_OUTPUT_BYTES, opt_str, str_arg, tool_def};

pub(crate) const MAX_FILE_INDEX_BYTES: u64 = 4 * 1024 * 1024;
const DEFAULT_READ_LIMIT: usize = 200;
const DEFAULT_READ_MAX_BYTES: usize = 32 * 1024;
const HARD_READ_MAX_BYTES: usize = 256 * 1024;

/// `run_command` limits.
#[derive(Debug, Clone)]
pub struct CommandOptions {
    pub default_timeout: Duration,
    pub max_timeout: Duration,
    /// Most of stdout and stderr together that is held; the middle of more is dropped.
    pub max_output_bytes: usize,
}

impl Default for CommandOptions {
    fn default() -> Self {
        Self {
            default_timeout: Duration::from_secs(120),
            max_timeout: Duration::from_secs(600),
            max_output_bytes: MAX_RAW_OUTPUT_BYTES,
        }
    }
}

fn outside(rel: &str) -> ToolError {
    ToolError::InvalidArguments(format!("{rel} is outside the workspace"))
}

/// `root` with symlinks resolved, as paths are before they are compared with it: a root reached
/// through a link (`~/code/app` → `/mnt/disk/app`) must still contain its own files.
fn real_root(root: &Path) -> std::borrow::Cow<'_, Path> {
    root.canonicalize()
        .map_or(std::borrow::Cow::Borrowed(root), std::borrow::Cow::Owned)
}

/// An existing path inside `root` (symlinks resolved, then checked).
pub fn resolve_existing(root: &Path, rel: &str) -> Result<PathBuf, ToolError> {
    let root = &*real_root(root);
    let canon = root
        .join(rel)
        .canonicalize()
        .map_err(|e| ToolError::Failed(format!("{rel}: {e}")))?;
    if !canon.starts_with(root) {
        return Err(outside(rel));
    }
    Ok(canon)
}

/// A path to write inside `root`: the nearest existing ancestor must resolve inside the root,
/// the remainder may not contain `..`, and an existing target may not be a symlink.
pub fn resolve_for_write(root: &Path, rel: &str) -> Result<PathBuf, ToolError> {
    let root = &*real_root(root);
    let joined = root.join(rel);
    if joined.file_name().is_none() {
        return Err(ToolError::InvalidArguments(format!(
            "{rel} is not a file path"
        )));
    }
    let mut existing = joined.as_path();
    let mut rest: Vec<Component> = Vec::new();
    while std::fs::symlink_metadata(existing).is_err() {
        let Some(parent) = existing.parent() else {
            return Err(outside(rel));
        };
        rest.push(
            existing
                .components()
                .next_back()
                .ok_or_else(|| outside(rel))?,
        );
        existing = parent;
    }
    if rest.iter().any(|c| !matches!(c, Component::Normal(_))) {
        return Err(outside(rel));
    }
    let meta = std::fs::symlink_metadata(existing).map_err(|e| ToolError::Failed(e.to_string()))?;
    if rest.is_empty() && meta.file_type().is_symlink() {
        return Err(ToolError::InvalidArguments(format!(
            "{rel} is a symbolic link; refusing to write through it"
        )));
    }
    let base = existing
        .canonicalize()
        .map_err(|e| ToolError::Failed(e.to_string()))?;
    if !base.starts_with(root) {
        return Err(outside(rel));
    }
    let mut out = base;
    for c in rest.iter().rev() {
        out.push(c.as_os_str());
    }
    Ok(out)
}

/// Refuses a write to a read-only root.
pub fn check_writable(target: &NamedRoot) -> Result<(), ToolError> {
    if target.read_only || target.backend.read_only() {
        let label = if target.alias.is_empty() {
            target.backend.root_display()
        } else {
            target.alias.clone()
        };
        return Err(ToolError::InvalidArguments(format!(
            "root `{label}` is read-only; writes are not permitted"
        )));
    }
    Ok(())
}

/// Appends any unseen nested subdirectory `AGENTS.md` / `CLAUDE.md` blocks to a workspace tool
/// result without mutating the frozen `system_prompt` (#207).
fn append_nested_instructions(
    ctx: &BuiltinContext,
    target: &NamedRoot,
    rel: Option<&str>,
    mut out: ToolOutput,
) -> ToolOutput {
    let Some(tracker) = &ctx.instructions else {
        return out;
    };
    let Some(local_root) = target.backend.local_path() else {
        return out;
    };
    let touched = match rel.map(str::trim).filter(|s| !s.is_empty()) {
        Some(r) => local_root.join(r),
        None => local_root.to_path_buf(),
    };
    if let Some(extra) = tracker.collect_for_path(&target.alias, local_root, &touched) {
        if !out.content.is_empty() && !out.content.ends_with('\n') {
            out.content.push('\n');
        }
        if !out.content.is_empty() {
            out.content.push('\n');
        }
        out.content.push_str(&extra);
    }
    out
}

// ----- read_file -----------------------------------------------------------------------------

pub struct ReadFile {
    ctx: BuiltinContext,
}

tool_def!(ReadFile, "read_file", true,
"Read a text file in the workspace (an image file — PNG, JPEG, WebP, GIF — comes back as the picture). Lines are numbered; use offset/limit/max_bytes for pagination, or search_in_file to jump to specific content. In multi-root projects, prefix `path` with `<root>/` or pass `root`.",
{
    "type": "object",
    "properties": {
        "path": { "type": "string", "description": "relative to the workspace root (or `<root>/<path>` in multi-root projects)" },
        "root": { "type": "string", "description": "optional root alias in a multi-root project (defaults to primary root)" },
        "offset": { "type": "integer", "minimum": 1, "description": "first line (1-based, default 1)" },
        "limit": { "type": "integer", "minimum": 1, "description": "maximum number of lines (default 200)" },
        "max_bytes": { "type": "integer", "minimum": 256, "maximum": 262144, "description": "maximum output bytes per call (default 32768)" }
    },
    "required": ["path"]
});

#[async_trait]
impl LocalTool for ReadFile {
    async fn run(&self, args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let raw_path = str_arg(&args, "path")?;
        let explicit_root = opt_str(&args, "root");
        let ws = self.ctx.workspace_set()?;
        // A picture is shown to the model instead of failing as binary.
        if super::images::has_image_extension(raw_path) {
            return super::images::view_workspace_image(&self.ctx, explicit_root, raw_path).await;
        }
        let (target, rel) = ws.resolve_target(explicit_root, raw_path)?;
        let offset = args
            .get("offset")
            .and_then(Value::as_u64)
            .unwrap_or(1)
            .max(1) as usize;
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .map_or(DEFAULT_READ_LIMIT, |v| (v as usize).max(1));
        let max_bytes = args
            .get("max_bytes")
            .and_then(Value::as_u64)
            .map_or(DEFAULT_READ_MAX_BYTES, |v| {
                (v as usize).clamp(256, HARD_READ_MAX_BYTES)
            });
        let out = target
            .backend
            .read_file(rel, offset, limit, max_bytes)
            .await?;
        Ok(append_nested_instructions(
            &self.ctx,
            target,
            Some(rel),
            ToolOutput::ok(out),
        ))
    }
}

// ----- search_in_file ------------------------------------------------------------------------

pub struct SearchInFile {
    ctx: BuiltinContext,
}

tool_def!(SearchInFile, "search_in_file", true,
"Search for a keyword or regular expression inside a single workspace file and return matching line numbers with surrounding context.",
{
    "type": "object",
    "properties": {
        "path": { "type": "string", "description": "relative to the workspace root (or `<root>/<path>` in multi-root projects)" },
        "root": { "type": "string", "description": "optional root alias in a multi-root project" },
        "pattern": { "type": "string", "description": "keyword or regular expression to match" },
        "context_lines": { "type": "integer", "minimum": 0, "maximum": 10, "description": "context lines before and after each match (default 2)" },
        "max_matches": { "type": "integer", "minimum": 1, "maximum": 100, "description": "maximum number of matching lines to return (default 30)" }
    },
    "required": ["path", "pattern"]
});

#[async_trait]
impl LocalTool for SearchInFile {
    async fn run(&self, args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let raw_path = str_arg(&args, "path")?;
        let pattern = str_arg(&args, "pattern")?;
        if pattern.is_empty() {
            return Err(ToolError::InvalidArguments(
                "`pattern` must not be empty".into(),
            ));
        }
        let context_lines = args
            .get("context_lines")
            .and_then(Value::as_u64)
            .map_or(2usize, |v| (v as usize).min(10));
        let max_matches = args
            .get("max_matches")
            .and_then(Value::as_u64)
            .map_or(30usize, |v| (v as usize).clamp(1, 100));
        let ws = self.ctx.workspace_set()?;
        let (target, rel) = ws.resolve_target(opt_str(&args, "root"), raw_path)?;
        let out = target
            .backend
            .search_in_file(rel, pattern, context_lines, max_matches)
            .await?;
        Ok(ToolOutput::ok(out))
    }
}

// ----- write_file ----------------------------------------------------------------------------

pub struct WriteFile {
    ctx: BuiltinContext,
}

tool_def!(WriteFile, "write_file", false,
"Create or overwrite a file in the workspace (`content`), or replace one exact occurrence of `old_string` with `new_string` (set `replace_all` for every occurrence). The user sees a diff before it is applied. Refused on read-only roots.",
{
    "type": "object",
    "properties": {
        "path": { "type": "string", "description": "File path relative to the workspace root (or `<root>/<path>` in multi-root projects)" },
        "root": { "type": "string", "description": "optional root alias in a multi-root project" },
        "content": { "type": "string", "description": "Full file contents (create/overwrite mode; mutually exclusive with old_string/new_string)" },
        "old_string": { "type": "string", "description": "Exact existing substring to replace (patch mode; requires new_string, mutually exclusive with content)" },
        "new_string": { "type": "string", "description": "Replacement text for old_string (required when old_string is set)" },
        "replace_all": { "type": "boolean", "description": "Replace every occurrence of old_string instead of requiring a unique match (default false)" }
    },
    "required": ["path"]
});

pub(crate) fn replace_all(args: &Value) -> bool {
    args.get("replace_all")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// `old` with `from` replaced by `to`: exactly one occurrence unless `all`. `name` is the
/// argument that held `from`, for the error.
pub(crate) fn replace_exact(
    old: &str,
    from: &str,
    to: &str,
    all: bool,
    rel: &str,
    name: &str,
) -> Result<String, ToolError> {
    let invalid = |m: String| Err(ToolError::InvalidArguments(m));
    if from.is_empty() {
        return invalid(format!("{name} must not be empty"));
    }
    match old.matches(from).count() {
        0 => invalid(format!("{name} not found in {rel}")),
        n if n > 1 && !all => invalid(format!(
            "{name} occurs {n} times in {rel}; add context or set replace_all"
        )),
        _ => Ok(old.replace(from, to)),
    }
}

pub fn unified_diff(rel: &str, old: &str, new: &str) -> String {
    similar::TextDiff::from_lines(old, new)
        .unified_diff()
        .context_radius(3)
        .header(&format!("a/{rel}"), &format!("b/{rel}"))
        .to_string()
}

/// `Wrote path (+a −d).` from the change that was made.
pub(crate) fn summary(verb: &str, rel: &str, old: &str, new: &str) -> String {
    let diff = unified_diff(rel, old, new);
    let (add, del) = diff.lines().fold((0, 0), |(a, d), l| {
        if l.starts_with('+') && !l.starts_with("+++") {
            (a + 1, d)
        } else if l.starts_with('-') && !l.starts_with("---") {
            (a, d + 1)
        } else {
            (a, d)
        }
    });
    format!("{verb} {rel} (+{add} −{del}).")
}

#[async_trait]
impl LocalTool for WriteFile {
    async fn run(&self, args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let raw_path = str_arg(&args, "path")?;
        let ws = self.ctx.workspace_set()?;
        let (target, rel) = ws.resolve_target(opt_str(&args, "root"), raw_path)?;
        check_writable(target)?;
        let out = target
            .backend
            .write_file(
                rel,
                args.get("content").and_then(Value::as_str),
                args.get("old_string").and_then(Value::as_str),
                args.get("new_string").and_then(Value::as_str),
                replace_all(&args),
            )
            .await?;
        Ok(append_nested_instructions(
            &self.ctx,
            target,
            Some(rel),
            ToolOutput::ok(out),
        ))
    }
}

/// Approval preview: the diff the write would produce.
pub async fn write_preview(args: &Value, ctx: &BuiltinContext) -> Option<Value> {
    let ws = ctx.workspace_set().ok()?;
    let raw_path = args.get("path")?.as_str()?;
    let (target, rel) = match ws.resolve_target(opt_str(args, "root"), raw_path) {
        Ok(pair) => pair,
        Err(e) => {
            return Some(json!({ "kind": "error", "path": raw_path, "error": e.to_string() }));
        }
    };
    if let Err(e) = check_writable(target) {
        return Some(json!({ "kind": "error", "path": raw_path, "error": e.to_string() }));
    }
    let plan = target
        .backend
        .plan_write(
            rel,
            args.get("content").and_then(Value::as_str),
            args.get("old_string").and_then(Value::as_str),
            args.get("new_string").and_then(Value::as_str),
            replace_all(args),
        )
        .await;
    Some(diff_preview(raw_path, target, plan))
}

fn diff_preview(
    rel: &str,
    target: &NamedRoot,
    plan: Result<PlannedFileChange, ToolError>,
) -> Value {
    let mut v = match plan {
        Ok(change) => json!({
            "kind": "diff",
            "path": rel,
            "created": change.created,
            "diff": unified_diff(rel, &change.old, &change.new),
        }),
        Err(e) => json!({ "kind": "error", "path": rel, "error": e.to_string() }),
    };
    if let Some(host) = target.backend.remote_host() {
        v["ssh_host"] = json!(host);
        v["root_display"] = json!(target.backend.root_display());
    }
    v
}

// ----- edit_file -----------------------------------------------------------------------------

pub struct EditFile {
    ctx: BuiltinContext,
}

tool_def!(EditFile, "edit_file", false,
"Replace exact blocks of text in an existing workspace file without rewriting the rest. Put all changes to the file in one call's `edits`: all are applied, or none if any fails. Each `old_text` must match exactly (including whitespace) and only once, unless its `replace_all` is set. The user sees a diff before it is applied. Refused on read-only roots.",
{
    "type": "object",
    "properties": {
        "path": { "type": "string", "description": "File path relative to the workspace root (or `<root>/<path>` in multi-root projects)" },
        "root": { "type": "string", "description": "optional root alias in a multi-root project" },
        "edits": {
            "type": "array",
            "description": "One or more replacements in this file, applied in order: each sees the result of the ones before it",
            "items": {
                "type": "object",
                "properties": {
                    "old_text": { "type": "string", "description": "Exact text to replace, without the line numbers read_file adds" },
                    "new_text": { "type": "string", "description": "Replacement text" },
                    "replace_all": { "type": "boolean", "description": "Replace every occurrence instead of requiring a unique match (default false)" }
                },
                "required": ["old_text", "new_text"]
            }
        }
    },
    "required": ["path", "edits"]
});

#[async_trait]
impl LocalTool for EditFile {
    async fn run(&self, args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let raw_path = str_arg(&args, "path")?;
        let edits = TextEdit::from_args(&args)?;
        let ws = self.ctx.workspace_set()?;
        let (target, rel) = ws.resolve_target(opt_str(&args, "root"), raw_path)?;
        check_writable(target)?;
        let out = target.backend.edit_file(rel, &edits).await?;
        Ok(append_nested_instructions(
            &self.ctx,
            target,
            Some(rel),
            ToolOutput::ok(out),
        ))
    }
}

/// Approval preview: one diff of everything the call would change.
pub async fn edit_preview(args: &Value, ctx: &BuiltinContext) -> Option<Value> {
    let ws = ctx.workspace_set().ok()?;
    let raw_path = args.get("path")?.as_str()?;
    let edits = match TextEdit::from_args(args) {
        Ok(edits) => edits,
        Err(e) => {
            return Some(json!({ "kind": "error", "path": raw_path, "error": e.to_string() }));
        }
    };
    let (target, rel) = match ws.resolve_target(opt_str(args, "root"), raw_path) {
        Ok(pair) => pair,
        Err(e) => {
            return Some(json!({ "kind": "error", "path": raw_path, "error": e.to_string() }));
        }
    };
    if let Err(e) = check_writable(target) {
        return Some(json!({ "kind": "error", "path": raw_path, "error": e.to_string() }));
    }
    let plan = target.backend.plan_edit(rel, &edits).await;
    Some(diff_preview(raw_path, target, plan))
}

// ----- run_command ---------------------------------------------------------------------------

pub struct RunCommand {
    ctx: BuiltinContext,
}

tool_def!(RunCommand, "run_command", false,
"Run a shell command in the workspace root (defaults to the primary root in multi-root projects; pass `root` alias or `cwd` inside any attached root) and return its exit code, stdout and stderr. Set `background: true` for long-running servers or builds. Foreground commands close stdin (`/dev/null`) by default so accidental stdin reads return EOF instead of hanging; set `interactive: true` only when manual input via Terminal takeover is needed. When an OS sandbox is configured the command runs confined (writes only inside writable workspace roots and the temp dir, credential directories hidden, network off by default); the first output line says how it ran. Set `network: true` only when the command needs the network, and `sandbox: false` only when it cannot work sandboxed — both make the user approve it. Usually asks the user first.",
{
    "type": "object",
    "properties": {
        "command": { "type": "string", "description": "Shell command executed via `sh -c` in the selected workspace root" },
        "root": { "type": "string", "description": "Optional root alias in a multi-root project (defaults to the primary root)" },
        "cwd": { "type": "string", "description": "Optional working directory relative to the selected root (or `<root>/<subpath>`)" },
        "timeout_secs": { "type": "integer", "minimum": 1, "maximum": 600, "description": "Execution timeout in seconds for foreground commands (default 120, max 600)" },
        "background": { "type": "boolean", "description": "Run detached in the background and return a task_id immediately (default false)" },
        "interactive": { "type": "boolean", "description": "Keep stdin attached to the PTY for interactive input via Terminal takeover (default false; stdin reads EOF from /dev/null)" },
        "network": { "type": "boolean", "description": "Allow network access inside the sandbox (default false; needs the user's approval)" },
        "sandbox": { "type": "boolean", "description": "Set false to run outside the OS sandbox (default true; needs the user's approval)" }
    },
    "required": ["command"]
});

impl RunCommand {
    fn timeout(&self, args: &Value) -> Duration {
        args.get("timeout_secs")
            .and_then(Value::as_u64)
            .map(Duration::from_secs)
            .unwrap_or(self.ctx.commands.default_timeout)
            .min(self.ctx.commands.max_timeout)
    }
}

#[async_trait]
impl LocalTool for RunCommand {
    async fn run(&self, args: Value, ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let ws = self.ctx.workspace_set()?;
        let (target, cwd_rel) =
            ws.resolve_command_root(opt_str(&args, "root"), opt_str(&args, "cwd"))?;
        let command = str_arg(&args, "command")?;
        let sandbox = local_sandbox(&self.ctx, &ws, target, &args);
        if args
            .get("background")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            let local_root = target.backend.local_path().ok_or_else(|| {
                ToolError::Failed("background tasks are only supported on local roots".into())
            })?;
            let dir = match cwd_rel {
                Some(rel) => resolve_existing(local_root, rel)?,
                None => local_root.to_path_buf(),
            };
            let summary = self
                .ctx
                .bg_tasks
                .start(command, &dir, sandbox.as_ref())
                .await?;
            let body = json!({
                "task_id": summary.task_id,
                "pid": summary.pid,
                "status": summary.status,
                "command": summary.command,
                "sandbox": summary.sandbox,
                "root": if target.alias.is_empty() { None } else { Some(target.alias.as_str()) },
                "hint": "Background task started. Use read_background_task, list_background_tasks, or stop_background_task to inspect or stop it."
            });
            return Ok(ToolOutput::ok(
                serde_json::to_string_pretty(&body).unwrap_or_default(),
            ));
        }
        let timeout = self.timeout(&args);
        let interactive = args
            .get("interactive")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if let (Some(local_root), Some(backend), Some(session_id)) = (
            target.backend.local_path(),
            self.ctx.command_terminal.as_ref(),
            self.ctx.session_id.as_deref(),
        ) {
            let dir = match cwd_rel.filter(|s| !s.trim().is_empty()) {
                Some(rel) => {
                    let d = resolve_existing(local_root, rel)?;
                    if !d.is_dir() {
                        return Err(ToolError::InvalidArguments(format!(
                            "cwd `{rel}` is not a directory"
                        )));
                    }
                    d
                }
                None => local_root.to_path_buf(),
            };
            if let Some(res) = run_command_via_pty(
                backend.as_ref(),
                session_id,
                &target.alias,
                command,
                &dir,
                timeout,
                interactive,
                self.ctx.commands.max_output_bytes,
                sandbox.as_ref(),
                &ctx,
            )
            .await?
            {
                return Ok(append_nested_instructions(&self.ctx, target, cwd_rel, res));
            }
        }
        let res = target
            .backend
            .run_command(
                command,
                cwd_rel,
                timeout,
                self.ctx.commands.max_output_bytes,
                sandbox.as_ref(),
                ctx,
            )
            .await?;
        Ok(append_nested_instructions(&self.ctx, target, cwd_rel, res))
    }
}

/// Builds the shell script run inside a managed command PTY.
/// Non-interactive calls redirect fd 0 from `/dev/null` so accidental stdin reads
/// (e.g. `sed -n 1,120p` without a filename) get EOF immediately instead of blocking until timeout,
/// while stdout/stderr stay attached to the PTY for live output and ANSI colors.
fn pty_shell_command(command: &str, interactive: bool) -> String {
    if interactive || cfg!(windows) {
        command.to_string()
    } else {
        format!("exec </dev/null\n{command}")
    }
}

/// Runs a local foreground `run_command` via the managed Command PTY backend (#127).
/// Returns `Ok(None)` if PTY allocation fails so the caller can fall back to pipe execution.
#[allow(clippy::too_many_arguments)]
async fn run_command_via_pty(
    backend: &dyn crate::CommandTerminalBackend,
    session_id: &str,
    root_alias: &str,
    command: &str,
    dir: &Path,
    timeout: Duration,
    interactive: bool,
    max_output_bytes: usize,
    sandbox: Option<&crate::PreparedSandbox>,
    ctx: &ToolContext,
) -> Result<Option<ToolOutput>, ToolError> {
    let pty_command = pty_shell_command(command, interactive);
    let base_spec = oort_sandbox::CommandSpec::shell(&pty_command, dir);
    let wrapped = crate::sandboxing::wrap_spec(base_spec, sandbox)?;
    let pty_spec = crate::CommandPtySpec {
        session_id: session_id.to_string(),
        root: root_alias.to_string(),
        tool_call_id: if ctx.call_id.is_empty() {
            None
        } else {
            Some(ctx.call_id.clone())
        },
        command_display: command.to_string(),
        program: wrapped.spec.program.clone(),
        args: wrapped.spec.args.clone(),
        cwd: wrapped.spec.cwd.clone(),
        env: wrapped
            .spec
            .env
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
        cols: 120,
        rows: 36,
        sandbox_driver: crate::sandboxing::driver_name(sandbox),
        output_byte_limit: Some(max_output_bytes),
        origin: crate::CommandOrigin::Command,
    };
    let handle = match backend.spawn_command(pty_spec).await {
        Ok(h) => h,
        Err(e) => {
            tracing::debug!(error = %e, "command PTY spawn unavailable; falling back to pipe");
            drop(wrapped);
            return Ok(None);
        }
    };

    // Forward live PTY chunks to the inline chat tool card.
    let mut rx = handle.subscribe_chunks();
    let emit_ctx = ctx.clone();
    let forwarder = tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(bytes) => {
                    let s = String::from_utf8_lossy(&bytes);
                    emit_ctx.emit_output("stdout", &s);
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    let (exit, timed_out) = tokio::select! {
        st = handle.wait_for_exit() => (Some(st), false),
        _ = tokio::time::sleep(timeout) => {
            handle.kill();
            wrapped.spawn_cleanup();
            (None, true)
        }
        _ = ctx.cancel.cancelled() => {
            handle.kill();
            wrapped.spawn_cleanup();
            forwarder.abort();
            return Err(ToolError::Cancelled);
        }
    };

    // Let trailing PTY bytes flush into the accumulator and chat card.
    tokio::time::sleep(Duration::from_millis(30)).await;
    forwarder.abort();
    handle.release();
    drop(wrapped);

    let (mut stdout, _truncated, final_status) = handle.output(Some(max_output_bytes));
    let exit_status = exit.or(final_status);
    let aborted_by_user = exit_status.as_ref().is_some_and(|s| s.aborted_by_user);
    if aborted_by_user {
        if !stdout.is_empty() && !stdout.ends_with('\n') {
            stdout.push('\n');
        }
        stdout.push_str("[command aborted by user]");
    }
    let exit_code = exit_status.and_then(|s| s.exit_code);
    let failed = timed_out || aborted_by_user || exit_code != Some(0);
    let hint = if failed && !timed_out && !aborted_by_user {
        crate::sandboxing::block_hint(sandbox, &stdout).map(|(_, h)| h)
    } else {
        None
    };
    Ok(Some(crate::workspace_backend::command_output(
        crate::sandboxing::header(sandbox),
        exit_code,
        timed_out,
        timeout,
        stdout,
        String::new(),
        hint,
    )))
}

/// The sandbox for a call on `target` (remote roots are never wrapped locally).
fn local_sandbox(
    ctx: &BuiltinContext,
    ws: &crate::WorkspaceSet,
    target: &NamedRoot,
    args: &Value,
) -> Option<crate::PreparedSandbox> {
    if target.backend.is_remote() {
        return None;
    }
    let (network, unsandboxed) = crate::sandboxing::command_flags(args);
    crate::sandboxing::prepare(&ctx.sandbox.current(), Some(ws), network, unsandboxed)
}

/// Approval preview: the command, where it runs and for how long at most.
pub fn command_preview(args: &Value, ctx: &BuiltinContext) -> Option<Value> {
    let cmd = args.get("command")?.as_str()?;
    let opts = &ctx.commands;
    let timeout = args
        .get("timeout_secs")
        .and_then(Value::as_u64)
        .map(Duration::from_secs)
        .unwrap_or(opts.default_timeout)
        .min(opts.max_timeout);
    let background = args
        .get("background")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let (network, unsandboxed) = crate::sandboxing::command_flags(args);
    let active = ctx.sandbox.current();
    let ws = ctx.workspace_set().ok();
    let prepared = crate::sandboxing::prepare(&active, ws.as_deref(), network, unsandboxed);
    let sandbox = crate::sandboxing::preview(prepared.as_ref(), &active);
    let (root_alias, cwd_display, ssh_host) = match ctx.workspace_set().ok().and_then(|ws| {
        ws.resolve_command_root(opt_str(args, "root"), opt_str(args, "cwd"))
            .ok()
            .map(|(t, rel)| {
                let base = t.backend.root_display();
                let full = match rel {
                    Some(r) => format!("{base}/{r}"),
                    None => base,
                };
                let alias = (!t.alias.is_empty()).then(|| t.alias.clone());
                (alias, Some(full), t.backend.remote_host())
            })
    }) {
        Some(found) => found,
        None => (
            None,
            ctx.workspace_root.as_ref().map(|p| p.display().to_string()),
            None,
        ),
    };
    // Remote commands are never wrapped by the local OS sandbox.
    let sandbox = if ssh_host.is_some() {
        Value::Null
    } else {
        sandbox
    };
    Some(json!({
        "kind": "command",
        "command": cmd,
        "root": root_alias,
        "cwd": cwd_display,
        "timeout_secs": timeout.as_secs(),
        "background": background,
        "sandbox": sandbox,
        "ssh_host": ssh_host,
    }))
}

pub(super) fn add(ex: LocalToolExecutor, ctx: &BuiltinContext) -> LocalToolExecutor {
    ex.with_tool(Arc::new(ReadFile { ctx: ctx.clone() }))
        .with_tool(Arc::new(SearchInFile { ctx: ctx.clone() }))
        .with_tool(Arc::new(WriteFile { ctx: ctx.clone() }))
        .with_tool(Arc::new(EditFile { ctx: ctx.clone() }))
        .with_tool(Arc::new(RunCommand { ctx: ctx.clone() }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct RecordingHandle;

    #[async_trait]
    impl crate::ManagedCommandHandle for RecordingHandle {
        fn term_id(&self) -> &str {
            "term_test"
        }

        fn subscribe_chunks(&self) -> tokio::sync::broadcast::Receiver<Vec<u8>> {
            let (_tx, rx) = tokio::sync::broadcast::channel(1);
            rx
        }

        fn output(
            &self,
            _byte_limit: Option<usize>,
        ) -> (String, bool, Option<crate::CommandExitStatus>) {
            (
                String::new(),
                false,
                Some(crate::CommandExitStatus {
                    exit_code: Some(0),
                    signal: None,
                    aborted_by_user: false,
                }),
            )
        }

        async fn wait_for_exit(&self) -> crate::CommandExitStatus {
            crate::CommandExitStatus {
                exit_code: Some(0),
                signal: None,
                aborted_by_user: false,
            }
        }

        fn kill(&self) {}

        fn release(&self) {}
    }

    struct RecordingBackend {
        specs: Mutex<Vec<crate::CommandPtySpec>>,
    }

    #[async_trait]
    impl crate::CommandTerminalBackend for RecordingBackend {
        async fn spawn_command(
            &self,
            spec: crate::CommandPtySpec,
        ) -> Result<Arc<dyn crate::ManagedCommandHandle>, ToolError> {
            self.specs.lock().unwrap().push(spec);
            Ok(Arc::new(RecordingHandle))
        }
    }

    #[test]
    fn pty_shell_command_closes_stdin_unless_interactive() {
        assert_eq!(pty_shell_command("sed -n 1,120p", true), "sed -n 1,120p");
        #[cfg(not(windows))]
        assert_eq!(
            pty_shell_command("sed -n 1,120p", false),
            "exec </dev/null\nsed -n 1,120p"
        );
    }

    #[tokio::test]
    async fn run_command_via_pty_keeps_display_clean_and_wraps_non_interactive() {
        let backend = RecordingBackend {
            specs: Mutex::new(Vec::new()),
        };
        let dir = std::env::temp_dir();
        let ctx = ToolContext::new("c1", tokio_util::sync::CancellationToken::new());

        let _ = run_command_via_pty(
            &backend,
            "s1",
            "",
            "sed -n 1,120p",
            &dir,
            Duration::from_secs(5),
            false,
            1024,
            None,
            &ctx,
        )
        .await
        .unwrap();

        let _ = run_command_via_pty(
            &backend,
            "s1",
            "",
            "sed -n 1,120p",
            &dir,
            Duration::from_secs(5),
            true,
            1024,
            None,
            &ctx,
        )
        .await
        .unwrap();

        let specs = backend.specs.lock().unwrap();
        assert_eq!(specs.len(), 2);
        assert_eq!(specs[0].command_display, "sed -n 1,120p");
        assert_eq!(specs[1].command_display, "sed -n 1,120p");
        #[cfg(not(windows))]
        assert_eq!(specs[0].args, vec!["-c", "exec </dev/null\nsed -n 1,120p"]);
        #[cfg(not(windows))]
        assert_eq!(specs[1].args, vec!["-c", "sed -n 1,120p"]);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn non_interactive_wrapper_returns_eof_and_preserves_pipes_and_heredocs() {
        let sed_eof = tokio::time::timeout(
            Duration::from_secs(2),
            tokio::process::Command::new("sh")
                .args(["-c", &pty_shell_command("sed -n 1,120p", false)])
                .stdin(std::process::Stdio::piped())
                .output(),
        )
        .await
        .expect("sed must not block waiting for stdin")
        .unwrap();
        assert!(sed_eof.status.success());
        assert!(sed_eof.stdout.is_empty());

        for (script, expected) in [
            ("echo hi | sed -n 1p", "hi\n"),
            ("# leading comment\necho ok", "ok\n"),
            ("cat <<'EOF'\nheredoc\nEOF", "heredoc\n"),
        ] {
            let out = tokio::process::Command::new("sh")
                .args(["-c", &pty_shell_command(script, false)])
                .output()
                .await
                .unwrap();
            assert!(out.status.success(), "{script}");
            assert_eq!(String::from_utf8_lossy(&out.stdout), expected, "{script}");
        }
    }
}
