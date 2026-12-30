//! Keeping the node running in the background: `oort-node service install` registers it with
//! systemd, launchd or, on Windows, the programs started at sign-in.
//!
//! What is registered only names this program and its configuration. What the node exposes is in
//! [`Options`], next to the configuration, so it is the same after every start.

#[cfg(any(target_os = "macos", test))]
mod launchd;
#[cfg(any(not(any(target_os = "macos", windows)), test))]
mod systemd;
#[cfg(any(windows, test))]
mod windows;

#[cfg(target_os = "macos")]
use launchd as platform;
#[cfg(not(any(target_os = "macos", windows)))]
use systemd as platform;
#[cfg(windows)]
use windows as platform;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::config;
use crate::status::{self, State};

/// How long `install` waits to report whether the node got through.
const CONNECT_WAIT: Duration = Duration::from_secs(20);

/// What the background node exposes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Options {
    pub roots: Vec<PathBuf>,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub no_exec: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// The program and configuration a service manager starts.
pub struct Launch {
    pub exe: PathBuf,
    /// Absolute.
    pub config: PathBuf,
}

impl Launch {
    fn new(config: &Path) -> Result<Self, String> {
        Ok(Self {
            exe: std::env::current_exe().map_err(|e| format!("cannot find this program: {e}"))?,
            config: std::path::absolute(config)
                .map_err(|e| format!("{}: {e}", config.display()))?,
        })
    }
}

fn file(config: &Path) -> PathBuf {
    config.with_extension("service.json")
}

/// The saved options; `None` when no service is installed.
pub fn options(config: &Path) -> Result<Option<Options>, String> {
    let path = file(config);
    match std::fs::read(&path) {
        Ok(b) => serde_json::from_slice(&b)
            .map(Some)
            .map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// Registers the node, already paired, and starts it.
pub async fn install(config: &Path, options: &Options) -> Result<(), String> {
    let path = file(config);
    let before = self::options(config).ok().flatten();
    config::write_private(&path, options).map_err(|e| format!("{}: {e}", path.display()))?;
    if let Err(e) = start(config).await {
        // As it was: `status` must not name a service that is not there.
        let _ = match before {
            Some(o) => config::write_private(&path, &o),
            None => std::fs::remove_file(&path),
        };
        return Err(e);
    }
    println!("Installed: oort-node now runs in the background and starts again by itself.");
    println!("Remove it with `oort-node service uninstall`.");
    Ok(())
}

/// Starts it again, after an update for example, with the options it was installed with.
pub async fn restart(config: &Path) -> Result<(), String> {
    if options(config)?.is_none() {
        return Err("no service is installed; see `oort-node service install --help`".into());
    }
    start(config).await
}

pub fn uninstall(config: &Path) -> Result<(), String> {
    if options(config)?.is_none() {
        return Err("no service is installed".into());
    }
    platform::uninstall(&Launch::new(config)?)?;
    let path = file(config);
    std::fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    println!("Removed. This machine stays paired; `oort-node connect` still works.");
    Ok(())
}

async fn start(config: &Path) -> Result<(), String> {
    let launch = Launch::new(config)?;
    let before = status::running(config).map(|s| s.pid);
    for note in platform::start(&launch)? {
        println!("{note}");
    }
    let started = tokio::time::Instant::now();
    let mut last = None;
    while started.elapsed() < CONNECT_WAIT {
        tokio::time::sleep(Duration::from_millis(200)).await;
        let Some(s) = status::running(config).filter(|s| Some(s.pid) != before) else {
            continue;
        };
        if s.state == State::Connected {
            println!("Connected. Serving {}.", s.roots.join(", "));
            return Ok(());
        }
        last = s.error.or(last);
    }
    println!(
        "Started, but not connected yet{}. It keeps trying; the log is in {}.",
        last.map(|e| format!(" ({e})")).unwrap_or_default(),
        platform::log_hint(&launch)
    );
    Ok(())
}

/// Runs a service manager's command; its output is the error.
fn call(command: &mut Command) -> Result<(), String> {
    let name = command.get_program().to_string_lossy().into_owned();
    let out = command.output().map_err(|e| format!("{name}: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let text = [out.stderr, out.stdout]
        .iter()
        .map(|b| String::from_utf8_lossy(b).trim().to_string())
        .find(|t| !t.is_empty())
        .unwrap_or_else(|| out.status.to_string());
    Err(format!("{name}: {text}"))
}

#[cfg(unix)]
fn is_root() -> bool {
    // SAFETY: reads a number and cannot fail.
    unsafe { libc::geteuid() == 0 }
}

/// The `PATH` of this shell: a service manager's own is short, and external agents, `git` and
/// commands would not be found.
#[cfg(unix)]
fn path_env() -> Option<String> {
    std::env::var("PATH")
        .ok()
        .filter(|p| !p.is_empty() && !p.contains('\n'))
}

/// A path as text for a unit file or plist, which must not lose characters.
#[cfg(any(unix, test))]
fn text(path: &Path) -> Result<&str, String> {
    path.to_str()
        .filter(|p| !p.contains(['\n', '\r']))
        .ok_or_else(|| format!("{}: not usable in a service definition", path.display()))
}

#[cfg(unix)]
fn write(path: &Path, content: &str) -> Result<(), String> {
    let dir = path.parent().unwrap_or(path);
    std::fs::create_dir_all(dir)
        .and_then(|()| std::fs::write(path, content))
        .map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(unix)]
fn remove(path: &Path) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("{}: {e}", path.display()))
        }
        _ => Ok(()),
    }
}

/// On Windows, leaves the console the process was started in; elsewhere there is none to leave.
/// `Ok(false)`: a hidden copy goes on, and this process should end.
pub fn detach(config: &Path) -> Result<bool, String> {
    #[cfg(windows)]
    return windows::detach(&Launch::new(config)?);
    #[cfg(not(windows))]
    {
        let _ = config;
        Ok(true)
    }
}

/// Returns when `uninstall` or a new `start` asks the background node to end; elsewhere than on
/// Windows the service manager sends a signal instead.
pub async fn stop_requested(config: &Path) {
    #[cfg(windows)]
    windows::stop_requested(config).await;
    #[cfg(not(windows))]
    {
        let _ = config;
        std::future::pending::<()>().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_are_kept_beside_the_configuration() {
        let dir = crate::tests::temp_dir("service");
        let config = dir.join("config.json");
        assert_eq!(options(&config), Ok(None));
        let o = Options {
            roots: vec![dir.clone()],
            read_only: true,
            no_exec: false,
            name: None,
        };
        config::write_private(&file(&config), &o).unwrap();
        assert_eq!(options(&config), Ok(Some(o)));
        assert!(uninstall(&dir.join("other.json")).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
