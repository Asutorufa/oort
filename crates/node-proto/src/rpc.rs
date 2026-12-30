use serde::{Deserialize, Serialize};

/// A request with a small JSON answer. `root` is an absolute directory inside one of the node's
/// declared roots; every `path` is relative to it, separated by `/` on every platform.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "method", content = "params", rename_all = "snake_case")]
pub enum RpcCall {
    /// Checks a directory and returns its canonical form ([`ResolvedRoot`]).
    ResolveRoot {
        path: String,
    },
    /// Subdirectories for the folder picker ([`DirListing`]).
    BrowseDirs {
        /// Empty: the node's default path.
        path: String,
        include_hidden: bool,
        prefix: String,
        limit: usize,
    },
    /// Direct children of a directory (`Vec<`[`DirEntry`]`>`).
    ListDir {
        root: String,
        path: String,
        include_hidden: bool,
    },
    /// Files below a directory, `.gitignore` respected, relative to the root (`Vec<String>`).
    ListFiles {
        root: String,
        path: String,
        limit: usize,
    },
    /// Like `ListFiles`, filtered by a glob relative to `path`, sorted and behind `prefix`.
    Glob {
        root: String,
        path: String,
        pattern: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prefix: Option<String>,
    },
    /// [`GrepOutput`]
    Grep {
        root: String,
        path: String,
        pattern: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        include: Option<String>,
        literal: bool,
        case_sensitive: bool,
        context_lines: usize,
        max_matches: usize,
        /// Put before every shown path (the root's alias).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prefix: Option<String>,
    },
    Mkdir {
        root: String,
        path: String,
    },
    Rename {
        root: String,
        from: String,
        to: String,
    },
    Copy {
        root: String,
        from: String,
        to: String,
    },
    Delete {
        root: String,
        path: String,
        recursive: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedRoot {
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirEntry {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrepOutput {
    pub output: String,
    pub matches: usize,
    pub more: bool,
    pub partial: usize,
}

/// What the folder picker shows of one directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirListing {
    pub current_path: String,
    /// `None` at the top of a declared root.
    pub parent_path: Option<String>,
    pub exists: bool,
    pub is_dir: bool,
    pub readable: bool,
    pub truncated: bool,
    pub entries: Vec<ListedDir>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListedDir {
    pub name: String,
    pub path: String,
    pub is_git_repo: bool,
    pub is_hidden: bool,
}
