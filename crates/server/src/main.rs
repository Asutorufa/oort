use std::sync::Arc;

use oort_server::{Protocols, Registry, ServerConfig, SessionManager, router, serve};
use oort_storage::SqliteSessionStore;
use oort_storage::attachments::AttachmentStore;
use tracing_subscriber::EnvFilter;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // The stdio MCP relay that ACP agents start (#124): dispatched before any server setup so
    // that it starts in milliseconds on a single-threaded runtime.
    if std::env::args_os()
        .nth(1)
        .is_some_and(|a| a == oort_server::mcp_relay::SUBCOMMAND)
    {
        return oort_server::mcp_relay::main();
    }
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(serve_main())
}

async fn serve_main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,oort=debug,tower_http=info".into()),
        )
        .init();

    let cfg = ServerConfig::from_env()?;
    let store = Arc::new(SqliteSessionStore::connect(&cfg.db_url).await?);
    // Uploads that were never sent are dropped after a day.
    match store.sweep_unsent_attachments(24 * 60 * 60 * 1000).await {
        Ok(0) => {}
        Ok(n) => tracing::info!(n, "removed unsent attachments"),
        Err(e) => tracing::warn!(error = %e, "attachment cleanup failed"),
    }
    let builtin = Arc::new(oort_server::tools::builtin_executor(&cfg.workspace));
    let registry = Registry::new(store.clone(), builtin);
    let registry = match &cfg.public_url {
        Some(url) => registry.with_public_url(url),
        None => registry.with_fallback_url(&format!("http://{}", cfg.addr)),
    };
    let registry = Arc::new(
        registry
            .with_loopback_url(&format!("http://127.0.0.1:{}", cfg.addr.port()))
            .with_mcp_relay(std::env::current_exe().ok())
            .with_skill_dirs(cfg.skill_dirs.clone())
            .with_output_limits(cfg.output_limits)
            .with_deliveries(cfg.deliveries)
            .with_mcp_fold_threshold(cfg.mcp_fold_threshold)
            .with_web_fetch(oort_tools::builtin::utilities::WebFetchOptions {
                // Opt-in for trusted local setups; private targets are refused by default (SSRF).
                allow_private: std::env::var("OORT_WEB_FETCH_ALLOW_PRIVATE")
                    .is_ok_and(|v| v == "1"),
                ..Default::default()
            }),
    );
    registry.reload_sandbox().await;
    tracing::info!(dirs = ?cfg.skill_dirs, redirect_uri = %registry.oauth.redirect_uri(), "skills and OAuth configured");
    if let Some(path) = &cfg.mcp_config {
        let raw = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let imported = registry
            .import_mcp_config(&raw)
            .await
            .map_err(|e| format!("{}: {e}", path.display()))?;
        if !imported.is_empty() {
            tracing::info!(?imported, "imported MCP servers from OORT_MCP_CONFIG");
        }
    }
    // Worktrees whose directory or sessions vanished while oort was down (#106).
    let orphaned = oort_server::worktree_api::reconcile(&registry).await;
    if orphaned > 0 {
        tracing::info!(orphaned, "worktrees marked orphaned");
    }
    let manager = SessionManager::new(store, registry);
    manager.terminals().set_public_url(cfg.public_url.clone());
    if !cfg.addr.ip().is_loopback() {
        tracing::warn!(
            "the interactive terminal is enabled on a non-loopback address; put inbound auth in front of oort"
        );
    }
    let app = router(manager.clone(), cfg.web_dist.as_deref());

    let protocols = Protocols::from_settings(&cfg.tls)?;
    let listener = tokio::net::TcpListener::bind(cfg.addr).await?;
    // Handlers are installed before anything is served.
    let mut signals = Signals::new()?;
    tracing::info!(db = %cfg.db_url, "Listening on {} ({})", cfg.addr, protocols.describe());
    let on_signal = manager.clone();
    serve(listener, app, protocols, async move {
        signals.recv().await;
        tracing::info!("shutting down (send the signal again to force)");
        // A second signal exits immediately instead of being swallowed by the handler.
        tokio::spawn(async move {
            signals.recv().await;
            tracing::warn!("forced exit");
            std::process::exit(130);
        });
        // End SSE streams immediately so `serve` can drop the listener and drain open connections.
        on_signal.closing().cancel();
    })
    .await;
    // Cancels remaining loops and closes MCP connections (with timeout).
    manager.shutdown().await;
    Ok(())
}

/// Ctrl+C (`SIGINT`), and `SIGTERM` on Unix.
struct Signals {
    #[cfg(unix)]
    interrupt: tokio::signal::unix::Signal,
    #[cfg(unix)]
    terminate: tokio::signal::unix::Signal,
}

impl Signals {
    #[cfg(unix)]
    fn new() -> std::io::Result<Self> {
        use tokio::signal::unix::{SignalKind, signal};
        Ok(Self {
            interrupt: signal(SignalKind::interrupt())?,
            terminate: signal(SignalKind::terminate())?,
        })
    }

    #[cfg(unix)]
    async fn recv(&mut self) {
        tokio::select! {
            _ = self.interrupt.recv() => {}
            _ = self.terminate.recv() => {}
        }
    }

    #[cfg(not(unix))]
    fn new() -> std::io::Result<Self> {
        Ok(Self {})
    }

    #[cfg(not(unix))]
    async fn recv(&mut self) {
        let _ = tokio::signal::ctrl_c().await;
    }
}
