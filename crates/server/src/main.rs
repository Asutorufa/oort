use std::sync::Arc;
use std::time::Duration;

use oort_server::config::{Cli, Invocation};
use oort_server::registry::DesktopRuntimeState;
use oort_server::{Protocols, Registry, ServerConfig, SessionManager, router, serve};
use oort_storage::SqliteSessionStore;
use oort_storage::attachments::AttachmentStore;
use oort_tray::{DesktopSettings, TrayMode, TraySnapshot, detect_desktop_environment};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use tracing_subscriber::EnvFilter;

struct Bootstrapped {
    manager: Arc<SessionManager>,
    app: axum::Router,
    protocols: Protocols,
    listener: tokio::net::TcpListener,
    db_url: String,
    addr: std::net::SocketAddr,
    server_url: String,
    desktop_settings: DesktopSettings,
    initial_snapshot: TraySnapshot,
    run_tray: bool,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // The stdio MCP relay that ACP agents start (#124): dispatched before any server setup so
    // that it starts in milliseconds on a single-threaded runtime.
    if std::env::args_os()
        .nth(1)
        .is_some_and(|a| a == oort_server::mcp_relay::SUBCOMMAND)
    {
        return oort_server::mcp_relay::main();
    }

    let mut cfg = match Cli::try_parse_args(std::env::args_os())
        .unwrap_or_else(|e| e.exit())
        .invocation()
    {
        Invocation::Serve(cfg) => *cfg,
        Invocation::HashPassword => return hash_password::run(),
    };
    let bundle = app_bundle::prepare()?;
    // The tray is the only UI of `Oort.app`: on unless `--tray` / `--no-tray` say otherwise.
    if bundle.is_some() && cfg.tray_override.is_none() {
        cfg.tray_override = Some(TrayMode::On);
    }

    let subscriber = tracing_subscriber::fmt().with_env_filter(
        EnvFilter::try_from_default_env()
            .unwrap_or_else(|_| "info,oort=debug,tower_http=info".into()),
    );
    match bundle.and_then(|b| b.log_file) {
        Some(file) => subscriber
            .with_ansi(false)
            .with_writer(std::sync::Mutex::new(file))
            .init(),
        None => subscriber.init(),
    }

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;

    let boot = rt.block_on(bootstrap(cfg))?;

    if !boot.run_tray {
        rt.block_on(run_server_headless(boot))?;
        return Ok(());
    }

    // macOS AppKit / Win32 tray loops must run on the OS main thread while Tokio + Axum run on
    // background threads, coordinated through one graceful shutdown token.
    let shutdown = CancellationToken::new();
    let (tx, rx) = watch::channel(boot.initial_snapshot.clone());
    let initial_snapshot = boot.initial_snapshot.clone();
    let desktop_settings = boot.desktop_settings.clone();

    let server_shutdown = shutdown.clone();
    let server_thread = std::thread::Builder::new()
        .name("oort-server-rt".into())
        .spawn(move || {
            let res = rt.block_on(run_server_with_tray(boot, server_shutdown, tx));
            if let Err(e) = res {
                tracing::error!(error = %e, "server runtime exited with error");
            }
        })?;

    if let Err(e) =
        oort_tray::run_tray_loop(initial_snapshot, rx, shutdown.clone(), desktop_settings)
    {
        tracing::warn!(
            error = %e,
            "tray: initialization failed; continuing in headless server-only mode"
        );
        // Do not cancel `shutdown`: keep the HTTP server running cleanly until SIGINT/SIGTERM.
    } else {
        shutdown.cancel();
    }

    let _ = server_thread.join();
    Ok(())
}

