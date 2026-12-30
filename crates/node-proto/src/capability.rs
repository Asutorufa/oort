use std::collections::BTreeSet;
use std::fmt;

use serde::{Deserialize, Serialize};

/// Something a node can do. The server and the UI only offer what a node advertises.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Capability {
    /// Read, list and (unless the node is read-only) change files.
    Files,
    /// `glob` and `grep` on the node.
    Search,
    /// Run shell commands.
    Exec,
    /// Interactive terminals.
    Pty,
    /// Run `git` in a root.
    Git,
    /// Start a program and forward its stdio (external agents).
    StdioProxy,
}

impl Capability {
    pub const ALL: [Self; 6] = [
        Self::Files,
        Self::Search,
        Self::Exec,
        Self::Pty,
        Self::Git,
        Self::StdioProxy,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Files => "files",
            Self::Search => "search",
            Self::Exec => "exec",
            Self::Pty => "pty",
            Self::Git => "git",
            Self::StdioProxy => "stdio_proxy",
        }
    }
}

impl fmt::Display for Capability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The advertised capabilities. Names this version does not know are kept, not refused.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Capabilities(BTreeSet<String>);

impl Capabilities {
    pub fn has(&self, c: Capability) -> bool {
        self.0.contains(c.as_str())
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(String::as_str)
    }
}

impl FromIterator<Capability> for Capabilities {
    fn from_iter<T: IntoIterator<Item = Capability>>(iter: T) -> Self {
        Self(iter.into_iter().map(|c| c.as_str().to_string()).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_capabilities_survive() {
        let c: Capabilities = serde_json::from_str(r#"["files","camera"]"#).unwrap();
        assert!(c.has(Capability::Files));
        assert!(!c.has(Capability::Exec));
        assert_eq!(serde_json::to_string(&c).unwrap(), r#"["camera","files"]"#);
    }
}
