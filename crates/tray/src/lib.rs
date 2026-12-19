//! Optional native system tray icon and headless-safe desktop detection for `oort-server` (#115).
//!
//! - Pure-Rust D-Bus (`ksni`) on desktop Linux (zero GTK / `libappindicator` dependencies)
//! - Native `tray-icon` + `muda` on macOS and Windows
//! - Non-blocking [`detect_desktop_environment`] probe so headless Linux servers, SSH sessions,
//!   and Docker/Podman containers cleanly fall back to server-only mode.

pub mod autostart;
pub mod detect;
pub mod icon;

#[cfg(all(feature = "tray", target_os = "linux"))]
mod backend_linux;

#[cfg(all(feature = "tray", any(target_os = "macos", target_os = "windows")))]
mod backend_desktop;

use std::fmt;
use std::io::Write;
use std::process::{Command, Stdio};
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

pub use detect::{
    DesktopProbeResult, ProbeSignal, SignalStatus, backend_name, detect_desktop_environment,
    platform,
};

/// Controls whether `oort-server` attempts to initialize a native system tray icon.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrayMode {
    /// Enable tray only when [`detect_desktop_environment`] succeeds.
    #[default]
    Auto,
    /// Attempt tray init (`--tray`); warn and fall back to headless if unavailable.
    On,
    /// Skip tray initialization completely (`--no-tray`).
    Off,
}

impl TrayMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::On => "on",
            Self::Off => "off",
        }
    }
}

impl fmt::Display for TrayMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for TrayMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(Self::Auto),
            "on" | "1" | "true" | "yes" => Ok(Self::On),
            "off" | "0" | "false" | "no" => Ok(Self::Off),
            other => Err(format!(
                "invalid tray mode `{other}` (expected `auto`, `on`, or `off`)"
            )),
        }
    }
}

fn default_true() -> bool {
    true
}

/// Persistent desktop & system tray preferences (`Settings → Desktop & tray`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DesktopSettings {
    /// `auto` | `on` | `off` (can be overridden per launch by `--tray` / `--no-tray`).
    pub tray_mode: TrayMode,
    /// Hide the Dock icon and keep `oort-server` in the macOS menu bar (`LSUIElement` / Accessory policy).
    #[serde(default = "default_true")]
    pub background_mode: bool,
    /// Automatically start Oort at OS login.
    #[serde(default)]
    pub launch_at_login: bool,
    /// Open the default browser to the server URL when the tray starts.
    #[serde(default)]
    pub open_browser_on_launch: bool,
    /// The web UI's view mode (#255): `everyday` or `workbench`. `None` until the user picks
    /// one, which is what offers the first-run choice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui_mode: Option<UiMode>,
}

/// The web UI's presentation layer (#255). Purely cosmetic: approvals, sandboxing and plugin
/// policies are enforced the same in both.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiMode {
    /// Consumer view: bots, memories, routines and connected apps; IDE chrome hidden.
    Everyday,
    /// The full engineering workbench.
    Workbench,
}

impl Default for DesktopSettings {
    fn default() -> Self {
        Self {
            tray_mode: TrayMode::Auto,
            background_mode: true,
            launch_at_login: false,
            open_browser_on_launch: false,
            ui_mode: None,
        }
    }
}

/// Visual state of the system tray icon.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrayIconState {
    #[default]
    Idle,
    Active,
    NeedsApproval,
}

/// A single session entry displayed in the tray context menu.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraySessionItem {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    pub url: String,
}

/// Live status snapshot rendered by the native tray icon and context menu.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraySnapshot {
    pub state: TrayIconState,
    pub tooltip: String,
    pub server_url: String,
    pub running_count: usize,
    pub waiting_approval_count: usize,
    pub waiting_approval: Vec<TraySessionItem>,
    pub running_sessions: Vec<TraySessionItem>,
}

impl TraySnapshot {
    /// Builds a snapshot and derives the icon state and tooltip text.
    pub fn build(
        server_url: impl Into<String>,
        waiting_approval: Vec<TraySessionItem>,
        running_sessions: Vec<TraySessionItem>,
    ) -> Self {
        let server_url = server_url.into();
        let waiting_approval_count = waiting_approval.len();
        let running_count = running_sessions.len();
        let host_label = server_url
            .strip_prefix("https://")
            .or_else(|| server_url.strip_prefix("http://"))
            .unwrap_or(&server_url)
            .trim_end_matches('/');

        let (state, tooltip) = if waiting_approval_count > 0 {
            let noun = if waiting_approval_count == 1 {
                "session"
            } else {
                "sessions"
            };
            (
                TrayIconState::NeedsApproval,
                format!("Oort · {waiting_approval_count} {noun} waiting for approval"),
            )
        } else if running_count > 0 {
            let noun = if running_count == 1 {
                "session"
            } else {
                "sessions"
            };
            (
                TrayIconState::Active,
                format!("Oort · {running_count} {noun} running"),
            )
        } else {
            (
                TrayIconState::Idle,
                format!("Oort · Running on {host_label}"),
            )
        };

        Self {
            state,
            tooltip,
            server_url,
            running_count,
            waiting_approval_count,
            waiting_approval,
            running_sessions,
        }
    }
}

