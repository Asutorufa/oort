//! Shared MCP connections, one per server configuration version.
//!
//! Sessions and the tool playground reuse a connection while the server's record is unchanged
//! (`updated_at`). Updating or deleting a record evicts it: new sessions connect afresh, while
//! sessions already holding the old connection keep it until they end (stdio processes are
//! killed when the last holder drops it).
//!
//! Each server connects under its own lock, so a slow or unreachable server never holds up
//! the others. A failed connection is remembered for [`RETRY_AFTER`]: until then asking for it
//! fails at once instead of waiting on the server again.
//!
//! A local (stdio) server nobody has used for [`STDIO_IDLE_TIMEOUT`] and nothing else holds is
//! closed by [`McpPool::reap_idle`] (its process group with it: a headless Chrome and every tab
//! an agent forgot to close); the next request starts it again.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex as StdMutex, Weak};
use std::time::{Duration, Instant};

use oort_agent::{McpAuth, McpServerRecord, OAuthTokenStore};
use oort_mcp::oauth::OAuthTokenProvider;
use oort_mcp::{
    ClientOptions, McpError, McpRoot, McpToolExecutor, TokenProvider, TransportError,
    connect_record,
};
use tokio::sync::Mutex;

/// How long a failed connection is remembered before the next attempt.
pub const RETRY_AFTER: Duration = Duration::from_secs(30);
/// Budget for the handshake and the first `tools/list`.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
/// How long an unused stdio server keeps running.
pub const STDIO_IDLE_TIMEOUT: Duration = Duration::from_secs(15 * 60);

#[derive(Clone)]
enum Failure {
    Unauthorized,
    Other(String),
}

impl Failure {
    fn of(e: &McpError) -> Self {
        match e {
            McpError::Transport(TransportError::Unauthorized) => Self::Unauthorized,
            other => Self::Other(other.to_string()),
        }
    }

    fn error(&self, since: Instant) -> McpError {
        match self {
            Self::Unauthorized => McpError::Transport(TransportError::Unauthorized),
            Self::Other(m) => McpError::Config(format!(
                "not connected ({m}); retrying in {}s",
                RETRY_AFTER.saturating_sub(since.elapsed()).as_secs().max(1)
            )),
        }
    }
}

enum State {
    Empty,
    Ready(Arc<McpToolExecutor>),
    Failed { at: Instant, failure: Failure },
}

struct Slot {
    version: i64,
    state: State,
    /// A local process (reclaimed when idle).
    is_stdio: bool,
    last_used: Instant,
}

impl Slot {
    fn empty(version: i64) -> Self {
        Self {
            version,
            state: State::Empty,
            is_stdio: false,
            last_used: Instant::now(),
        }
    }
}

/// Told about every new connection (e.g. to read the server's skills).
pub type ConnectHook = Arc<dyn Fn(&McpServerRecord, &Arc<McpToolExecutor>) + Send + Sync>;

pub struct McpPool {
    options: ClientOptions,
    on_connect: StdMutex<Option<ConnectHook>>,
    slots: StdMutex<BTreeMap<String, Arc<Mutex<Slot>>>>,
    roots: Arc<StdMutex<Vec<McpRoot>>>,
    oauth: Option<Arc<dyn OAuthTokenStore>>,
    /// One OAuth token provider per server while anything holds it (pooled connections,
    /// evicted ones still in use by sessions, probes), so their refreshes are serialized:
    /// two concurrent refreshes with one rotating refresh token revoke the grant.
    token_providers: StdMutex<BTreeMap<String, Weak<OAuthTokenProvider>>>,
}

impl McpPool {
    pub fn new(options: ClientOptions, oauth: Option<Arc<dyn OAuthTokenStore>>) -> Self {
        let initial_roots = options.roots.clone();
        Self {
            options,
            on_connect: StdMutex::default(),
            slots: StdMutex::default(),
            roots: Arc::new(StdMutex::new(initial_roots)),
            oauth,
            token_providers: StdMutex::default(),
        }
    }

