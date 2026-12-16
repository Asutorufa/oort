//! Generic stdio Language Server Protocol (LSP) client pool (#240).
//!
//! Built on `async-lsp` + `lsp-types`, this crate manages lazy, per-workspace LSP subprocesses
//! declared by Oort plugins (`[[language_servers]]` in `oort-plugin.toml`) with automatic idle
//! eviction.

mod client;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use tokio::sync::Mutex;

use crate::client::LspClient;

/// Default idle duration before an unused LSP subprocess is shut down.
pub const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// Maximum number of external (stdlib / dependency) file paths cached as LSP-authorized read-only.
const MAX_EXTERNAL_FILES: usize = 512;

#[derive(Debug, thiserror::Error)]
pub enum LspError {
    #[error("failed to spawn language server `{command}`: {source}")]
    Spawn {
        command: String,
        #[source]
        source: std::io::Error,
    },
    #[error("language server `{0}` exited before initialization completed")]
    ExitedEarly(String),
    #[error("language server `{0}` timed out")]
    Timeout(String),
    #[error("language server protocol error: {0}")]
    Protocol(String),
    #[error("invalid path for LSP URI: {0}")]
    InvalidUri(String),
}

/// Specification of a plugin-declared LSP server.
#[derive(Debug, Clone)]
pub struct LspServerSpec {
    /// Unique identifier (`<plugin_id>:<server_id>`).
    pub key: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub language_id: Option<String>,
    pub root_markers: Vec<String>,
    pub initialization_options: Option<serde_json::Value>,
}

/// Normalized definition location returned by an LSP server (1-based line and column).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspLocation {
    pub path: PathBuf,
    pub line: u32,
    pub col: u32,
    pub end_line: u32,
    pub end_col: u32,
}

struct PoolEntry {
    client: Arc<LspClient>,
    last_used: Instant,
}

type PoolKey = (PathBuf, String);

/// Lazy pool of running LSP client instances keyed by `(project_root, server_key)`.
pub struct LspPool {
    entries: Mutex<HashMap<PoolKey, PoolEntry>>,
    /// Per-key spawn locks so concurrent `warm_up` + `goto_definition` share a single subprocess.
    spawning: Mutex<HashMap<PoolKey, Arc<Mutex<()>>>>,
    /// Canonical paths outside the workspace explicitly returned by an approved LSP server
    /// (e.g. Go stdlib, `~/go/pkg/mod`, `~/.cargo/registry/src`), permitted for read-only viewing.
    external_files: RwLock<HashSet<PathBuf>>,
    idle_timeout: Duration,
}

impl Default for LspPool {
    fn default() -> Self {
        Self::new(DEFAULT_IDLE_TIMEOUT)
    }
}

