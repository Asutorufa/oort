//! `glob` and `grep_files`: read-only discovery and text search under `workspace_root`.
//!
//! The walk honors `.gitignore` / `.ignore`, never enters `.git` and neither follows nor reports
//! symbolic links, so nothing outside the root is reached. A `path` the model names itself is
//! resolved like `read_file`'s and searched even when an ignore rule covers it.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use globset::{GlobBuilder, GlobMatcher};
use ignore::WalkBuilder;
use oort_agent::{LocalTool, LocalToolExecutor, ToolContext, ToolError, ToolOutput};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::workspace::{MAX_FILE_INDEX_BYTES, resolve_existing, root};
use super::{BuiltinContext, MAX_RAW_OUTPUT_BYTES, opt_str, str_arg, tool_def};

const DEFAULT_MAX_RESULTS: u64 = 200;
const HARD_MAX_RESULTS: u64 = 5000;
const DEFAULT_MAX_MATCHES: u64 = 100;
const HARD_MAX_MATCHES: u64 = 1000;
const MAX_CONTEXT_LINES: u64 = 5;

/// An optional integer argument, kept within `1..=max`.
fn limit_arg(args: &Value, key: &str, default: u64, max: u64) -> usize {
    args.get(key)
        .and_then(Value::as_u64)
        .unwrap_or(default)
        .clamp(1, max) as usize
}

/// Where a search starts: `path` inside the root, or the root itself.
fn start_dir(root: &Path, args: &Value) -> Result<PathBuf, ToolError> {
    let rel = opt_str(args, "path").unwrap_or(".");
    let start = resolve_existing(root, rel)?;
    let inside = start.strip_prefix(root).unwrap_or(&start);
    if inside.components().any(|c| c.as_os_str() == ".git") {
        return Err(ToolError::InvalidArguments(format!(
            "{rel}: .git is not searched"
        )));
    }
    Ok(start)
}

/// `*` and `?` stay inside one path segment; `**` crosses them.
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

