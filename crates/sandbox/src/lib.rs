//! `oort-sandbox`: pluggable OS-level isolation for shell commands.
//!
//! The abstraction is *command transformation*: a [`SandboxDriver`] takes a [`CommandSpec`]
//! (program, args, cwd, env) plus a [`SandboxPolicy`] and returns the [`WrappedCommand`] to
//! spawn instead (e.g. `bwrap … -- sh -c …`). Callers keep owning the process: timeouts,
//! process groups and cancellation work the same whether or not a command is wrapped.
//!
//! Built-in drivers:
//! - [`driver::SeatbeltDriver`] — macOS `sandbox-exec` with a generated `.sbpl` profile.
//! - [`driver::BwrapDriver`] — Linux `bubblewrap` (unprivileged user namespaces).
//! - [`driver::SrtDriver`] — Anthropic `sandbox-runtime` (`srt`) with a temp settings JSON;
//!   the only driver that filters egress by domain.
//! - [`driver::DockerDriver`] — `docker` / `podman` disposable containers.
//! - [`driver::NoopDriver`] — pass-through, explicitly unsandboxed.

pub mod detect;
pub mod driver;
pub mod policy;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

pub use policy::{NetworkMode, SandboxPolicy};

/// A process to spawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandSpec {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    /// Extra environment variables set on top of the inherited environment.
    pub env: BTreeMap<String, String>,
}

impl CommandSpec {
    /// `sh -c <command>` (or `cmd /C` on Windows) in `cwd`.
    pub fn shell(command: &str, cwd: impl Into<PathBuf>) -> Self {
        let (program, flag) = if cfg!(windows) {
            ("cmd", "/C")
        } else {
            ("sh", "-c")
        };
        Self {
            program: program.into(),
            args: vec![flag.into(), command.into()],
            cwd: cwd.into(),
            env: BTreeMap::new(),
        }
    }

    /// Runs this spec in the background, ignoring its output (reaped on a helper thread).
    pub fn spawn_detached(&self) {
        let mut cmd = std::process::Command::new(&self.program);
        cmd.args(&self.args)
            .current_dir(&self.cwd)
            .envs(&self.env)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        if let Ok(mut child) = cmd.spawn() {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
    }

    /// A `tokio` command for this spec (stdio and process group are the caller's).
    pub fn to_tokio(&self) -> tokio::process::Command {
        let mut c = tokio::process::Command::new(&self.program);
        c.args(&self.args).current_dir(&self.cwd).envs(&self.env);
        c
    }
}

/// A temporary file (profile, settings) removed when dropped.
#[derive(Debug)]
pub struct TempGuard(PathBuf);

impl TempGuard {
    /// Writes `contents` to a fresh file in the temp dir named `oort-sandbox-<uuid><suffix>`.
    pub fn write(suffix: &str, contents: &[u8]) -> Result<Self, SandboxError> {
        let path = std::env::temp_dir().join(format!(
            "oort-sandbox-{}{suffix}",
            uuid::Uuid::now_v7().simple()
        ));
        std::fs::write(&path, contents)
            .map_err(|e| SandboxError::Io(format!("{}: {e}", path.display())))?;
        Ok(Self(path))
    }

    pub fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TempGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// The command to spawn plus files that must outlive the child process.
#[derive(Debug)]
pub struct WrappedCommand {
    pub spec: CommandSpec,
    pub guards: Vec<TempGuard>,
    /// Run after the child was killed (timeout, cancel) when killing the spawned process alone
    /// does not stop the work — e.g. `docker rm -f <name>` for a container.
    pub cleanup: Option<CommandSpec>,
}

impl WrappedCommand {
    pub fn plain(spec: CommandSpec) -> Self {
        Self {
            spec,
            guards: Vec::new(),
            cleanup: None,
        }
    }