impl LspPool {
    pub fn new(idle_timeout: Duration) -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
            spawning: Mutex::new(HashMap::new()),
            external_files: RwLock::new(HashSet::new()),
            idle_timeout,
        }
    }

    /// Authorize an external canonical path (returned by an LSP server) for read-only editor access.
    pub fn authorize_external_file(&self, canon_path: PathBuf) {
        let mut set = self
            .external_files
            .write()
            .unwrap_or_else(|e| e.into_inner());
        if set.len() >= MAX_EXTERNAL_FILES && !set.contains(&canon_path) {
            set.clear();
        }
        set.insert(canon_path);
    }

    /// Check whether an external canonical path was explicitly authorized by a running LSP server.
    pub fn is_authorized_external(&self, canon_path: &Path) -> bool {
        self.external_files
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .contains(canon_path)
    }

    /// Pre-warm the matching LSP server and sync `didOpen` for `file_path` so initial indexing
    /// runs before the user triggers their first go-to-definition.
    pub async fn warm_up(
        &self,
        workspace_root: &Path,
        spec: &LspServerSpec,
        file_path: &Path,
        content: &str,
    ) {
        self.evict_idle().await;
        let project_root = find_project_root(workspace_root, file_path, &spec.root_markers);
        let Ok(client) = self.get_or_spawn(&project_root, spec).await else {
            return;
        };
        let language_id = spec
            .language_id
            .as_deref()
            .unwrap_or_else(|| language_id_for_path(file_path));
        let _ = client.warm_open(file_path, language_id, content).await;
    }

    /// Resolve `textDocument/definition` for `file_path` at 1-based `(line, col)` (UTF-16 column).
    ///
    /// Lazily spawns the server for the detected project root (or `workspace_root` fallback) and
    /// syncs `content` via `didOpen` / `didChange` before querying.
    pub async fn goto_definition(
        &self,
        workspace_root: &Path,
        spec: &LspServerSpec,
        file_path: &Path,
        content: &str,
        line_1based: u32,
        col_1based: u32,
    ) -> Result<Vec<LspLocation>, LspError> {
        self.evict_idle().await;
        let project_root = find_project_root(workspace_root, file_path, &spec.root_markers);
        let client = self.get_or_spawn(&project_root, spec).await?;
        let language_id = spec
            .language_id
            .as_deref()
            .unwrap_or_else(|| language_id_for_path(file_path));

        let line0 = line_1based.saturating_sub(1);
        let col0 = col_1based.saturating_sub(1);
        match client
            .goto_definition(file_path, language_id, content, line0, col0)
            .await
        {
            Ok(locs) => Ok(locs),
            Err(err) => {
                if client.is_closed() {
                    let mut guard = self.entries.lock().await;
                    guard.remove(&(project_root, spec.key.clone()));
                }
                Err(err)
            }
        }
    }

    /// Shut down and remove any LSP servers that have been idle longer than `idle_timeout`.
    pub async fn evict_idle(&self) {
        let stale: Vec<Arc<LspClient>> = {
            let mut guard = self.entries.lock().await;
            let now = Instant::now();
            let keys: Vec<_> = guard
                .iter()
                .filter(|(_, e)| {
                    e.client.is_closed() || now.duration_since(e.last_used) >= self.idle_timeout
                })
                .map(|(k, _)| k.clone())
                .collect();
            keys.into_iter()
                .filter_map(|k| guard.remove(&k).map(|e| e.client))
                .collect()
        };
        for client in stale {
            client.shutdown().await;
        }
    }

    /// Shut down every active LSP server (e.g. on server shutdown or plugin reload).
    pub async fn shutdown_all(&self) {
        let clients: Vec<Arc<LspClient>> = {
            let mut guard = self.entries.lock().await;
            guard.drain().map(|(_, e)| e.client).collect()
        };
        self.external_files
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        for client in clients {
            client.shutdown().await;
        }
    }

    async fn get_or_spawn(
        &self,
        project_root: &Path,
        spec: &LspServerSpec,
    ) -> Result<Arc<LspClient>, LspError> {
        let key = (project_root.to_path_buf(), spec.key.clone());
        {
            let mut guard = self.entries.lock().await;
            if let Some(entry) = guard.get_mut(&key) {
                if !entry.client.is_closed() {
                    entry.last_used = Instant::now();
                    return Ok(Arc::clone(&entry.client));
                }
                guard.remove(&key);
            }
        }

        let spawn_lock = {
            let mut locks = self.spawning.lock().await;
            Arc::clone(
                locks
                    .entry(key.clone())
                    .or_insert_with(|| Arc::new(Mutex::new(()))),
            )
        };
        let _one = spawn_lock.lock().await;

        // Re-check after acquiring the per-key spawn lock.
        {
            let mut guard = self.entries.lock().await;
            if let Some(entry) = guard.get_mut(&key)
                && !entry.client.is_closed()
            {
                entry.last_used = Instant::now();
                return Ok(Arc::clone(&entry.client));
            }
        }

        let client = Arc::new(LspClient::spawn(project_root, spec).await?);
        let mut guard = self.entries.lock().await;
        guard.insert(
            key,
            PoolEntry {
                client: Arc::clone(&client),
                last_used: Instant::now(),
            },
        );
        Ok(client)
    }
}

/// Walk up from `file_path`'s parent to `workspace_root` looking for any `root_markers`.
/// Falls back to `workspace_root` if none match.
pub fn find_project_root(workspace_root: &Path, file_path: &Path, markers: &[String]) -> PathBuf {
    if markers.is_empty() {
        return workspace_root.to_path_buf();
    }
    let mut cur = file_path.parent();
    while let Some(dir) = cur {
        if markers.iter().any(|m| dir.join(m).exists()) {
            return dir.to_path_buf();
        }
        if dir == workspace_root {
            break;
        }
        cur = dir.parent();
    }
    workspace_root.to_path_buf()
}

/// Infer standard LSP `languageId` from a file path extension.
pub fn language_id_for_path(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "rs" => "rust",
        "ts" | "mts" | "cts" => "typescript",
        "tsx" => "typescriptreact",
        "js" | "mjs" | "cjs" => "javascript",
        "jsx" => "javascriptreact",
        "py" | "pyi" => "python",
        "go" => "go",
        "c" | "h" => "c",
        "cc" | "cpp" | "cxx" | "hpp" | "hh" | "hxx" => "cpp",
        "java" => "java",
        "kt" | "kts" => "kotlin",
        "swift" => "swift",
        "rb" => "ruby",
        "php" => "php",
        "cs" => "csharp",
        "zig" => "zig",
        "lua" => "lua",
        "sh" | "bash" | "zsh" => "shellscript",
        "json" | "jsonc" => "json",
        "yaml" | "yml" => "yaml",
        "toml" => "toml",
        "css" => "css",
        "scss" => "scss",
        "html" | "htm" => "html",
        "md" | "markdown" => "markdown",
        _ => "plaintext",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_nearest_marker_within_workspace() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path();
        let sub = ws.join("web");
        let src = sub.join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(sub.join("package.json"), "{}").unwrap();
        let file = src.join("App.tsx");
        std::fs::write(&file, "").unwrap();

        let found = find_project_root(ws, &file, &["package.json".into()]);
        assert_eq!(found, sub);

        let fallback = find_project_root(ws, &file, &["Cargo.toml".into()]);
        assert_eq!(fallback, ws);
    }

    #[test]
    fn infers_standard_language_ids() {
        assert_eq!(language_id_for_path(Path::new("src/main.rs")), "rust");
        assert_eq!(
            language_id_for_path(Path::new("App.tsx")),
            "typescriptreact"
        );
        assert_eq!(language_id_for_path(Path::new("script.py")), "python");
        assert_eq!(language_id_for_path(Path::new("server.go")), "go");
    }
}
