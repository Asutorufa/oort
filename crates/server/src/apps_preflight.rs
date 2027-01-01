//! `GET /api/apps/preflight?runtime=npx&chrome=true` (#262): before a Connect My Apps card
//! starts a local connector, checks that its runtime (`npx` / `uvx`) is on `PATH` and, for the
//! browser card, that Chrome or Chromium is installed. Says what to install instead of letting
//! the connector fail with a raw spawn error.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::Router;
use axum::extract::{Json, Query, State};
use axum::routing::get;
use serde::{Deserialize, Serialize};

use crate::api::ApiError;
use crate::manager::SessionManager;

type AppState = Arc<SessionManager>;

/// The runtimes a card may ask about, and where to get them.
const RUNTIMES: [(&str, &str); 2] = [
    ("npx", "https://nodejs.org/en/download"),
    (
        "uvx",
        "https://docs.astral.sh/uv/getting-started/installation/",
    ),
];
pub const CHROME_URL: &str = "https://www.google.com/chrome/";

pub fn routes() -> Router<AppState> {
    Router::new().route("/apps/preflight", get(preflight))
}

#[derive(Debug, Deserialize)]
struct PreflightQuery {
    runtime: String,
    #[serde(default)]
    chrome: bool,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Found {
    pub found: bool,
    pub path: Option<String>,
    /// Where to install it from.
    pub install_url: &'static str,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Preflight {
    pub ok: bool,
    pub runtime: Found,
    pub chrome: Option<Found>,
}

async fn preflight(
    State(_): State<AppState>,
    Query(q): Query<PreflightQuery>,
) -> Result<Json<Preflight>, ApiError> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    check(&q.runtime, q.chrome, &path).map(Json)
}

pub fn check(runtime: &str, chrome: bool, path: &std::ffi::OsStr) -> Result<Preflight, ApiError> {
    let (_, install_url) = RUNTIMES
        .iter()
        .find(|(name, _)| *name == runtime)
        .ok_or_else(|| ApiError::BadRequest(format!("unknown runtime `{runtime}`")))?;
    let found = |p: Option<PathBuf>, install_url| Found {
        found: p.is_some(),
        path: p.map(|p| p.display().to_string()),
        install_url,
    };
    let runtime = found(find_on_path(runtime, path), install_url);
    let chrome = chrome.then(|| found(find_chrome(path), CHROME_URL));
    Ok(Preflight {
        ok: runtime.found && chrome.as_ref().is_none_or(|c| c.found),
        runtime,
        chrome,
    })
}

/// The first `name` executable on `path` (with Windows' `.exe` / `.cmd` / `.bat`).
pub fn find_on_path(name: &str, path: &std::ffi::OsStr) -> Option<PathBuf> {
    let exts: &[&str] = if cfg!(windows) {
        &["", ".exe", ".cmd", ".bat"]
    } else {
        &[""]
    };
    std::env::split_paths(path).find_map(|dir| {
        exts.iter()
            .map(|ext| dir.join(format!("{name}{ext}")))
            .find(|p| is_executable(p))
    })
}

fn is_executable(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        p.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        p.is_file()
    }
}

/// Chrome or Chromium: on `PATH`, else where installers put it.
fn find_chrome(path: &std::ffi::OsStr) -> Option<PathBuf> {
    const NAMES: [&str; 6] = [
        "google-chrome",
        "google-chrome-stable",
        "chromium",
        "chromium-browser",
        "chrome",
        "google-chrome-beta",
    ];
    if let Some(p) = NAMES.iter().find_map(|n| find_on_path(n, path)) {
        return Some(p);
    }
    let mut known: Vec<PathBuf> = vec![];
    if cfg!(target_os = "macos") {
        known.push("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome".into());
        known.push("/Applications/Chromium.app/Contents/MacOS/Chromium".into());
        if let Some(home) = std::env::var_os("HOME") {
            known.push(
                PathBuf::from(home)
                    .join("Applications/Google Chrome.app/Contents/MacOS/Google Chrome"),
            );
        }
    }
    if cfg!(windows) {
        for var in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
            if let Some(dir) = std::env::var_os(var) {
                known.push(PathBuf::from(dir).join(r"Google\Chrome\Application\chrome.exe"));
            }
        }
    }
    if cfg!(target_os = "linux") {
        known.push("/opt/google/chrome/chrome".into());
        known.push("/snap/bin/chromium".into());
    }
    known.into_iter().find(|p| p.is_file())
}

/// Any browser built on Chromium: Chrome or Chromium itself, else Edge or Brave.
pub(crate) fn find_chromium_based(path: &std::ffi::OsStr) -> Option<PathBuf> {
    const NAMES: [&str; 5] = [
        "microsoft-edge",
        "microsoft-edge-stable",
        "msedge",
        "brave-browser",
        "brave",
    ];
    if let Some(p) = find_chrome(path).or_else(|| NAMES.iter().find_map(|n| find_on_path(n, path)))
    {
        return Some(p);
    }
    let mut known: Vec<PathBuf> = vec![];
    if cfg!(target_os = "macos") {
        for app in ["Microsoft Edge", "Brave Browser"] {
            known.push(format!("/Applications/{app}.app/Contents/MacOS/{app}").into());
        }
    }
    if cfg!(windows) {
        for var in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
            if let Some(dir) = std::env::var_os(var).map(PathBuf::from) {
                known.push(dir.join(r"Microsoft\Edge\Application\msedge.exe"));
                known.push(dir.join(r"BraveSoftware\Brave-Browser\Application\brave.exe"));
            }
        }
    }
    if cfg!(target_os = "linux") {
        known.push("/opt/microsoft/msedge/msedge".into());
        known.push("/opt/brave.com/brave/brave".into());
        known.push("/snap/bin/brave".into());
    }
    known.into_iter().find(|p| p.is_file())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn finds_runtimes_and_chrome_on_path() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("oort-preflight-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let make = |name: &str, mode: u32| {
            let p = dir.join(name);
            std::fs::write(&p, "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        make("npx", 0o755);
        make("uvx", 0o644); // not executable: not found
        let path = dir.as_os_str();

        let npx = check("npx", false, path).unwrap();
        assert!(npx.ok && npx.runtime.found && npx.chrome.is_none());
        let uvx = check("uvx", false, path).unwrap();
        assert!(!uvx.ok && !uvx.runtime.found);
        assert!(uvx.runtime.install_url.contains("astral"));
        assert!(check("rm", false, path).is_err());

        make("chromium", 0o755);
        let browser = check("npx", true, path).unwrap();
        assert!(browser.ok);
        assert!(browser.chrome.unwrap().path.unwrap().ends_with("chromium"));

        // Others will do where any Chromium does, but Chrome comes first.
        make("brave", 0o755);
        let found = || find_chromium_based(path).unwrap();
        assert!(found().ends_with("chromium"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