    /// Starts [`Self::cleanup`] detached, if any (works outside a runtime too).
    pub fn spawn_cleanup(&self) {
        if let Some(c) = &self.cleanup {
            c.spawn_detached();
        }
    }
}

#[derive(Debug, Clone, thiserror::Error, PartialEq, Eq)]
pub enum SandboxError {
    #[error("sandbox driver `{0}` is unavailable: {1}")]
    Unavailable(String, String),
    #[error("sandbox policy is not supported: {0}")]
    Unsupported(String),
    #[error("sandbox i/o: {0}")]
    Io(String),
}

/// What a driver enforces.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capabilities {
    /// Writes confined to `writable_roots`, `deny_read` hidden.
    pub filesystem: bool,
    /// `NetworkMode::Disabled` is enforced.
    pub network: bool,
    /// `NetworkMode::AllowDomains` is enforced (others fall back to blocking all egress).
    pub domain_filter: bool,
}

/// Result of [`SandboxDriver::probe`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum SandboxAvailability {
    Available {
        /// Resolved executable (e.g. `/usr/bin/bwrap`).
        path: Option<String>,
        /// Version or other short detail.
        detail: Option<String>,
    },
    Unavailable {
        reason: String,
        /// A command that may fix it (e.g. a sysctl), shown with a copy button.
        hint: Option<String>,
    },
}

impl SandboxAvailability {
    pub fn is_available(&self) -> bool {
        matches!(self, SandboxAvailability::Available { .. })
    }
}

/// One isolation backend.
#[async_trait]
pub trait SandboxDriver: Send + Sync {
    /// Stable identifier: `seatbelt`, `bwrap`, `srt`, `docker`, `none`.
    fn id(&self) -> &'static str;

    /// What this driver enforces when available.
    fn capabilities(&self) -> Capabilities;

    /// Whether this driver is usable on this host.
    async fn probe(&self) -> SandboxAvailability;

    /// `cmd` wrapped so that it runs under `policy`.
    fn wrap(
        &self,
        cmd: &CommandSpec,
        policy: &SandboxPolicy,
    ) -> Result<WrappedCommand, SandboxError>;
}

// ----- settings ------------------------------------------------------------------------------

/// Which driver the user selected.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DriverKind {
    /// Seatbelt on macOS, Bubblewrap on Linux, otherwise unsandboxed.
    #[default]
    Auto,
    Seatbelt,
    Bwrap,
    Srt,
    Docker,
    /// Sandboxing turned off.
    None,
}

impl DriverKind {
    pub const ALL: [DriverKind; 6] = [
        DriverKind::Auto,
        DriverKind::Seatbelt,
        DriverKind::Bwrap,
        DriverKind::Srt,
        DriverKind::Docker,
        DriverKind::None,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            DriverKind::Auto => "auto",
            DriverKind::Seatbelt => "seatbelt",
            DriverKind::Bwrap => "bwrap",
            DriverKind::Srt => "srt",
            DriverKind::Docker => "docker",
            DriverKind::None => "none",
        }
    }

    /// The native driver `Auto` resolves to on this OS.
    pub fn native() -> DriverKind {
        if cfg!(target_os = "macos") {
            DriverKind::Seatbelt
        } else if cfg!(target_os = "linux") {
            DriverKind::Bwrap
        } else {
            DriverKind::None
        }
    }
}

/// Default network mode for sandboxed commands.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DefaultNetwork {
    #[default]
    Disabled,
    /// `allowed_domains` only (drivers without domain filtering block everything).
    AllowDomains,
    Full,
}

/// Persisted user settings (`Settings → Sandbox`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SandboxSettings {
    pub driver: DriverKind,
    pub network: DefaultNetwork,
    /// Approve offline sandboxed `run_command` calls without asking.
    pub auto_approve_offline: bool,
    pub allow_local_binding: bool,
    /// Extra writable directories (`~` expanded).
    pub extra_writable: Vec<String>,
    /// Extra paths hidden from commands (`~` expanded), on top of the defaults.
    pub extra_deny_read: Vec<String>,
    /// Extra write-protected paths: absolute, or relative to each writable workspace root.
    pub extra_deny_write: Vec<String>,
    /// Egress allowlist for `DefaultNetwork::AllowDomains` (srt).
    pub allowed_domains: Vec<String>,
    /// `srt` executable (default: found on `PATH`).
    pub srt_path: Option<String>,
    /// `docker` or `podman` executable (default: whichever is found on `PATH`).
    pub docker_binary: Option<String>,
    pub docker_image: String,
}

pub const DEFAULT_DOCKER_IMAGE: &str = "docker.io/library/debian:stable-slim";

impl Default for SandboxSettings {
    fn default() -> Self {
        Self {
            driver: DriverKind::Auto,
            network: DefaultNetwork::Disabled,
            auto_approve_offline: false,
            allow_local_binding: true,
            extra_writable: Vec::new(),
            extra_deny_read: Vec::new(),
            extra_deny_write: Vec::new(),
            allowed_domains: Vec::new(),
            srt_path: None,
            docker_binary: None,
            docker_image: DEFAULT_DOCKER_IMAGE.into(),
        }
    }
}

