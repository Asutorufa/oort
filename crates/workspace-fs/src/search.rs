use std::io::Read;
use std::path::{Path, PathBuf};

use globset::{GlobBuilder, GlobMatcher};
use ignore::WalkBuilder;
use tokio_util::sync::CancellationToken;

use crate::{FsError, MAX_FILE_INDEX_BYTES, MAX_OUTPUT_BYTES, resolve_existing};

/// A matcher for paths below a directory.
pub fn glob_matcher(pattern: &str) -> Result<GlobMatcher, FsError> {
    let pattern = pattern.strip_prefix("./").unwrap_or(pattern);
    if pattern.starts_with('/') || pattern.split('/').any(|s| s == "..") {
        return Err(FsError::Invalid(format!(
            "glob `{pattern}` must be relative and may not contain `..`"
        )));
    }
    GlobBuilder::new(pattern)
        .literal_separator(true)
        .build()
        .map(|g| g.compile_matcher())
        .map_err(|e| FsError::Invalid(format!("invalid glob: {e}")))
}

fn start_dir(root: &Path, rel: Option<&str>) -> Result<PathBuf, FsError> {
    let rel = rel.filter(|s| !s.trim().is_empty()).unwrap_or(".");
    let start = resolve_existing(root, rel)?;
    let inside = start.strip_prefix(root).unwrap_or(&start);
    if inside.components().any(|c| c.as_os_str() == ".git") {
        return Err(FsError::Invalid(format!("{rel}: .git is not searched")));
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

/// `path` inside `root` with `/` separators, after an optional `prefix/`.
pub fn display_rel(root: &Path, path: &Path, prefix: Option<&str>) -> String {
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

/// What to search for.
#[derive(Debug, Clone)]
pub struct GrepQuery {
    pub pattern: String,
    /// File or directory, relative to the root; the whole root without one.
    pub path: Option<String>,
    /// Glob of the files to search: a bare one matches file names.
    pub include: Option<String>,
    pub literal: bool,
    pub case_sensitive: bool,
    pub context_lines: usize,
    pub max_matches: usize,
}

/// Result of a [`grep`].
#[derive(Debug, Clone, Default)]
pub struct GrepResult {
    pub output: String,
    pub matches: usize,
    pub more: bool,
    pub partial: usize,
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
                if self.out.len() >= MAX_OUTPUT_BYTES {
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

/// Files below `path` that match `pattern`, sorted, relative to `root` (behind `prefix`).
/// Blocks: call it on a blocking thread.
pub fn glob(
    root: &Path,
    pattern: &str,
    path: Option<&str>,
    prefix: Option<&str>,
    cancel: &CancellationToken,
) -> Result<Vec<String>, FsError> {
    let matcher = glob_matcher(pattern)?;
    let mut found = files(root, path, prefix, usize::MAX, cancel, |r| {
        matcher.is_match(r)
    })?;
    found.sort();
    Ok(found)
}

/// At most `limit` files below `path`, relative to `root`. Blocks like [`glob`].
pub fn list_files(
    root: &Path,
    path: Option<&str>,
    limit: usize,
    cancel: &CancellationToken,
) -> Result<Vec<String>, FsError> {
    files(root, path, None, limit, cancel, |_| true)
}

fn files(
    root: &Path,
    path: Option<&str>,
    prefix: Option<&str>,
    limit: usize,
    cancel: &CancellationToken,
    keep: impl Fn(&Path) -> bool,
) -> Result<Vec<String>, FsError> {
    let start = start_dir(root, path)?;
    if !start.is_dir() {
        return Err(FsError::Invalid("`path` must be a directory".into()));
    }
    let mut found = Vec::new();
    for p in walk(&start) {
        if cancel.is_cancelled() {
            return Err(FsError::Cancelled);
        }
        if found.len() >= limit {
            break;
        }
        if p.strip_prefix(&start).is_ok_and(&keep) {
            found.push(display_rel(root, &p, prefix));
        }
    }
    Ok(found)
}

/// Searches file contents. `root` must be canonical; blocks like [`glob`].
pub fn grep(
    root: &Path,
    req: &GrepQuery,
    prefix: Option<&str>,
    cancel: &CancellationToken,
) -> Result<GrepResult, FsError> {
    let source = if req.literal {
        regex::escape(&req.pattern)
    } else {
        req.pattern.clone()
    };
    let re = regex::RegexBuilder::new(&source)
        .case_insensitive(!req.case_sensitive)
        .build()
        .map_err(|e| FsError::Invalid(format!("invalid regex `{}`: {e}", req.pattern)))?;
    let by_name = req.include.as_deref().is_some_and(|g| !g.contains('/'));
    let include = req.include.as_deref().map(glob_matcher).transpose()?;
    let start = start_dir(root, req.path.as_deref())?;
    let mut search = SearchAcc {
        re,
        context: req.context_lines,
        max: req.max_matches,
        out: String::new(),
        matches: 0,
        more: false,
        partial: 0,
    };
    let single = start.is_file();
    let base = match start.parent() {
        Some(parent) if single => parent,
        _ => start.as_path(),
    };
    for path in walk(&start) {
        if cancel.is_cancelled() {
            return Err(FsError::Cancelled);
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
        let name = display_rel(root, &path, prefix);
        match search.file(&path, &name) {
            Ok(false) if single => {
                return Err(FsError::Failed(format!("{name} looks like a binary file")));
            }
            Err(e) if single => return Err(FsError::Failed(format!("{name}: {e}"))),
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
}
