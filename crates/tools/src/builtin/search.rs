//! `glob` and `grep_files`: read-only discovery and text search across all attached workspace roots.

use std::sync::Arc;

use async_trait::async_trait;
use oort_agent::{LocalTool, LocalToolExecutor, ToolContext, ToolError, ToolOutput};
use serde_json::Value;

use crate::workspace_backend::GrepRequest;

use super::workspace::MAX_FILE_INDEX_BYTES;
use super::{BuiltinContext, opt_str, str_arg, tool_def};

const DEFAULT_MAX_RESULTS: u64 = 200;
const HARD_MAX_RESULTS: u64 = 5000;
const DEFAULT_MAX_MATCHES: u64 = 100;
const HARD_MAX_MATCHES: u64 = 1000;
const MAX_CONTEXT_LINES: u64 = 5;

fn limit_arg(args: &Value, key: &str, default: u64, max: u64) -> usize {
    args.get(key)
        .and_then(Value::as_u64)
        .unwrap_or(default)
        .clamp(1, max) as usize
}

// ----- glob ----------------------------------------------------------------------------------

pub struct Glob {
    ctx: BuiltinContext,
}

tool_def!(Glob, "glob", true,
"Find files in the workspace by glob pattern (e.g. `crates/**/src/*.rs`, `web/src/**/*.{ts,tsx}`). In multi-root projects, searches all attached roots (prefixing `<root>/`) unless `root` or a prefixed `path` is given.",
{
    "type": "object",
    "properties": {
        "pattern": { "type": "string", "description": "glob pattern, relative to `path`" },
        "path": { "type": "string", "description": "directory to search, relative to the workspace root (or `<root>/<subpath>`)" },
        "root": { "type": "string", "description": "optional root alias in a multi-root project" },
        "max_results": { "type": "integer", "minimum": 1, "maximum": 5000, "description": "maximum number of paths to return (default 200)" }
    },
    "required": ["pattern"]
});

#[async_trait]
impl LocalTool for Glob {
    async fn run(&self, args: Value, ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let ws = self.ctx.workspace_set()?;
        let pattern = str_arg(&args, "pattern")?;
        let explicit_root = opt_str(&args, "root");
        let raw_path = opt_str(&args, "path");
        let max = limit_arg(&args, "max_results", DEFAULT_MAX_RESULTS, HARD_MAX_RESULTS);
        let multi = ws.is_multi_root();

        let mut found = Vec::new();
        if !multi || explicit_root.is_some() || raw_path.is_some() {
            let (target, rel) = match raw_path {
                Some(p) => {
                    let (t, r) = ws.resolve_target(explicit_root, p)?;
                    (t, Some(r))
                }
                None => {
                    let (t, _) = ws.resolve_target(explicit_root, ".")?;
                    (t, None)
                }
            };
            let prefix = multi.then_some(target.alias.as_str());
            found = target
                .backend
                .glob(pattern, rel, prefix, ctx.cancel.clone())
                .await?;
        } else {
            for target in ws.roots() {
                if ctx.cancel.is_cancelled() {
                    return Err(ToolError::Cancelled);
                }
                let prefix = Some(target.alias.as_str());
                let mut part = target
                    .backend
                    .glob(pattern, None, prefix, ctx.cancel.clone())
                    .await?;
                found.append(&mut part);
            }
        }

        if found.is_empty() {
            return Ok(ToolOutput::ok(format!("[No files match `{pattern}`]")));
        }
        found.sort();
        let total = found.len();
        found.truncate(max);
        let mut out = found.join("\n");
        if total > found.len() {
            out.push_str(&format!(
                "\n[... {} more file(s) omitted; increase max_results or narrow the pattern]",
                total - found.len()
            ));
        }
        Ok(ToolOutput::ok(out))
    }
}

// ----- grep_files ----------------------------------------------------------------------------

pub struct GrepFiles {
    ctx: BuiltinContext,
}