/// Builds the driver for `kind` (Auto resolves to the native driver).
pub fn make_driver(kind: DriverKind, settings: &SandboxSettings) -> Arc<dyn SandboxDriver> {
    match kind {
        DriverKind::Auto => make_driver(DriverKind::native(), settings),
        DriverKind::Seatbelt => Arc::new(driver::SeatbeltDriver::default()),
        DriverKind::Bwrap => Arc::new(driver::BwrapDriver::default()),
        DriverKind::Srt => Arc::new(driver::SrtDriver::new(settings.srt_path.clone())),
        DriverKind::Docker => Arc::new(driver::DockerDriver::new(
            settings.docker_binary.clone(),
            settings.docker_image.clone(),
        )),
        DriverKind::None => Arc::new(driver::NoopDriver),
    }
}

// ----- active sandbox ------------------------------------------------------------------------

/// The resolved sandbox: settings plus the driver commands are wrapped with.
pub struct ActiveSandbox {
    pub settings: SandboxSettings,
    /// The driver the settings selected (even when it is unavailable).
    pub selected: Arc<dyn SandboxDriver>,
    pub availability: SandboxAvailability,
}

impl std::fmt::Debug for ActiveSandbox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ActiveSandbox")
            .field("settings", &self.settings)
            .field("selected", &self.selected.id())
            .field("availability", &self.availability)
            .finish()
    }
}

impl ActiveSandbox {
    /// Probes the selected driver.
    pub async fn resolve(settings: SandboxSettings) -> Self {
        let selected = make_driver(settings.driver, &settings);
        let availability = selected.probe().await;
        if let SandboxAvailability::Unavailable { reason, .. } = &availability
            && settings.driver != DriverKind::None
        {
            tracing::warn!(driver = selected.id(), %reason, "sandbox driver unavailable; commands run unsandboxed");
        }
        Self {
            settings,
            selected,
            availability,
        }
    }

    /// No sandboxing at all.
    pub fn disabled() -> Self {
        Self {
            settings: SandboxSettings {
                driver: DriverKind::None,
                ..Default::default()
            },
            selected: Arc::new(driver::NoopDriver),
            availability: SandboxAvailability::Unavailable {
                reason: "sandbox disabled".into(),
                hint: None,
            },
        }
    }

    /// Whether commands are actually wrapped (a real driver that probed available).
    pub fn enforcing(&self) -> bool {
        self.selected.id() != "none" && self.availability.is_available()
    }

    /// The network mode for one command; `requested_network` is the call's `network: true`.
    pub fn network_for(&self, requested_network: bool) -> NetworkMode {
        if requested_network {
            return NetworkMode::Full;
        }
        match self.settings.network {
            DefaultNetwork::Disabled => NetworkMode::Disabled,
            DefaultNetwork::Full => NetworkMode::Full,
            DefaultNetwork::AllowDomains => {
                if self.selected.capabilities().domain_filter
                    && !self.settings.allowed_domains.is_empty()
                {
                    NetworkMode::AllowDomains(self.settings.allowed_domains.clone())
                } else {
                    NetworkMode::Disabled
                }
            }
        }
    }

    /// How a command with these flags would run.
    pub fn mode_for(&self, requested_network: bool, unsandboxed: bool) -> CommandMode {
        if unsandboxed || !self.enforcing() {
            return CommandMode::Unsandboxed;
        }
        CommandMode::Sandboxed {
            driver: self.selected.id(),
            network: self.network_for(requested_network),
        }
    }

    /// Whether an offline sandboxed command may skip human approval.
    pub fn auto_approves(&self, requested_network: bool, unsandboxed: bool) -> bool {
        self.settings.auto_approve_offline
            && matches!(
                self.mode_for(requested_network, unsandboxed),
                CommandMode::Sandboxed {
                    network: NetworkMode::Disabled,
                    ..
                }
            )
    }
}

/// How one command runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandMode {
    Sandboxed {
        driver: &'static str,
        network: NetworkMode,
    },
    Unsandboxed,
}

impl CommandMode {
    /// `bwrap (offline)`, `none (unsandboxed)` — the line tools print and UIs parse.
    pub fn label(&self) -> String {
        match self {
            CommandMode::Sandboxed { driver, network } => format!("{driver} ({})", network.label()),
            CommandMode::Unsandboxed => "none (unsandboxed)".into(),
        }
    }