/// Runs the native system tray event loop on the calling (OS main) thread until `shutdown` is
/// cancelled or the user selects **Quit Oort**.
pub fn run_tray_loop(
    initial: TraySnapshot,
    rx: watch::Receiver<TraySnapshot>,
    shutdown: CancellationToken,
    settings: DesktopSettings,
) -> Result<(), String> {
    #[cfg(all(feature = "tray", target_os = "linux"))]
    {
        backend_linux::run(initial, rx, shutdown, settings)
    }
    #[cfg(all(feature = "tray", any(target_os = "macos", target_os = "windows")))]
    {
        backend_desktop::run(initial, rx, shutdown, settings)
    }
    #[cfg(not(all(
        feature = "tray",
        any(target_os = "linux", target_os = "macos", target_os = "windows")
    )))]
    {
        let _ = (initial, rx, shutdown, settings);
        Err("oort-server was compiled without the `tray` feature".into())
    }
}

/// Opens `url` in the user's default web browser (non-blocking).
pub fn open_in_browser(url: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = Command::new("open");
        c.arg(url);
        c
    };
    #[cfg(target_os = "linux")]
    let mut cmd = {
        let mut c = Command::new("xdg-open");
        c.arg(url);
        c
    };
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = Command::new("cmd");
        c.args(["/C", "start", "", url]);
        c
    };
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        let _ = url;
        return Err("opening a browser is not supported on this platform".into());
    }

    #[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
    {
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("spawn browser opener: {e}"))
    }
}

/// Copies `text` to the OS clipboard using native platform utilities.
pub fn copy_to_clipboard(text: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        pipe_to_command("pbcopy", &[], text)
    }
    #[cfg(target_os = "windows")]
    {
        pipe_to_command("clip", &[], text)
    }
    #[cfg(target_os = "linux")]
    {
        if std::env::var("WAYLAND_DISPLAY")
            .ok()
            .filter(|v| !v.is_empty())
            .is_some()
            && pipe_to_command("wl-copy", &[], text).is_ok()
        {
            return Ok(());
        }
        pipe_to_command("xclip", &["-selection", "clipboard"], text)
            .or_else(|_| pipe_to_command("xsel", &["--clipboard", "--input"], text))
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        let _ = text;
        Err("clipboard copy is not supported on this platform".into())
    }
}

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
fn pipe_to_command(program: &str, args: &[&str], input: &str) -> Result<(), String> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("spawn {program}: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(input.as_bytes())
            .map_err(|e| format!("write to {program}: {e}"))?;
    }
    let status = child
        .wait()
        .map_err(|e| format!("wait for {program}: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{program} exited with {status}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_mode_parsing() {
        assert_eq!("auto".parse::<TrayMode>().unwrap(), TrayMode::Auto);
        assert_eq!("on".parse::<TrayMode>().unwrap(), TrayMode::On);
        assert_eq!("1".parse::<TrayMode>().unwrap(), TrayMode::On);
        assert_eq!("off".parse::<TrayMode>().unwrap(), TrayMode::Off);
        assert_eq!("false".parse::<TrayMode>().unwrap(), TrayMode::Off);
        assert!("maybe".parse::<TrayMode>().is_err());
    }

    #[test]
    fn snapshot_state_and_tooltips() {
        let idle = TraySnapshot::build("http://127.0.0.1:8080", vec![], vec![]);
        assert_eq!(idle.state, TrayIconState::Idle);
        assert_eq!(idle.tooltip, "Oort · Running on 127.0.0.1:8080");

        let item = |id: &str| TraySessionItem {
            id: id.into(),
            title: format!("Session {id}"),
            tool_name: None,
            url: format!("http://127.0.0.1:8080/#/chat/{id}"),
        };
        let active =
            TraySnapshot::build("http://127.0.0.1:8080", vec![], vec![item("1"), item("2")]);
        assert_eq!(active.state, TrayIconState::Active);
        assert_eq!(active.tooltip, "Oort · 2 sessions running");

        let approval =
            TraySnapshot::build("http://127.0.0.1:8080", vec![item("3")], vec![item("1")]);
        assert_eq!(approval.state, TrayIconState::NeedsApproval);
        assert_eq!(approval.tooltip, "Oort · 1 session waiting for approval");
    }
}
