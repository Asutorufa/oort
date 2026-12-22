//! Generic stdio Language Server Protocol (LSP) client pool (#240, #268).
//!
//! Built on `async-lsp` + `lsp-types`, this crate manages lazy, per-workspace LSP subprocesses
//! declared by Oort plugins (`[[language_servers]]` in `oort-plugin.toml`) with automatic idle
//! eviction.

mod client;
mod document;
mod types;
mod watch;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use async_lsp::lsp_types::Url;
use tokio::sync::Mutex;

use crate::client::LspClient;
pub use crate::document::LspDocument;
pub use crate::types::{
    LspDiagnostic, LspDocumentState, LspFeatures, LspFileEdit, LspLocation, LspNav, LspSymbol,
    LspTextEdit, apply_text_edits,
};

/// Default idle duration before an unused LSP subprocess is shut down.
pub const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// Maximum number of external (stdlib / dependency) file paths cached as LSP-authorized read-only.
const MAX_EXTERNAL_FILES: usize = 512;
/// A server that failed to start is not tried again for this long.
const SPAWN_RETRY_DELAY: Duration = Duration::from_secs(30);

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
    /// The server answered with an error (e.g. an invalid new name).
    #[error("{0}")]
    Rejected(String),
    #[error("the language server does not support {0}")]
    Unsupported(&'static str),
    #[error("language server failed to start: {0}")]
    StartFailed(String),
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

struct PoolEntry {
    client: Arc<LspClient>,
    last_used: Instant,
}

type PoolKey = (PathBuf, String);

/// Lazy pool of running LSP client instances keyed by `(project_root, server_key)`.
pub struct LspPool {
    entries: Mutex<HashMap<PoolKey, PoolEntry>>,
    /// Per-key spawn locks so concurrent requests share a single subprocess.
    spawning: Mutex<HashMap<PoolKey, Arc<Mutex<()>>>>,
    /// Recent start failures, so a broken server does not delay every request.
    failed: Mutex<HashMap<PoolKey, (Instant, String)>>,
    /// Canonical paths outside the workspace explicitly returned by an approved LSP server
    /// (e.g. Go stdlib, `~/go/pkg/mod`, `~/.cargo/registry/src`), permitted for read-only viewing,
    /// with the project whose server returned them.
    external_files: RwLock<HashMap<PathBuf, PathBuf>>,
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
            failed: Mutex::new(HashMap::new()),
            external_files: RwLock::new(HashMap::new()),
            idle_timeout,
        }
    }

    /// Authorize an external canonical path (returned by the LSP server of `project_root`) for
    /// read-only editor access.
    pub fn authorize_external_file(&self, canon_path: PathBuf, project_root: &Path) {
        let mut files = self
            .external_files
            .write()
            .unwrap_or_else(|e| e.into_inner());
        if files.len() >= MAX_EXTERNAL_FILES && !files.contains_key(&canon_path) {
            files.clear();
        }
        files.insert(canon_path, project_root.to_path_buf());
    }

    /// Check whether an external canonical path was explicitly authorized by a running LSP server.
    pub fn is_authorized_external(&self, canon_path: &Path) -> bool {
        self.external_files
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(canon_path)
    }

    /// Opens `file_path` with `content` in its language server, or updates it there.
    ///
    /// Lazily spawns the server for the detected project root (or `workspace_root` fallback) and
    /// tells it about files that changed on disk in the meantime.
    pub async fn open(
        &self,
        workspace_root: &Path,
        spec: &LspServerSpec,
        file_path: &Path,
        content: &str,
    ) -> Result<LspDocument, LspError> {
        self.evict_idle().await;
        let project_root = self.project_root_for(workspace_root, spec, file_path);
        let client = self.get_or_spawn(&project_root, spec).await?;
        let uri = Url::from_file_path(file_path)
            .map_err(|()| LspError::InvalidUri(file_path.display().to_string()))?;
        let language_id = spec
            .language_id
            .as_deref()
            .unwrap_or_else(|| language_id_for_path(file_path));
        // First, so an unsaved buffer wins over the file on disk.
        client.sync_watched_files().await;
        let known = client.diagnostics(file_path).0;
        let changed = client.ensure_document(&uri, language_id, content).await?;
        Ok(LspDocument {
            client,
            uri,
            path: file_path.to_path_buf(),
            outdated: changed.then_some(known),
        })
    }

    /// Closes a document in the servers that have it open. Never starts one.
    pub async fn close(&self, file_path: &Path) {
        let Ok(uri) = Url::from_file_path(file_path) else {
            return;
        };
        for client in self.running().await {
            client.close_document(&uri).await;
        }
    }

    /// Tells running servers that `file_path` was written with `content`.
    pub async fn file_saved(&self, file_path: &Path, content: &str) {
        for client in self.running().await {
            if file_path.starts_with(client.project_root()) {
                client.file_saved(file_path, content).await;
            }
        }
    }

    /// Files under `root` changed outside the editor: servers hear about it before their next
    /// answer.
    pub async fn files_changed(&self, root: &Path) {
        for client in self.running().await {
            if client.project_root().starts_with(root) || root.starts_with(client.project_root()) {
                client.request_rescan().await;
            }
        }
    }

    async fn running(&self) -> Vec<Arc<LspClient>> {
        self.entries
            .lock()
            .await
            .values()
            .filter(|e| !e.client.is_closed())
            .map(|e| Arc::clone(&e.client))
            .collect()
    }

    fn project_root_for(
        &self,
        workspace_root: &Path,
        spec: &LspServerSpec,
        file_path: &Path,
    ) -> PathBuf {
        // A dependency belongs to the project it was reached from, not to a project of its own.
        if !file_path.starts_with(workspace_root) {
            return self
                .external_files
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .get(file_path)
                .cloned()
                .unwrap_or_else(|| workspace_root.to_path_buf());
        }
        find_project_root(workspace_root, file_path, &spec.root_markers)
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
        self.failed.lock().await.clear();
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

        if let Some((at, message)) = self.failed.lock().await.get(&key)
            && at.elapsed() < SPAWN_RETRY_DELAY
        {
            return Err(LspError::StartFailed(message.clone()));
        }
        let client = match LspClient::spawn(project_root, spec).await {
            Ok(client) => Arc::new(client),
            Err(err) => {
                let mut failed = self.failed.lock().await;
                failed.retain(|_, (at, _)| at.elapsed() < SPAWN_RETRY_DELAY);
                failed.insert(key, (Instant::now(), err.to_string()));
                return Err(err);
            }
        };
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