tool_def!(GrepFiles, "grep_files", true,
"Search the contents of workspace files with a regular expression (or a literal string with `literal`). In multi-root projects, searches all attached roots (prefixing `<root>/`) unless `root` or a prefixed `path` is given.",
{
    "type": "object",
    "properties": {
        "pattern": { "type": "string", "description": "regular expression, matched line by line" },
        "path": { "type": "string", "description": "directory or file to search, relative to the workspace root (or `<root>/<subpath>`)" },
        "root": { "type": "string", "description": "optional root alias in a multi-root project" },
        "include": { "type": "string", "description": "only search files matching this glob; without `/` it matches the file name (`*.rs`), otherwise the path relative to `path`" },
        "literal": { "type": "boolean", "description": "treat `pattern` as plain text (default false)" },
        "case_sensitive": { "type": "boolean", "description": "default true" },
        "context_lines": { "type": "integer", "minimum": 0, "maximum": 5, "description": "context lines before and after each match (default 0)" },
        "max_matches": { "type": "integer", "minimum": 1, "maximum": 1000, "description": "maximum number of matching lines to return (default 100)" }
    },
    "required": ["pattern"]
});

#[async_trait]
impl LocalTool for GrepFiles {
    async fn run(&self, args: Value, ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let ws = self.ctx.workspace_set()?;
        let pattern = str_arg(&args, "pattern")?.to_string();
        if pattern.is_empty() {
            return Err(ToolError::InvalidArguments(
                "`pattern` must not be empty".into(),
            ));
        }
        let flag =
            |key: &str, default: bool| args.get(key).and_then(Value::as_bool).unwrap_or(default);
        let literal = flag("literal", false);
        let case_sensitive = flag("case_sensitive", true);
        let include = opt_str(&args, "include").map(str::to_string);
        let context_lines = args
            .get("context_lines")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            .min(MAX_CONTEXT_LINES) as usize;
        let max_matches = limit_arg(&args, "max_matches", DEFAULT_MAX_MATCHES, HARD_MAX_MATCHES);
        let explicit_root = opt_str(&args, "root");
        let raw_path = opt_str(&args, "path");
        let multi = ws.is_multi_root();

        let mut combined_out = String::new();
        let mut total_matches = 0usize;
        let mut more = false;
        let mut partial = 0usize;

        if !multi || explicit_root.is_some() || raw_path.is_some() {
            let (target, rel) = match raw_path {
                Some(p) => {
                    let (t, r) = ws.resolve_target(explicit_root, p)?;
                    (t, Some(r.to_string()))
                }
                None => {
                    let (t, _) = ws.resolve_target(explicit_root, ".")?;
                    (t, None)
                }
            };
            let prefix = multi.then_some(target.alias.as_str());
            let res = target
                .backend
                .grep(
                    GrepRequest {
                        pattern: pattern.clone(),
                        path: rel,
                        include,
                        literal,
                        case_sensitive,
                        context_lines,
                        max_matches,
                    },
                    prefix,
                    ctx.cancel.clone(),
                )
                .await?;
            combined_out = res.output;
            total_matches = res.matches;
            more = res.more;
            partial = res.partial;
        } else {
            for target in ws.roots() {
                if ctx.cancel.is_cancelled() {
                    return Err(ToolError::Cancelled);
                }
                let remaining = max_matches.saturating_sub(total_matches);
                if remaining == 0 {
                    more = true;
                    break;
                }
                let res = target
                    .backend
                    .grep(
                        GrepRequest {
                            pattern: pattern.clone(),
                            path: None,
                            include: include.clone(),
                            literal,
                            case_sensitive,
                            context_lines,
                            max_matches: remaining,
                        },
                        Some(target.alias.as_str()),
                        ctx.cancel.clone(),
                    )
                    .await?;
                combined_out.push_str(&res.output);
                total_matches += res.matches;
                partial += res.partial;
                if res.more {
                    more = true;
                    break;
                }
            }
        }

        if total_matches == 0 {
            combined_out = format!("[No matches for `{pattern}`]\n");
        }
        if more {
            combined_out.push_str(&format!(
                "[Stopped after {} matching line(s); more exist. Increase max_matches or narrow the search.]\n",
                total_matches
            ));
        }
        if partial > 0 {
            combined_out.push_str(&format!(
                "[{} large file(s) were searched only in their first {} MiB]\n",
                partial,
                MAX_FILE_INDEX_BYTES / (1024 * 1024)
            ));
        }
        Ok(ToolOutput::ok(combined_out))
    }
}

pub(super) fn add(ex: LocalToolExecutor, ctx: &BuiltinContext) -> LocalToolExecutor {
    ex.with_tool(Arc::new(Glob { ctx: ctx.clone() }))
        .with_tool(Arc::new(GrepFiles { ctx: ctx.clone() }))
}