    /// Token provider for servers whose auth is OAuth (tokens from the token store). Everyone
    /// asking for the same server gets the same provider while one is in use.
    pub fn token_provider(&self, rec: &McpServerRecord) -> Option<Arc<dyn TokenProvider>> {
        let (McpAuth::OAuth { .. }, Some(store)) = (&rec.auth, &self.oauth) else {
            return None;
        };
        let mut providers = self
            .token_providers
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(p) = providers.get(&rec.id).and_then(Weak::upgrade) {
            return Some(p);
        }
        providers.retain(|_, p| p.strong_count() > 0);
        let p = Arc::new(OAuthTokenProvider::new(rec.id.clone(), store.clone()));
        providers.insert(rec.id.clone(), Arc::downgrade(&p));
        Some(p)
    }

    pub fn options(&self) -> &ClientOptions {
        &self.options
    }

    /// Installs the hook run after each new connection.
    pub fn set_on_connect(&self, hook: ConnectHook) {
        *self.on_connect.lock().unwrap_or_else(|e| e.into_inner()) = Some(hook);
    }

    fn slots(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Arc<Mutex<Slot>>>> {
        self.slots.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn slot(&self, rec: &McpServerRecord) -> Arc<Mutex<Slot>> {
        self.slots()
            .entry(rec.id.clone())
            .or_insert_with(|| Arc::new(Mutex::new(Slot::empty(rec.updated_at))))
            .clone()
    }

    fn current_roots(roots: &StdMutex<Vec<McpRoot>>) -> Vec<McpRoot> {
        roots.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Updates advertised filesystem roots for future connections and notifies all currently
    /// connected MCP servers via `notifications/roots/list_changed`.
    pub async fn set_roots(&self, roots: Vec<McpRoot>) {
        *self.roots.lock().unwrap_or_else(|e| e.into_inner()) = roots.clone();
        let slots: Vec<_> = self.slots().values().cloned().collect();
        let mut clients = Vec::new();
        for slot in slots {
            let busy = match slot.try_lock() {
                Ok(guard) => {
                    if let State::Ready(ex) = &guard.state {
                        clients.push(ex.client().clone());
                    }
                    false
                }
                Err(_) => true,
            };
            // The slot is busy, possibly connecting with roots read before this update. Don't
            // wait for it here: once it is free, tell it the roots current by then.
            if busy {
                let roots = Arc::clone(&self.roots);
                tokio::spawn(async move {
                    let client = match &slot.lock().await.state {
                        State::Ready(ex) => ex.client().clone(),
                        _ => return,
                    };
                    notify_roots(&client, Self::current_roots(&roots)).await;
                });
            }
        }
        for client in clients {
            let roots = roots.clone();
            tokio::spawn(async move {
                notify_roots(&client, roots).await;
            });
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

    /// The connection for `rec` (its tool catalog is the one listed at connect time). Connects
    /// if needed; fails at once while a recent attempt's failure is remembered.
    pub async fn executor(&self, rec: &McpServerRecord) -> Result<Arc<McpToolExecutor>, McpError> {
        self.get(rec, false).await
    }

    /// Like [`Self::executor`], but tries again even after a recent failure (an explicit
    /// request from the user, such as the tool playground).
    pub async fn executor_now(
        &self,
        rec: &McpServerRecord,
    ) -> Result<Arc<McpToolExecutor>, McpError> {
        self.get(rec, true).await
    }

    async fn get(
        &self,
        rec: &McpServerRecord,
        retry_failed: bool,
    ) -> Result<Arc<McpToolExecutor>, McpError> {
        let slot = self.slot(rec);
        let mut slot = slot.lock().await;
        if slot.version != rec.updated_at {
            *slot = Slot::empty(rec.updated_at);
        }
        slot.last_used = Instant::now();
        match &slot.state {
            State::Ready(ex) => return Ok(ex.clone()),
            State::Failed { at, failure } if !retry_failed && at.elapsed() < RETRY_AFTER => {
                return Err(failure.error(*at));
            }
            _ => {}
        }
        match self.connect(rec).await {
            Ok(ex) => {
                slot.state = State::Ready(ex.clone());
                slot.is_stdio = rec.transport == oort_agent::McpTransportKind::Stdio;
                slot.last_used = Instant::now();
                let hook = self
                    .on_connect
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                if let Some(hook) = hook {
                    hook(rec, &ex);
                }
                Ok(ex)
            }
            Err(e) => {
                tracing::warn!(server = %rec.name, error = %e, "MCP server connection failed");
                slot.state = State::Failed {
                    at: Instant::now(),
                    failure: Failure::of(&e),
                };
                Err(e)
            }
        }
    }

    async fn connect(&self, rec: &McpServerRecord) -> Result<Arc<McpToolExecutor>, McpError> {
        let mut opts = self.options.clone();
        opts.roots = Self::current_roots(&self.roots);
        let provider = self.token_provider(rec);
        let connect = async {
            let client = Arc::new(connect_record(rec, opts, provider).await?);
            Ok(Arc::new(McpToolExecutor::new(client).await?))
        };
        tokio::time::timeout(CONNECT_TIMEOUT, connect)
            .await
            .unwrap_or(Err(McpError::Transport(TransportError::Timeout)))
    }

    /// The connection for `rec` if it is already up; never connects or waits.
    pub fn cached(&self, rec: &McpServerRecord) -> Option<Arc<McpToolExecutor>> {
        let slot = self.slots().get(&rec.id)?.clone();
        let mut slot = slot.try_lock().ok()?;
        match &slot.state {
            State::Ready(ex) if slot.version == rec.updated_at => {
                let ex = ex.clone();
                slot.last_used = Instant::now();
                Some(ex)
            }
            _ => None,
        }
    }

    /// Starts connecting `rec` in the background (no-op if it is up, connecting or recently
    /// failed), so a later [`Self::cached`] finds it.
    pub fn warm(self: &Arc<Self>, rec: &McpServerRecord) {
        let existing = self.slots().get(&rec.id).cloned();
        if let Some(slot) = existing {
            // Busy means connecting (or about to hand out a connection): nothing to start.
            let Ok(slot) = slot.try_lock() else {
                return;
            };
            if slot.version == rec.updated_at {
                match &slot.state {
                    State::Ready(_) => return,
                    State::Failed { at, .. } if at.elapsed() < RETRY_AFTER => return,
                    _ => {}
                }
            }
        }
        let pool = Arc::clone(self);
        let rec = rec.clone();
        tokio::spawn(async move {
            let _ = pool.executor(&rec).await;
        });
    }

    /// Drops the cached connection and any remembered failure (after an edit, a delete, a
    /// fresh discovery or a transport failure).
    pub async fn evict(&self, id: &str) {
        self.slots().remove(id);
    }

    /// Closes the stdio servers unused for `idle` that only the pool holds (no session or
    /// running call has them), returning how many. A busy slot is skipped until next time.
    pub fn reap_idle(&self, idle: Duration) -> usize {
        let slots: Vec<_> = self.slots().values().cloned().collect();
        let mut reaped = 0;
        for slot in slots {
            let Ok(mut slot) = slot.try_lock() else {
                continue;
            };
            let idle_alone = match &slot.state {
                State::Ready(ex) => {
                    slot.is_stdio
                        && slot.last_used.elapsed() >= idle
                        && Arc::strong_count(ex) == 1
                        && Arc::strong_count(ex.client()) == 1
                }
                _ => false,
            };
            if !idle_alone {
                continue;
            }
            if let State::Ready(ex) = std::mem::replace(&mut slot.state, State::Empty) {
                tracing::info!(server = %ex.client().name(), "closing idle MCP server");
                tokio::spawn(async move { ex.client().close().await });
                reaped += 1;
            }
        }
        reaped
    }

    /// Runs [`Self::reap_idle`] every `idle / 4` (at most every minute) while the pool lives.
    pub fn spawn_idle_reaper(self: &Arc<Self>, idle: Duration) {
        let pool = Arc::downgrade(self);
        let every = (idle / 4).clamp(Duration::from_millis(10), Duration::from_secs(60));
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(every);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tick.tick().await;
                let Some(pool) = pool.upgrade() else { return };
                pool.reap_idle(idle);
            }
        });
    }

    pub async fn close_all(&self) {
        let slots = std::mem::take(&mut *self.slots());
        for slot in slots.into_values() {
            if let State::Ready(ex) = &slot.lock().await.state {
                ex.client().close().await;
            }
        }
    }
}

async fn notify_roots(client: &oort_mcp::McpClient, roots: Vec<McpRoot>) {
    if let Err(e) = client.set_roots(roots).await {
        tracing::debug!(
            server = %client.name(),
            error = %e,
            "failed to send notifications/roots/list_changed"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oort_agent::{McpTransportKind, OAuthTokenRecord, StoreError};

    struct NoTokens;

    #[async_trait::async_trait]
    impl OAuthTokenStore for NoTokens {
        async fn get_oauth_token(&self, _: &str) -> Result<Option<OAuthTokenRecord>, StoreError> {
            Ok(None)
        }
        async fn put_oauth_token(&self, _: &OAuthTokenRecord) -> Result<(), StoreError> {
            Ok(())
        }
        async fn delete_oauth_token(&self, _: &str) -> Result<(), StoreError> {
            Ok(())
        }
    }

    fn record(id: &str, updated_at: i64) -> McpServerRecord {
        McpServerRecord {
            id: id.into(),
            name: id.into(),
            transport: McpTransportKind::StreamableHttp,
            url: Some("https://h/mcp".into()),
            command: None,
            args: Vec::new(),
            env: BTreeMap::new(),
            headers: BTreeMap::new(),
            auth: McpAuth::OAuth {
                config: BTreeMap::new(),
            },
            is_enabled: true,
            created_at: 0,
            updated_at,
        }
    }

    #[test]
    fn oauth_servers_share_one_token_provider_while_in_use() {
        let pool = McpPool::new(ClientOptions::default(), Some(Arc::new(NoTokens)));
        let a = pool.token_provider(&record("a", 1)).unwrap();
        // A newer version of the record (a fresh connection after eviction) and a probe of it
        // refresh through the same provider as the connection still in use.
        let a2 = pool.token_provider(&record("a", 2)).unwrap();
        assert!(Arc::ptr_eq(&a, &a2));
        let b = pool.token_provider(&record("b", 1)).unwrap();
        assert!(!Arc::ptr_eq(&a, &b));
        drop((a, a2, b));
        // Unused providers are not kept.
        let _c = pool.token_provider(&record("c", 1)).unwrap();
        assert_eq!(pool.token_providers.lock().unwrap().len(), 1);
    }

    /// The stdio mock server of `oort-mcp` (built on demand).
    fn mock_mcp() -> std::path::PathBuf {
        let find = || {
            std::env::current_exe()
                .unwrap()
                .ancestors()
                .map(|d| d.join("oort-mcp-mock"))
                .find(|p| p.is_file())
        };
        if let Some(bin) = find() {
            return bin;
        }
        let ok = std::process::Command::new(env!("CARGO"))
            .args(["build", "-p", "oort-mcp", "--bin", "oort-mcp-mock"])
            .status()
            .unwrap()
            .success();
        assert!(ok, "building oort-mcp-mock failed");
        find().expect("oort-mcp-mock built")
    }

    fn stdio_record() -> McpServerRecord {
        McpServerRecord {
            transport: McpTransportKind::Stdio,
            url: None,
            command: Some(mock_mcp().display().to_string()),
            auth: McpAuth::None,
            ..record("mock", 1)
        }
    }

    impl McpPool {
        fn is_ready(&self, id: &str) -> bool {
            let slot = self.slots().get(id).cloned();
            slot.is_some_and(|s| {
                s.try_lock()
                    .is_ok_and(|s| matches!(s.state, State::Ready(_)))
            })
        }
    }

    async fn until(mut done: impl FnMut() -> bool) -> bool {
        for _ in 0..200 {
            if done() {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        false
    }

    #[tokio::test]
    async fn idle_stdio_servers_are_closed_and_come_back() {
        let pool = Arc::new(McpPool::new(ClientOptions::default(), None));
        let rec = stdio_record();
        let ex = pool.executor(&rec).await.unwrap();
        // In use (a session or a running call holds it), or used recently: kept.
        assert_eq!(pool.reap_idle(Duration::ZERO), 0);
        let first = Arc::downgrade(&ex);
        drop(ex);
        assert_eq!(pool.reap_idle(Duration::from_secs(3600)), 0);
        // Idle and held by nobody else: closed (the close task lets go of it when done).
        assert_eq!(pool.reap_idle(Duration::ZERO), 1);
        assert!(pool.cached(&rec).is_none());
        assert!(until(|| first.upgrade().is_none()).await, "never closed");
        // The next request starts it again.
        let again = pool.executor(&rec).await.unwrap();
        assert!(!oort_agent::ToolExecutor::tools(again.as_ref()).is_empty());
        drop(again);

        // The background sweep does the same on its own.
        pool.spawn_idle_reaper(Duration::from_millis(40));
        // (Looking with `cached` would count as a use.)
        assert!(until(|| !pool.is_ready(&rec.id)).await, "sweep never ran");
    }
}
