//! Declarative sandbox policy: what a wrapped command may read, write and reach.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Credential directories (relative to `$HOME`) that are never readable inside the sandbox.
pub const DEFAULT_DENY_READ: &[&str] = &[
    ".ssh",
    ".aws",
    ".gnupg",
    ".kube",
    ".docker",
    ".azure",
    ".config/gcloud",
    ".netrc",
    ".git-credentials",
];

/// Paths (relative to each writable root) that stay read-only inside the sandbox.
pub const DEFAULT_DENY_WRITE: &[&str] = &[".git/hooks", ".env"];

/// Network access of a wrapped command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "mode", content = "domains")]
pub enum NetworkMode {
    /// No outbound or inbound network (loopback only where the driver allows it).
    Disabled,
    /// Standard host network access (package installs, `git push`, …).
    Full,
    /// Only these domains; honoured by drivers that filter domains (`srt`), others block all.
    AllowDomains(Vec<String>),
}

impl NetworkMode {
    /// Whether any non-loopback traffic may leave the sandbox.
    pub fn is_offline(&self) -> bool {
        matches!(self, NetworkMode::Disabled)
    }

    /// Short label for UIs and tool output (`offline`, `network`, `domains`).
    pub fn label(&self) -> &'static str {
        match self {
            NetworkMode::Disabled => "offline",
            NetworkMode::Full => "network",
            NetworkMode::AllowDomains(_) => "domains",
        }
    }
}

/// What one wrapped command is allowed to do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxPolicy {
    /// Directories writable by the command (writable workspace roots + temp dir).
    pub writable_roots: Vec<PathBuf>,
    /// Additional read-only roots (e.g. `read_only` project roots).
    pub read_only_roots: Vec<PathBuf>,
    /// Paths that are never readable (e.g. `~/.ssh`, `~/.aws`).
    pub deny_read: Vec<PathBuf>,
    /// Paths inside `writable_roots` protected from modification (e.g. `.git/hooks`, `.env`).
    pub deny_write: Vec<PathBuf>,
    pub network: NetworkMode,
    /// Allow binding localhost ports (dev servers, tests).
    pub allow_local_binding: bool,
}

impl Default for SandboxPolicy {
    fn default() -> Self {
        Self {
            writable_roots: Vec::new(),
            read_only_roots: Vec::new(),
            deny_read: Vec::new(),
            deny_write: Vec::new(),
            network: NetworkMode::Disabled,
            allow_local_binding: true,
        }
    }
}

/// `$HOME` (or `%USERPROFILE%`), if known.
pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

/// Expands a leading `~` / `~/` against `home`.
pub fn expand_home(raw: &str, home: Option<&Path>) -> PathBuf {
    let raw = raw.trim();
    match (raw, home) {
        ("~", Some(h)) => h.to_path_buf(),
        (r, Some(h)) if r.starts_with("~/") => h.join(&r[2..]),
        (r, _) => PathBuf::from(r),
    }
}

/// The default credential paths under `home`.
pub fn default_deny_read(home: Option<&Path>) -> Vec<PathBuf> {
    match home {
        Some(h) => DEFAULT_DENY_READ.iter().map(|p| h.join(p)).collect(),
        None => Vec::new(),
    }
}

impl SandboxPolicy {
    /// Removes duplicates and nested entries that a parent entry already covers.
    pub fn normalized(mut self) -> Self {
        fn dedup(v: &mut Vec<PathBuf>) {
            v.sort();
            v.dedup();
        }
        dedup(&mut self.writable_roots);
        dedup(&mut self.read_only_roots);
        dedup(&mut self.deny_read);
        dedup(&mut self.deny_write);
        // A read-only root that is also writable stays writable (writable wins on overlap
        // only when it is the same path; nested read-only roots stay read-only).
        let writable = self.writable_roots.clone();
        self.read_only_roots.retain(|r| !writable.contains(r));
        self
    }

    /// Whether `path` is inside a writable root and not inside a `deny_write` path.
    pub fn may_write(&self, path: &Path) -> bool {
        self.writable_roots.iter().any(|r| path.starts_with(r))
            && !self.deny_write.iter().any(|d| path.starts_with(d))
            && !self.deny_read.iter().any(|d| path.starts_with(d))
    }

    /// Whether `path` may be read.
    pub fn may_read(&self, path: &Path) -> bool {
        !self.deny_read.iter().any(|d| path.starts_with(d))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_home() {
        let h = Path::new("/home/u");
        assert_eq!(expand_home("~", Some(h)), PathBuf::from("/home/u"));
        assert_eq!(
            expand_home("~/.ssh", Some(h)),
            PathBuf::from("/home/u/.ssh")
        );
        assert_eq!(expand_home("/etc", Some(h)), PathBuf::from("/etc"));
        assert_eq!(expand_home("~/x", None), PathBuf::from("~/x"));
    }

    #[test]
    fn confinement_checks() {
        let p = SandboxPolicy {
            writable_roots: vec!["/w".into()],
            deny_write: vec!["/w/.git/hooks".into()],
            deny_read: vec!["/home/u/.ssh".into()],
            ..Default::default()
        };
        assert!(p.may_write(Path::new("/w/src/main.rs")));
        assert!(!p.may_write(Path::new("/w/.git/hooks/pre-commit")));
        assert!(!p.may_write(Path::new("/etc/passwd")));
        assert!(!p.may_read(Path::new("/home/u/.ssh/id_ed25519")));
        assert!(p.may_read(Path::new("/home/u/code")));
    }

    #[test]
    fn network_mode_serde() {
        let v = serde_json::to_value(NetworkMode::AllowDomains(vec!["a.com".into()])).unwrap();
        assert_eq!(
            v,
            serde_json::json!({"mode": "allow_domains", "domains": ["a.com"]})
        );
        let d: NetworkMode =
            serde_json::from_value(serde_json::json!({"mode": "disabled"})).unwrap();
        assert_eq!(d, NetworkMode::Disabled);
    }
}
