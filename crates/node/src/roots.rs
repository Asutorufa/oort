//! What this node lets the server touch. Every request passes through here, whatever the
//! server claims to have checked.

use std::path::{Component, Path, PathBuf};

use oort_node_proto::{Capabilities, Capability, ErrorCode, RemoteError};
use oort_workspace_fs::{self as fs, FsError};

use crate::config::home_dir;

#[derive(Debug, Clone)]
pub struct Policy {
    /// Canonical, without duplicates; never empty.
    roots: Vec<PathBuf>,
    pub read_only: bool,
    /// Commands, terminals and external agents.
    pub exec: bool,
}

pub fn denied(m: impl Into<String>) -> RemoteError {
    RemoteError::new(ErrorCode::Denied, m)
}

pub fn fs_error(e: FsError) -> RemoteError {
    match e {
        FsError::Invalid(m) => RemoteError::new(ErrorCode::InvalidArguments, m),
        FsError::NotFound(m) => RemoteError::new(ErrorCode::NotFound, m),
        FsError::Failed(m) => RemoteError::failed(m),
        FsError::Cancelled => RemoteError::new(ErrorCode::Cancelled, "cancelled"),
    }
}

pub fn io_error(what: &str, e: &std::io::Error) -> RemoteError {
    use std::io::ErrorKind;
    let code = match e.kind() {
        ErrorKind::NotFound => ErrorCode::NotFound,
        ErrorKind::AlreadyExists => ErrorCode::AlreadyExists,
        _ => ErrorCode::Failed,
    };
    RemoteError::new(code, format!("{what}: {e}"))
}

impl Policy {
    /// Exposes `roots`, or the current directory without any.
    pub fn new(roots: &[PathBuf], read_only: bool, no_exec: bool) -> Result<Self, String> {
        let cwd = [PathBuf::from(".")];
        let mut out: Vec<PathBuf> = Vec::new();
        for r in if roots.is_empty() { &cwd } else { roots } {
            let dir = expand_home(r)
                .canonicalize()
                .map_err(|e| format!("--root {}: {e}", r.display()))?;
            if !dir.is_dir() {
                return Err(format!("--root {}: not a directory", r.display()));
            }
            if !out.contains(&dir) {
                out.push(dir);
            }
        }
        Ok(Self {
            roots: out,
            read_only,
            exec: !read_only && !no_exec,
        })
    }

    pub fn declared(&self) -> Vec<String> {
        self.roots.iter().map(|r| display(r)).collect()
    }

    pub fn default_root(&self) -> &Path {
        &self.roots[0]
    }

    pub fn describe(&self) -> String {
        let access = match (self.read_only, self.exec) {
            (true, _) => "read-only",
            (_, false) => "files only, no commands",
            _ => "read, write and run commands as this user",
        };
        format!("{} ({access})", self.declared().join(", "))
    }

    pub fn capabilities(&self) -> Capabilities {
        Capability::ALL
            .into_iter()
            .filter(|c| match c {
                Capability::Files | Capability::Search => true,
                Capability::Git => crate::git::available(),
                Capability::Exec | Capability::Pty | Capability::StdioProxy => self.exec,
            })
            .collect()
    }

    pub fn check_exec(&self) -> Result<(), RemoteError> {
        if self.exec {
            return Ok(());
        }
        Err(denied(if self.read_only {
            "this node is read-only (--read-only): no commands"
        } else {
            "this node does not run commands (--no-exec)"
        }))
    }

    pub fn check_write(&self) -> Result<(), RemoteError> {
        if self.read_only {
            return Err(denied(
                "this node is read-only (--read-only); writes are not permitted",
            ));
        }
        Ok(())
    }

    /// Whether a path that need not exist is written like one inside a declared root.
    pub fn mentions(&self, path: &Path) -> bool {
        !path.components().any(|c| c == Component::ParentDir)
            && self
                .roots
                .iter()
                .any(|r| path.starts_with(r) || path.starts_with(plain(r)))
    }

