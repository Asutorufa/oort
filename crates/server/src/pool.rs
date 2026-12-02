//! Shared MCP connections, one per server configuration version.
//!
//! Sessions and the tool playground reuse a connection while the server's record is unchanged
//! (`updated_at`). Updating or deleting a record evicts it: new sessions connect afresh, while
//! sessions already holding the old connection keep it until they end (stdio processes are
//! killed when the last holder drops it).

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use oort_agent::{McpAuth, McpServerRecord, OAuthTokenStore};
use oort_mcp::oauth::OAuthTokenProvider;
use oort_mcp::{ClientOptions, McpError, McpRoot, McpToolExecutor, TokenProvider, connect_record};
use tokio::sync::Mutex;

struct Conn {
    version: i64,
    executor: Arc<McpToolExecutor>,
}

pub struct McpPool {
    options: ClientOptions,
    conns: Mutex<BTreeMap<String, Conn>>,
    roots: Mutex<Vec<McpRoot>>,
    oauth: Option<Arc<dyn OAuthTokenStore>>,
}

impl McpPool {
    pub fn new(options: ClientOptions, oauth: Option<Arc<dyn OAuthTokenStore>>) -> Self {
        let initial_roots = options.roots.clone();
        Self {
            options,
            conns: Mutex::default(),
            roots: Mutex::new(initial_roots),
            oauth,
        }
    }

    /// Token provider for servers whose auth is OAuth (tokens from the token store).
    pub fn token_provider(&self, rec: &McpServerRecord) -> Option<Arc<dyn TokenProvider>> {
        match (&rec.auth, &self.oauth) {
            (McpAuth::OAuth { .. }, Some(store)) => Some(Arc::new(OAuthTokenProvider::new(
                rec.id.clone(),
                store.clone(),
            ))),
            _ => None,
        }
    }

    pub fn options(&self) -> &ClientOptions {
        &self.options
    }

    /// Updates advertised filesystem roots for future connections and notifies all currently
    /// connected MCP servers via `notifications/roots/list_changed`.
    pub async fn set_roots(&self, roots: Vec<McpRoot>) {
        *self.roots.lock().await = roots.clone();
        let clients: Vec<_> = self
            .conns
            .lock()
            .await
            .values()
            .map(|c| c.executor.client().clone())
            .collect();
        for client in clients {
            if let Err(e) = client.set_roots(roots.clone()).await {
                tracing::debug!(
                    server = %client.name(),
                    error = %e,
                    "failed to send notifications/roots/list_changed"
                );
            }
        }
    }

    /// Convenience helper to update advertised roots from an optional `workspace_root` path.
    pub async fn set_workspace_root(&self, workspace_root: Option<&str>) {
        let roots = workspace_root
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|p| vec![McpRoot::from_path(Path::new(p))])
            .unwrap_or_default();
        self.set_roots(roots).await;
    }

    /// The connection for `rec` (its tool catalog is the one listed at connect time).
    pub async fn executor(&self, rec: &McpServerRecord) -> Result<Arc<McpToolExecutor>, McpError> {
        let mut conns = self.conns.lock().await;
        if let Some(c) = conns.get(&rec.id)
            && c.version == rec.updated_at
        {
            return Ok(c.executor.clone());
        }
        let mut opts = self.options.clone();
        opts.roots = self.roots.lock().await.clone();
        let client = Arc::new(connect_record(rec, opts, self.token_provider(rec)).await?);
        let executor = Arc::new(McpToolExecutor::new(client).await?);
        conns.insert(
            rec.id.clone(),
            Conn {
                version: rec.updated_at,
                executor: executor.clone(),
            },
        );
        Ok(executor)
    }

    /// Drops the cached connection (after an edit, a delete, a fresh discovery or a transport
    /// failure).
    pub async fn evict(&self, id: &str) {
        self.conns.lock().await.remove(id);
    }

    pub async fn close_all(&self) {
        let conns = std::mem::take(&mut *self.conns.lock().await);
        for c in conns.values() {
            c.executor.client().close().await;
        }
    }
}