async fn bootstrap(cfg: ServerConfig) -> Result<Bootstrapped, Box<dyn std::error::Error>> {
    let store = Arc::new(SqliteSessionStore::connect(&cfg.db_url).await?);
    // Uploads that were never sent are dropped after a day.
    match store.sweep_unsent_attachments(24 * 60 * 60 * 1000).await {
        Ok(0) => {}
        Ok(n) => tracing::info!(n, "removed unsent attachments"),
        Err(e) => tracing::warn!(error = %e, "attachment cleanup failed"),
    }
    let protocols = Protocols::from_settings(&cfg.tls)?;
    let mut auth = cfg.auth.clone().resolve()?;
    auth.listen = Some(format!("{} · {}", cfg.addr, protocols.describe()));
    log_auth(&auth, cfg.addr);
    let builtin = Arc::new(oort_server::tools::builtin_executor(&cfg.workspace));
    let registry = Registry::new(store.clone(), builtin).with_auth(auth);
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
            .with_worktree_dir(cfg.worktree_dir.clone())
            .with_plugin_dir(cfg.plugin_dir.clone())
            .with_reviewer_model_dir(cfg.reviewer_model_dir.clone())
            .with_web_fetch(oort_tools::builtin::utilities::WebFetchOptions {
                // Opt-in for trusted local setups; private targets are refused by default (SSRF).
                allow_private: cfg.web_fetch_allow_private,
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
            tracing::info!(?imported, "imported MCP servers from --mcp-config");
        }
    }
    if let Err(e) = registry.reload_plugins().await {
        tracing::warn!(error = %e, "plugins not loaded");
    }
    // Worktrees whose directory or sessions vanished while oort was down (#106).
    let orphaned = oort_server::worktree_api::reconcile(&registry).await;
    if orphaned > 0 {
        tracing::info!(orphaned, "worktrees marked orphaned");
    }

    let desktop_settings = registry.desktop_settings().await;
    let effective_mode = cfg.tray_override.unwrap_or(desktop_settings.tray_mode);

    let server_url = cfg.public_url.clone().unwrap_or_else(|| {
        let scheme = if protocols.tls_required() {
            "https"
        } else {
            "http"
        };
        // A wildcard bind is not something a browser can open; links use loopback instead.
        let mut addr = cfg.addr;
        if addr.ip().is_unspecified() {
            addr.set_ip(if addr.is_ipv6() {
                std::net::Ipv6Addr::LOCALHOST.into()
            } else {
                std::net::Ipv4Addr::LOCALHOST.into()
            });
        }
        format!("{scheme}://{addr}")
    });

    let run_tray = match effective_mode {
        TrayMode::Off => {
            tracing::debug!("tray: disabled (--no-tray / --tray=off)");
            false
        }
        TrayMode::Auto | TrayMode::On => {
            let probe = tokio::task::spawn_blocking(detect_desktop_environment)
                .await
                .unwrap_or_else(|_| detect_desktop_environment());
            if probe.available {
                true
            } else {
                let reason = probe
                    .reason
                    .as_deref()
                    .unwrap_or("desktop environment unavailable");
                if effective_mode == TrayMode::On {
                    tracing::warn!(
                        reason,
                        "tray: requested via --tray, falling back to headless server-only mode"
                    );
                } else {
                    tracing::info!(
                        reason,
                        "tray: headless environment detected, falling back to server-only mode"
                    );
                }
                false
            }
        }
    };

    if let Ok(mut rt_state) = registry.desktop_runtime.write() {
        *rt_state = DesktopRuntimeState {
            active: run_tray,
            effective_mode,
            cli_override: cfg.tray_override,
            server_url: server_url.clone(),
            tray_feature_compiled: cfg!(feature = "tray"),
        };
    }

    let manager = SessionManager::new(store, registry);
    manager.terminals().set_public_url(cfg.public_url.clone());
    let app = router(manager.clone(), cfg.web_dist.as_deref());
    let listener = tokio::net::TcpListener::bind(cfg.addr).await?;
    oort_server::automation::start(&manager).await?;
    oort_server::channels::start(&manager);
    let initial_snapshot = manager.tray_snapshot(&server_url).await;

    Ok(Bootstrapped {
        manager,
        app,
        protocols,
        listener,
        db_url: cfg.db_url,
        addr: cfg.addr,
        server_url,
        desktop_settings,
        initial_snapshot,
        run_tray,
    })
}

/// Says how inbound auth (#108) is set up, loudly when the API is open to the network.
fn log_auth(auth: &oort_server::auth::AuthConfig, addr: std::net::SocketAddr) {
    use oort_server::auth::AuthMode;
    match auth.mode {
        AuthMode::None if !addr.ip().is_loopback() && !auth.allow_unauthenticated => {
            tracing::warn!(
                "!!! listening on {addr} WITHOUT authentication: anyone who can reach this port \
                 can read chats, use your providers and run commands. Configure \
                 --auth-password-hash-file (see `oort-server hash-password`), --api-token-file or \
                 --auth-mode proxy, or pass --allow-unauthenticated if something else guards it."
            );
        }
        AuthMode::None => tracing::debug!("inbound auth: off"),
        AuthMode::Token if auth.api_tokens.is_empty() => tracing::warn!(
            "inbound auth: token mode without --api-token; only tokens created in Settings → Security are accepted"
        ),
        mode => tracing::info!(
            mode = mode.as_str(),
            trusted_proxies = ?auth.trusted_proxies.iter().map(ToString::to_string).collect::<Vec<_>>(),
            "inbound auth enabled"
        ),
    }
}

/// `oort-server hash-password`: the Argon2id hash for `--auth-password-hash`.
mod hash_password {
    use std::io::{BufRead, IsTerminal, Write};

    pub fn run() -> Result<(), Box<dyn std::error::Error>> {
        let stdin = std::io::stdin();
        let tty = stdin.is_terminal();
        let read = |prompt: &str| -> std::io::Result<String> {
            if tty {
                eprint!("{prompt}");
                std::io::stderr().flush()?;
            }
            let _echo = tty.then(EchoOff::new);
            let mut line = String::new();
            stdin.lock().read_line(&mut line)?;
            if tty {
                eprintln!();
            }
            Ok(line.trim_end_matches(['\r', '\n']).to_string())
        };
        let password = read("Password: ")?;
        if tty && read("Repeat: ")? != password {
            return Err("passwords do not match".into());
        }
        if password.is_empty() {
            return Err("empty password".into());
        }
        if password.chars().count() < 8 {
            eprintln!("warning: passwords shorter than 8 characters are easy to guess");
        }
        println!("{}", oort_server::auth::hash_password(&password)?);
        Ok(())
    }