/// The regular files under `start` (or `start` itself), each directory in name order.
fn walk(start: &Path) -> impl Iterator<Item = PathBuf> {
    // Inside a repository, ignore rules stop at its top like git's; elsewhere `.gitignore`
    // files still count.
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

fn display(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .into_owned()
}

/// Runs a walk off the async threads, so read-only calls really run side by side.
async fn blocking<F>(ctx: ToolContext, f: F) -> Result<ToolOutput, ToolError>
where
    F: FnOnce(&CancellationToken) -> Result<String, ToolError> + Send + 'static,
{
    let cancel = ctx.cancel.clone();
    tokio::task::spawn_blocking(move || f(&cancel))
        .await
        .map_err(|e| ToolError::Failed(e.to_string()))?
        .map(ToolOutput::ok)
}

// ----- glob ----------------------------------------------------------------------------------

pub struct Glob {
    ctx: BuiltinContext,
}

tool_def!(Glob, "glob", true,
"Find files in the workspace by glob pattern (e.g. `crates/**/src/*.rs`, `web/src/**/*.{ts,tsx}`). `*` stays within one directory, `**` spans any depth. Returns workspace-relative paths in path order. Skips `.git`, symbolic links and files ignored by .gitignore.",
{
    "type": "object",
    "properties": {
        "pattern": { "type": "string", "description": "glob pattern, relative to `path`" },
        "path": { "type": "string", "description": "directory to search, relative to the workspace root (default: the root)" },
        "max_results": { "type": "integer", "minimum": 1, "maximum": 5000, "description": "maximum number of paths to return (default 200)" }
    },
    "required": ["pattern"]
});

#[async_trait]
impl LocalTool for Glob {
    async fn run(&self, args: Value, ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let root = root(&self.ctx)?.to_path_buf();
        let pattern = str_arg(&args, "pattern")?.to_string();
        let matcher = glob_matcher(&pattern)?;
        let start = start_dir(&root, &args)?;
        if !start.is_dir() {
            return Err(ToolError::InvalidArguments(
                "`path` must be a directory".into(),
            ));
        }
        let max = limit_arg(&args, "max_results", DEFAULT_MAX_RESULTS, HARD_MAX_RESULTS);
        blocking(ctx, move |cancel| {
            let mut found = Vec::new();
            for path in walk(&start) {
                if cancel.is_cancelled() {
                    return Err(ToolError::Cancelled);
                }
                if path.strip_prefix(&start).is_ok_and(|p| matcher.is_match(p)) {
                    found.push(display(&root, &path));
                }
            }
            if found.is_empty() {
                return Ok(format!("[No files match `{pattern}`]"));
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
            Ok(out)
        })
        .await
    }
}

// ----- grep_files ----------------------------------------------------------------------------

pub struct GrepFiles {
    ctx: BuiltinContext,
}

tool_def!(GrepFiles, "grep_files", true,
"Search the contents of workspace files with a regular expression (or a literal string with `literal`). Returns `file:line: content`; context lines are `file-line- content`. Skips `.git`, binary files, symbolic links and files ignored by .gitignore.",
{
    "type": "object",
    "properties": {
        "pattern": { "type": "string", "description": "regular expression, matched line by line" },
        "path": { "type": "string", "description": "directory or file to search, relative to the workspace root (default: the root)" },
        "include": { "type": "string", "description": "only search files matching this glob; without `/` it matches the file name (`*.rs`), otherwise the path relative to `path`" },
        "literal": { "type": "boolean", "description": "treat `pattern` as plain text (default false)" },
        "case_sensitive": { "type": "boolean", "description": "default true" },
        "context_lines": { "type": "integer", "minimum": 0, "maximum": 5, "description": "context lines before and after each match (default 0)" },
        "max_matches": { "type": "integer", "minimum": 1, "maximum": 1000, "description": "maximum number of matching lines to return (default 100)" }
    },
    "required": ["pattern"]
});

struct Search {
    re: regex::Regex,
    context: usize,
    max: usize,
    out: String,
    matches: usize,
    /// Set when a match did not fit under the limits.
    more: bool,
    /// Files searched only up to [`MAX_FILE_INDEX_BYTES`].
    partial: usize,
}

impl Search {
    /// Appends the matches of one file. `Ok(false)` means it is binary.
    fn file(&mut self, path: &Path, name: &str) -> std::io::Result<bool> {
        let mut open = std::fs::File::options();
        open.read(true);
        // A file swapped for a link after the walk saw it must not be followed.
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

        // The next line of this file that has not been printed.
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
                // A later match inside this window is still marked as a match.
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

    fn finish(self, pattern: &str) -> String {
        let mut out = self.out;
        if self.matches == 0 {
            out = format!("[No matches for `{pattern}`]\n");
        }
        if self.more {
            out.push_str(&format!(
                "[Stopped after {} matching line(s); more exist. Increase max_matches or narrow the search.]\n",
                self.matches
            ));
        }
        if self.partial > 0 {
            out.push_str(&format!(
                "[{} large file(s) were searched only in their first {} MiB]\n",
                self.partial,
                MAX_FILE_INDEX_BYTES / (1024 * 1024)
            ));
        }
        out
    }
}

#[async_trait]
impl LocalTool for GrepFiles {
    async fn run(&self, args: Value, ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let root = root(&self.ctx)?.to_path_buf();
        let pattern = str_arg(&args, "pattern")?.to_string();
        if pattern.is_empty() {
            return Err(ToolError::InvalidArguments(
                "`pattern` must not be empty".into(),
            ));
        }
        let flag =
            |key: &str, default: bool| args.get(key).and_then(Value::as_bool).unwrap_or(default);
        let source = if flag("literal", false) {
            regex::escape(&pattern)
        } else {
            pattern.clone()
        };
        let re = regex::RegexBuilder::new(&source)
            .case_insensitive(!flag("case_sensitive", true))
            .build()
            .map_err(|e| ToolError::InvalidArguments(format!("invalid regex `{pattern}`: {e}")))?;
        let include = opt_str(&args, "include");
        let by_name = include.is_some_and(|g| !g.contains('/'));
        let include = include.map(glob_matcher).transpose()?;
        let start = start_dir(&root, &args)?;
        let mut search = Search {
            re,
            context: args
                .get("context_lines")
                .and_then(Value::as_u64)
                .unwrap_or(0)
                .min(MAX_CONTEXT_LINES) as usize,
            max: limit_arg(&args, "max_matches", DEFAULT_MAX_MATCHES, HARD_MAX_MATCHES),
            out: String::new(),
            matches: 0,
            more: false,
            partial: 0,
        };

        blocking(ctx, move |cancel| {
            // A single named file has no directory to be relative to but its parent.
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
                let name = display(&root, &path);
                match search.file(&path, &name) {
                    Ok(false) if single => {
                        return Err(ToolError::Failed(format!(
                            "{name} looks like a binary file"
                        )));
                    }
                    Err(e) if single => return Err(ToolError::Failed(format!("{name}: {e}"))),
                    // One unreadable file does not fail a search over many.
                    _ => {}
                }
                if search.more {
                    break;
                }
            }
            Ok(search.finish(&pattern))
        })
        .await
    }
}

pub(super) fn add(ex: LocalToolExecutor, ctx: &BuiltinContext) -> LocalToolExecutor {
    ex.with_tool(Arc::new(Glob { ctx: ctx.clone() }))
        .with_tool(Arc::new(GrepFiles { ctx: ctx.clone() }))
}
