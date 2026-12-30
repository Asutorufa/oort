//! File tools of the workspace (`read_file`, `search_in_file`, `write_file`, `edit_file`),
//! dispatched through [`crate::WorkspaceSet`] and [`crate::WorkspaceBackend`].
//!
//! Every path is resolved against the target root and re-checked after resolving symlinks,
//! so `..`, absolute paths and links pointing outside are rejected. Writes never follow a
//! symlink and are rejected on `read_only` roots.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use oort_agent::{LocalTool, LocalToolExecutor, ToolContext, ToolError, ToolOutput};
use serde_json::{Value, json};

use crate::workspace_backend::{NamedRoot, PlannedFileChange, TextEdit, fs_error};

use super::{BuiltinContext, MAX_RAW_OUTPUT_BYTES, opt_str, str_arg, tool_def};

pub(crate) use oort_workspace_fs::MAX_FILE_INDEX_BYTES;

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

/// See [`oort_workspace_fs::resolve_existing`].
pub fn resolve_existing(root: &Path, rel: &str) -> Result<PathBuf, ToolError> {
    oort_workspace_fs::resolve_existing(root, rel).map_err(fs_error)
}

/// See [`oort_workspace_fs::resolve_for_write`].
pub fn resolve_for_write(root: &Path, rel: &str) -> Result<PathBuf, ToolError> {
    oort_workspace_fs::resolve_for_write(root, rel).map_err(fs_error)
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
pub(super) fn append_nested_instructions(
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
        v[host.field()] = json!(host.name());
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

pub(super) fn add(ex: LocalToolExecutor, ctx: &BuiltinContext) -> LocalToolExecutor {
    ex.with_tool(Arc::new(ReadFile { ctx: ctx.clone() }))
        .with_tool(Arc::new(SearchInFile { ctx: ctx.clone() }))
        .with_tool(Arc::new(WriteFile { ctx: ctx.clone() }))
        .with_tool(Arc::new(EditFile { ctx: ctx.clone() }))
        .with_tool(Arc::new(super::run_command::RunCommand {
            ctx: ctx.clone(),
        }))
}
