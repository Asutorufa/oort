//! Runtime capability probing: executables on `PATH` and short trial runs.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::{Capabilities, DriverKind, SandboxAvailability, SandboxSettings, make_driver};

const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// The first `name` found on `PATH` (or `name` itself when it is a path to a file).
pub fn find_executable(name: &str) -> Option<PathBuf> {
    let candidate = Path::new(name);
    if candidate.components().count() > 1 {
        return candidate.is_file().then(|| candidate.to_path_buf());
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .flat_map(|dir| {
            let base = dir.join(name);
            #[cfg(windows)]
            let alts = vec![base.with_extension("exe"), base.with_extension("cmd"), base];
            #[cfg(not(windows))]
            let alts = vec![base];
            alts
        })
        .find(|p| p.is_file())
}

/// Output of a probe run.
#[derive(Debug, Clone)]
pub struct ProbeRun {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

/// Runs `program args…` with no stdin and a short timeout.
pub async fn run_probe(program: &Path, args: &[&str]) -> Result<ProbeRun, String> {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    match tokio::time::timeout(PROBE_TIMEOUT, cmd.output()).await {
        Err(_) => Err(format!("`{}` timed out", program.display())),
        Ok(Err(e)) => Err(format!("`{}`: {e}", program.display())),
        Ok(Ok(out)) => Ok(ProbeRun {
            success: out.status.success(),
            stdout: String::from_utf8_lossy(&out.stdout).trim().to_string(),
            stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        }),
    }
}

/// One driver's status for `Settings → Sandbox`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DriverStatus {
    pub kind: DriverKind,
    /// The concrete driver id (`Auto` reports the native one).
    pub driver: String,
    pub capabilities: Capabilities,
    pub availability: SandboxAvailability,
}

/// Probes every driver kind with the given settings.
pub async fn probe_all(settings: &SandboxSettings) -> Vec<DriverStatus> {
    let mut out = Vec::new();
    for kind in DriverKind::ALL {
        let driver = make_driver(kind, settings);
        let availability = driver.probe().await;
        out.push(DriverStatus {
            kind,
            driver: driver.id().to_string(),
            capabilities: driver.capabilities(),
            availability,
        });
    }
    out
}

/// The current OS name (`linux`, `macos`, `windows`, …).
pub fn platform() -> &'static str {
    std::env::consts::OS
}