    /// The canonical form of a directory inside a declared root.
    pub fn root(&self, path: &str) -> Result<PathBuf, RemoteError> {
        let given = expand_home(Path::new(path.trim()));
        if !given.is_absolute() {
            return Err(RemoteError::new(
                ErrorCode::InvalidArguments,
                format!("`{path}` is not an absolute path"),
            ));
        }
        let outside = || {
            denied(format!(
                "`{path}` is outside the directories this node exposes ({})",
                self.declared().join(", ")
            ))
        };
        let dir = given.canonicalize().map_err(|e| {
            if self.mentions(&given) {
                io_error(path, &e)
            } else {
                outside()
            }
        })?;
        if !self.roots.iter().any(|r| dir.starts_with(r)) {
            return Err(outside());
        }
        if !dir.is_dir() {
            return Err(RemoteError::new(
                ErrorCode::InvalidArguments,
                format!("`{path}` is not a directory"),
            ));
        }
        Ok(dir)
    }

    /// Whether `dir` is where browsing upwards has to stop.
    pub fn is_top(&self, dir: &Path) -> bool {
        dir.parent()
            .is_none_or(|p| !self.roots.iter().any(|r| p.starts_with(r)))
    }

    pub fn existing(&self, root: &Path, rel: &str) -> Result<PathBuf, RemoteError> {
        fs::resolve_existing(root, or_dot(rel)).map_err(fs_error)
    }

    /// Where a new or replaced file goes.
    pub fn writable(&self, root: &Path, rel: &str) -> Result<PathBuf, RemoteError> {
        self.check_write()?;
        let path = fs::resolve_for_write(root, rel).map_err(fs_error)?;
        self.check_git_dir(&path, rel)?;
        Ok(path)
    }

    /// An existing entry to rename or delete: the link itself, not what it points to.
    pub fn entry(&self, root: &Path, rel: &str) -> Result<PathBuf, RemoteError> {
        self.check_write()?;
        let as_path = Path::new(rel);
        let name = match as_path.components().next_back() {
            Some(Component::Normal(n)) => n,
            _ => {
                return Err(RemoteError::new(
                    ErrorCode::InvalidArguments,
                    format!("`{rel}` is not a file or directory inside the workspace"),
                ));
            }
        };
        let parent = as_path.parent().unwrap_or(Path::new(""));
        let parent = self.existing(root, &parent.to_string_lossy())?;
        let path = parent.join(name);
        path.symlink_metadata().map_err(|e| io_error(rel, &e))?;
        if self.roots.iter().any(|r| r.starts_with(&path)) {
            return Err(denied(format!("`{rel}` is a directory this node exposes")));
        }
        self.check_git_dir(&path, rel)?;
        Ok(path)
    }

    /// Without commands, git's own files are off limits: its configuration and hooks name
    /// programs that a later `git status` would start.
    fn check_git_dir(&self, path: &Path, rel: &str) -> Result<(), RemoteError> {
        if !self.exec && path.components().any(|c| is_git_name(&c)) {
            return Err(denied(format!(
                "`{rel}`: git's own files cannot be changed on a node that does not run commands"
            )));
        }
        Ok(())
    }
}

/// `.git` as any common file system would find it.
fn is_git_name(c: &Component<'_>) -> bool {
    let Component::Normal(n) = c else {
        return false;
    };
    let n = n.to_string_lossy().to_lowercase();
    // Windows ignores trailing dots and spaces and has alternate streams; macOS ignores some
    // invisible characters.
    let n: String = n
        .split(':')
        .next()
        .unwrap_or_default()
        .chars()
        .filter(|c| c.is_ascii())
        .collect();
    let n = n.trim_end_matches(['.', ' ']);
    n == ".git" || n.starts_with("git~")
}

pub fn or_dot(rel: &str) -> &str {
    if rel.trim().is_empty() { "." } else { rel }
}

/// `~` and `~/…` in terms of the home directory.
fn expand_home(p: &Path) -> PathBuf {
    match (p.strip_prefix("~"), home_dir()) {
        (Ok(rest), Some(home)) => home.join(rest),
        _ => p.to_path_buf(),
    }
}

/// Without Windows' `\\?\` prefix, which most programs do not take as a working directory.
pub fn plain(p: &Path) -> PathBuf {
    if cfg!(windows)
        && let Some(s) = p.to_str()
        && let Some(rest) = s.strip_prefix(r"\\?\")
        && rest.as_bytes().get(1) == Some(&b':')
    {
        return PathBuf::from(rest);
    }
    p.to_path_buf()
}

/// A path as the server shows it and sends it back: separated by `/` everywhere, which Windows
/// takes as well.
pub fn display(p: &Path) -> String {
    let text = plain(p).to_string_lossy().into_owned();
    if cfg!(windows) {
        text.replace('\\', "/")
    } else {
        text
    }
}