    pub fn is_sandboxed(&self) -> bool {
        matches!(self, CommandMode::Sandboxed { .. })
    }
}

/// Shared, swappable [`ActiveSandbox`] (settings changes apply to the next command).
#[derive(Clone)]
pub struct SandboxHandle(Arc<RwLock<Arc<ActiveSandbox>>>);

impl Default for SandboxHandle {
    fn default() -> Self {
        Self::new(ActiveSandbox::disabled())
    }
}

impl std::fmt::Debug for SandboxHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("SandboxHandle")
            .field(&self.current())
            .finish()
    }
}

impl SandboxHandle {
    pub fn new(active: ActiveSandbox) -> Self {
        Self(Arc::new(RwLock::new(Arc::new(active))))
    }

    pub fn current(&self) -> Arc<ActiveSandbox> {
        self.0.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn set(&self, active: ActiveSandbox) {
        *self.0.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(active);
    }
}

// ----- output diagnostics --------------------------------------------------------------------

/// Why a sandboxed command probably failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockKind {
    Network,
    Filesystem,
}

impl BlockKind {
    pub fn as_str(self) -> &'static str {
        match self {
            BlockKind::Network => "network",
            BlockKind::Filesystem => "filesystem",
        }
    }
}

const NETWORK_MARKERS: &[&str] = &[
    "could not resolve host",
    "temporary failure in name resolution",
    "name or service not known",
    "nodename nor servname",
    "network is unreachable",
    "failed to lookup address",
    "dns error",
    "enotfound",
    "eai_again",
    "couldn't resolve",
    "could not resolve",
    "no route to host",
    "network unreachable",
];

const FILESYSTEM_MARKERS: &[&str] = &[
    "read-only file system",
    "operation not permitted",
    "erofs",
    "eperm",
    "permission denied",
];

/// Guesses whether a failed sandboxed command was stopped by the sandbox.
pub fn diagnose_block(output: &str, network: &NetworkMode) -> Option<BlockKind> {
    let lower = output.to_ascii_lowercase();
    if !matches!(network, NetworkMode::Full) && NETWORK_MARKERS.iter().any(|m| lower.contains(m)) {
        return Some(BlockKind::Network);
    }
    if FILESYSTEM_MARKERS.iter().any(|m| lower.contains(m)) {
        return Some(BlockKind::Filesystem);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_defaults_and_partial_json() {
        let s: SandboxSettings =
            serde_json::from_value(serde_json::json!({"driver": "bwrap"})).unwrap();
        assert_eq!(s.driver, DriverKind::Bwrap);
        assert_eq!(s.network, DefaultNetwork::Disabled);
        assert!(s.allow_local_binding);
        assert_eq!(s.docker_image, DEFAULT_DOCKER_IMAGE);
    }

    #[test]
    fn modes_and_auto_approval() {
        let mut a = ActiveSandbox {
            settings: SandboxSettings {
                auto_approve_offline: true,
                ..Default::default()
            },
            selected: Arc::new(driver::BwrapDriver::default()),
            availability: SandboxAvailability::Available {
                path: None,
                detail: None,
            },
        };
        assert!(a.auto_approves(false, false));
        assert!(!a.auto_approves(true, false));
        assert!(!a.auto_approves(false, true));
        assert_eq!(a.mode_for(false, false).label(), "bwrap (offline)");
        assert_eq!(a.mode_for(true, false).label(), "bwrap (network)");
        // AllowDomains on a driver without domain filtering blocks everything.
        a.settings.network = DefaultNetwork::AllowDomains;
        a.settings.allowed_domains = vec!["crates.io".into()];
        assert_eq!(a.network_for(false), NetworkMode::Disabled);
        a.availability = SandboxAvailability::Unavailable {
            reason: "x".into(),
            hint: None,
        };
        assert_eq!(a.mode_for(false, false), CommandMode::Unsandboxed);
        assert!(!a.auto_approves(false, false));
    }

    #[test]
    fn diagnoses_blocks() {
        assert_eq!(
            diagnose_block(
                "curl: (6) Could not resolve host: example.com",
                &NetworkMode::Disabled
            ),
            Some(BlockKind::Network)
        );
        assert_eq!(
            diagnose_block(
                "touch: cannot touch '/etc/x': Read-only file system",
                &NetworkMode::Disabled
            ),
            Some(BlockKind::Filesystem)
        );
        assert_eq!(
            diagnose_block("assertion failed", &NetworkMode::Disabled),
            None
        );
    }
}