    /// Turns terminal echo off until dropped.
    struct EchoOff {
        #[cfg(unix)]
        saved: Option<libc::termios>,
    }

    impl EchoOff {
        #[cfg(unix)]
        fn new() -> Self {
            // SAFETY: plain termios calls on stdin with a zeroed struct `tcgetattr` fills in.
            unsafe {
                let mut t: libc::termios = std::mem::zeroed();
                if libc::tcgetattr(libc::STDIN_FILENO, &mut t) != 0 {
                    return Self { saved: None };
                }
                let saved = t;
                t.c_lflag &= !libc::ECHO;
                libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &t);
                Self { saved: Some(saved) }
            }
        }

        #[cfg(not(unix))]
        fn new() -> Self {
            Self {}
        }
    }

    impl Drop for EchoOff {
        fn drop(&mut self) {
            #[cfg(unix)]
            if let Some(t) = self.saved {
                // SAFETY: restores the attributes read in `new`.
                unsafe {
                    libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &t);
                }
            }
        }
    }
}

async fn run_server_headless(boot: Bootstrapped) -> Result<(), Box<dyn std::error::Error>> {
    // Handlers are installed before anything is served.
    let mut signals = Signals::new()?;
    tracing::info!(
        db = %boot.db_url,
        "Listening on {} ({})",
        boot.addr,
        boot.protocols.describe()
    );
    let on_signal = boot.manager.clone();
    serve(boot.listener, boot.app, boot.protocols, async move {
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
    boot.manager.shutdown().await;
    Ok(())
}

async fn run_server_with_tray(
    boot: Bootstrapped,
    shutdown: CancellationToken,
    tx: watch::Sender<TraySnapshot>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut signals = Signals::new()?;
    tracing::info!(
        db = %boot.db_url,
        "Listening on {} ({})",
        boot.addr,
        boot.protocols.describe()
    );

    // Wire OS signals into the shared shutdown token.
    let sig_shutdown = shutdown.clone();
    tokio::spawn(async move {
        tokio::select! {
            _ = sig_shutdown.cancelled() => return,
            _ = signals.recv() => {
                tracing::info!("shutting down (send the signal again to force)");
                sig_shutdown.cancel();
            }
        }
        signals.recv().await;
        tracing::warn!("forced exit");
        std::process::exit(130);
    });

    // Periodically refresh tray icon state and session menu entries.
    let poll_manager = boot.manager.clone();
    let poll_url = boot.server_url.clone();
    let poll_shutdown = shutdown.clone();
    let poller = tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_millis(1500));
        loop {
            tokio::select! {
                _ = poll_shutdown.cancelled() => break,
                _ = interval.tick() => {
                    let snap = poll_manager.tray_snapshot(&poll_url).await;
                    let _ = tx.send_if_modified(|cur| {
                        if *cur == snap {
                            false
                        } else {
                            *cur = snap;
                            true
                        }
                    });
                }
            }
        }
    });

    let on_signal = boot.manager.clone();
    let serve_shutdown = shutdown.clone();
    serve(boot.listener, boot.app, boot.protocols, async move {
        serve_shutdown.cancelled().await;
        on_signal.closing().cancel();
    })
    .await;

    poller.abort();
    boot.manager.shutdown().await;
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

/// Running as the macOS `Oort.app` bundle (`Oort.app/Contents/MacOS/oort-server`).
///
/// Finder and login items start the app with `/` as its working directory, where the relative
/// defaults (`sqlite://oort.db`, the `.` workspace, `./skills`) cannot work. The app therefore
/// runs in `~/Library/Application Support/Oort` and logs to `~/Library/Logs/Oort`.
mod app_bundle {
    pub struct AppBundle {
        /// `~/Library/Logs/Oort/oort-server.log`, when it could be opened.
        pub log_file: Option<std::fs::File>,
    }

    #[cfg(target_os = "macos")]
    pub fn prepare() -> Result<Option<AppBundle>, Box<dyn std::error::Error>> {
        use std::path::PathBuf;

        let exe = std::env::current_exe()?;
        let in_bundle = exe
            .parent()
            .filter(|d| d.ends_with("Contents/MacOS"))
            .and_then(|d| d.parent()?.parent())
            .is_some_and(|app| app.extension().is_some_and(|e| e == "app"));
        if !in_bundle {
            return Ok(None);
        }
        let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
            return Ok(None);
        };
        let data = home.join("Library/Application Support/Oort");
        std::fs::create_dir_all(&data).map_err(|e| format!("create {}: {e}", data.display()))?;
        std::env::set_current_dir(&data).map_err(|e| format!("cd {}: {e}", data.display()))?;

        let logs = home.join("Library/Logs/Oort");
        let log_file = std::fs::create_dir_all(&logs).ok().and_then(|()| {
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(logs.join("oort-server.log"))
                .ok()
        });
        Ok(Some(AppBundle { log_file }))
    }

    #[cfg(not(target_os = "macos"))]
    pub fn prepare() -> Result<Option<AppBundle>, Box<dyn std::error::Error>> {
        Ok(None)
    }
}
