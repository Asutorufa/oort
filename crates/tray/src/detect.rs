//! Non-blocking desktop environment & tray host detection.
//!
//! Runs before any GUI or D-Bus tray initialization so headless Linux servers, SSH sessions,
//! Docker/Podman containers, TTY sessions, and minimal Wayland setups without a
//! `StatusNotifierWatcher` never panic, segfault, or hang on startup.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Status of an individual environment probe check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignalStatus {
    Ok,
    Warn,
    Skipped,
}

/// One diagnostic signal reported by [`detect_desktop_environment`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProbeSignal {
    pub name: String,
    pub status: SignalStatus,
    pub detail: String,
}

/// Result of probing whether a native system tray can safely initialize on this host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesktopProbeResult {
    /// Whether the tray subsystem can safely start on this host.
    pub available: bool,
    /// Host OS (`macos`, `linux`, `windows`, or `other`).
    pub platform: &'static str,
    /// Native tray backend compiled for this OS (`ksni`, `tray-icon+muda`, or `none`).
    pub backend: &'static str,
    /// Whether this binary was compiled with the `tray` Cargo feature.
    pub tray_feature_compiled: bool,
    /// Human-readable reason when `available == false`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Detailed per-check signals for diagnostics and `Settings → Desktop & tray`.
    #[serde(default)]
    pub signals: Vec<ProbeSignal>,
}

/// Current OS identifier.
pub const fn platform() -> &'static str {
    if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        "other"
    }
}

/// Native tray backend name for this target OS.
pub const fn backend_name() -> &'static str {
    if !cfg!(feature = "tray") {
        "none"
    } else if cfg!(target_os = "linux") {
        "ksni"
    } else if cfg!(any(target_os = "macos", target_os = "windows")) {
        "tray-icon+muda"
    } else {
        "none"
    }
}

/// Probes the current process environment and returns whether a native system tray is usable.
///
/// This function is guaranteed not to block indefinitely, panic, or initialize GTK/AppKit.
pub fn detect_desktop_environment() -> DesktopProbeResult {
    tracing::debug!(
        platform = platform(),
        "probing desktop environment for system tray"
    );
    if cfg!(target_os = "linux") {
        let env = SystemLinuxEnv;
        detect_linux(&env)
    } else if cfg!(target_os = "macos") {
        detect_macos()
    } else if cfg!(target_os = "windows") {
        detect_windows()
    } else {
        DesktopProbeResult {
            available: false,
            platform: platform(),
            backend: backend_name(),
            tray_feature_compiled: cfg!(feature = "tray"),
            reason: Some("System tray is not supported on this platform".into()),
            signals: vec![],
        }
    }
}

// ----- Linux probe (testable via trait) ------------------------------------------------------

pub(crate) trait LinuxProbeEnv {
    fn var(&self, key: &str) -> Option<String>;
    fn path_exists(&self, path: &Path) -> bool;
    fn dbus_socket_reachable(&self, path: &Path) -> bool;
    fn uid(&self) -> Option<u32>;
}

struct SystemLinuxEnv;

impl LinuxProbeEnv for SystemLinuxEnv {
    fn var(&self, key: &str) -> Option<String> {
        std::env::var(key).ok().filter(|v| !v.is_empty())
    }

    fn path_exists(&self, path: &Path) -> bool {
        path.exists()
    }

    fn dbus_socket_reachable(&self, path: &Path) -> bool {
        #[cfg(unix)]
        {
            std::os::unix::net::UnixStream::connect(path).is_ok()
        }
        #[cfg(not(unix))]
        {
            let _ = path;
            false
        }
    }

    fn uid(&self) -> Option<u32> {
        #[cfg(unix)]
        {
            if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
                for line in status.lines() {
                    if let Some(rest) = line.strip_prefix("Uid:")
                        && let Some(first) = rest.split_whitespace().next()
                        && let Ok(uid) = first.parse::<u32>()
                    {
                        return Some(uid);
                    }
                }
            }
            None
        }
        #[cfg(not(unix))]
        {
            None
        }
    }
}

pub(crate) fn detect_linux(env: &impl LinuxProbeEnv) -> DesktopProbeResult {
    let mut signals = Vec::new();
    let compiled = cfg!(feature = "tray");

    // 1. Reject obvious headless contexts (SSH, TTY, missing display).
    let ssh_conn = env.var("SSH_CONNECTION").or_else(|| env.var("SSH_TTY"));
    let session_type = env.var("XDG_SESSION_TYPE");
    let wayland_display = env.var("WAYLAND_DISPLAY");
    let x11_display = env.var("DISPLAY");

    if let Some(ref ssh) = ssh_conn {
        signals.push(ProbeSignal {
            name: "Session context".into(),
            status: SignalStatus::Warn,
            detail: format!("SSH session detected ({ssh})"),
        });
        return unavailable(
            "linux",
            "Headless SSH session detected (SSH_CONNECTION / SSH_TTY set)",
            signals,
        );
    }

    if session_type
        .as_deref()
        .is_some_and(|s| s.eq_ignore_ascii_case("tty"))
    {
        signals.push(ProbeSignal {
            name: "XDG_SESSION_TYPE".into(),
            status: SignalStatus::Warn,
            detail: "tty".into(),
        });
        return unavailable(
            "linux",
            "TTY console session (XDG_SESSION_TYPE=tty)",
            signals,
        );
    }

    if wayland_display.is_none() && x11_display.is_none() {
        signals.push(ProbeSignal {
            name: "Display server".into(),
            status: SignalStatus::Warn,
            detail: "Neither DISPLAY nor WAYLAND_DISPLAY is set".into(),
        });
        return unavailable(
            "linux",
            "No graphical display (DISPLAY and WAYLAND_DISPLAY unset)",
            signals,
        );
    }

    // 2. Verify display socket reachability (do not trust stale env vars).
    let wayland_socket = wayland_display.as_deref().and_then(|wd| {
        let p = PathBuf::from(wd);
        if p.is_absolute() {
            Some(p)
        } else {
            env.var("XDG_RUNTIME_DIR")
                .map(|dir| PathBuf::from(dir).join(wd))
        }
    });
    let wayland_ok = wayland_socket
        .as_deref()
        .is_some_and(|p| env.path_exists(p));

    let x11_socket = x11_display.as_deref().and_then(x11_socket_path);
    let x11_ok = x11_socket.as_deref().is_some_and(|p| env.path_exists(p));

    // 3. Container / CI check when no live display socket exists.
    let in_container = env.path_exists(Path::new("/.dockerenv"))
        || env.path_exists(Path::new("/run/.containerenv"));
    if in_container && !wayland_ok && !x11_ok {
        signals.push(ProbeSignal {
            name: "Container environment".into(),
            status: SignalStatus::Warn,
            detail: "Running inside container without mounted display socket".into(),
        });
        return unavailable(
            "linux",
            "Container environment detected without active display socket",
            signals,
        );
    }

    if !wayland_ok && !x11_ok {
        let detail = match (&wayland_display, &x11_display) {
            (Some(w), Some(x)) => {
                format!("Stale display sockets (WAYLAND_DISPLAY={w}, DISPLAY={x})")
            }
            (Some(w), None) => format!("Wayland socket not found (WAYLAND_DISPLAY={w})"),
            (None, Some(x)) => format!("X11 socket not found (DISPLAY={x})"),
            (None, None) => "No display socket found".into(),
        };
        signals.push(ProbeSignal {
            name: "Display socket".into(),
            status: SignalStatus::Warn,
            detail: detail.clone(),
        });
        return unavailable("linux", detail, signals);
    }

    if wayland_ok {
        signals.push(ProbeSignal {
            name: "Wayland display".into(),
            status: SignalStatus::Ok,
            detail: format!(
                "WAYLAND_DISPLAY={}",
                wayland_display.as_deref().unwrap_or("")
            ),
        });
    } else if x11_ok {
        signals.push(ProbeSignal {
            name: "X11 display".into(),
            status: SignalStatus::Ok,
            detail: format!("DISPLAY={}", x11_display.as_deref().unwrap_or("")),
        });
    }

    // 4. Verify D-Bus session bus reachability (required by ksni StatusNotifierItem).
    let dbus_addr = env.var("DBUS_SESSION_BUS_ADDRESS");
    let dbus_socket = dbus_addr
        .as_deref()
        .and_then(parse_dbus_unix_path)
        .or_else(|| {
            env.uid()
                .map(|uid| PathBuf::from(format!("/run/user/{uid}/bus")))
        });

    let dbus_ok = match dbus_socket.as_deref() {
        Some(path) => env.dbus_socket_reachable(path),
        None => dbus_addr.is_some(),
    };

    if !dbus_ok {
        signals.push(ProbeSignal {
            name: "Linux D-Bus session bus".into(),
            status: SignalStatus::Warn,
            detail: "DBUS_SESSION_BUS_ADDRESS unavailable or unreachable".into(),
        });
        return unavailable(
            "linux",
            "D-Bus session bus is unavailable (required for ksni StatusNotifierItem)",
            signals,
        );
    }

    signals.push(ProbeSignal {
        name: "Linux D-Bus / StatusNotifierItem".into(),
        status: SignalStatus::Ok,
        detail: dbus_addr.unwrap_or_else(|| "Session bus socket reachable".into()),
    });

    if !compiled {
        signals.push(ProbeSignal {
            name: "Tray feature".into(),
            status: SignalStatus::Skipped,
            detail: "Binary built without `--features tray`".into(),
        });
        return DesktopProbeResult {
            available: false,
            platform: "linux",
            backend: backend_name(),
            tray_feature_compiled: false,
            reason: Some("oort-server was built without the `tray` Cargo feature".into()),
            signals,
        };
    }

    DesktopProbeResult {
        available: true,
        platform: "linux",
        backend: backend_name(),
        tray_feature_compiled: true,
        reason: None,
        signals,
    }
}

/// Parses `:0` or `:1.0` into `/tmp/.X11-unix/X0` or `/tmp/.X11-unix/X1`.
pub(crate) fn x11_socket_path(display: &str) -> Option<PathBuf> {
    let rest = display.strip_prefix(':')?;
    let num_str = rest.split('.').next()?;
    let num: u32 = num_str.parse().ok()?;
    Some(PathBuf::from(format!("/tmp/.X11-unix/X{num}")))
}

/// Extracts `path=/run/user/1000/bus` from `unix:path=/run/user/1000/bus,...`.
pub(crate) fn parse_dbus_unix_path(addr: &str) -> Option<PathBuf> {
    let rest = addr.strip_prefix("unix:")?;
    for part in rest.split(',') {
        if let Some(path) = part.strip_prefix("path=")
            && !path.is_empty()
        {
            return Some(PathBuf::from(path));
        }
    }
    None
}

// ----- macOS probe ---------------------------------------------------------------------------

fn detect_macos() -> DesktopProbeResult {
    let mut signals = Vec::new();
    let compiled = cfg!(feature = "tray");

    if std::env::var("SSH_CONNECTION")
        .ok()
        .filter(|v| !v.is_empty())
        .is_some()
        || std::env::var("SSH_TTY")
            .ok()
            .filter(|v| !v.is_empty())
            .is_some()
    {
        signals.push(ProbeSignal {
            name: "Session context".into(),
            status: SignalStatus::Warn,
            detail: "SSH session detected".into(),
        });
        return unavailable(
            "macos",
            "SSH session detected without interactive Aqua GUI session",
            signals,
        );
    }

    let aqua_active = macos_aqua_session_active();
    if !aqua_active {
        signals.push(ProbeSignal {
            name: "macOS WindowServer".into(),
            status: SignalStatus::Warn,
            detail: "No active Aqua GUI session (non-GUI launchd or headless)".into(),
        });
        return unavailable(
            "macos",
            "macOS WindowServer / Aqua GUI session is not active",
            signals,
        );
    }

    signals.push(ProbeSignal {
        name: "macOS WindowServer".into(),
        status: SignalStatus::Ok,
        detail: "Aqua active".into(),
    });

    if !compiled {
        signals.push(ProbeSignal {
            name: "Tray feature".into(),
            status: SignalStatus::Skipped,
            detail: "Binary built without `--features tray`".into(),
        });
        return DesktopProbeResult {
            available: false,
            platform: "macos",
            backend: backend_name(),
            tray_feature_compiled: false,
            reason: Some("oort-server was built without the `tray` Cargo feature".into()),
            signals,
        };
    }

    DesktopProbeResult {
        available: true,
        platform: "macos",
        backend: backend_name(),
        tray_feature_compiled: true,
        reason: None,
        signals,
    }
}

#[cfg(target_os = "macos")]
fn macos_aqua_session_active() -> bool {
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGSessionCopyCurrentDictionary() -> *const std::ffi::c_void;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(cf: *const std::ffi::c_void);
    }
    unsafe {
        let dict = CGSessionCopyCurrentDictionary();
        if dict.is_null() {
            false
        } else {
            CFRelease(dict);
            true
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn macos_aqua_session_active() -> bool {
    false
}

// ----- Windows probe -------------------------------------------------------------------------

fn detect_windows() -> DesktopProbeResult {
    let mut signals = Vec::new();
    let compiled = cfg!(feature = "tray");

    let interactive = windows_interactive_session();
    if !interactive {
        signals.push(ProbeSignal {
            name: "Windows Desktop Session".into(),
            status: SignalStatus::Warn,
            detail: "Non-interactive service session (Session 0)".into(),
        });
        return unavailable(
            "windows",
            "Non-interactive Windows Service session (Session 0)",
            signals,
        );
    }

    signals.push(ProbeSignal {
        name: "Windows Desktop Session".into(),
        status: SignalStatus::Ok,
        detail: "Interactive desktop station".into(),
    });

    if !compiled {
        signals.push(ProbeSignal {
            name: "Tray feature".into(),
            status: SignalStatus::Skipped,
            detail: "Binary built without `--features tray`".into(),
        });
        return DesktopProbeResult {
            available: false,
            platform: "windows",
            backend: backend_name(),
            tray_feature_compiled: false,
            reason: Some("oort-server was built without the `tray` Cargo feature".into()),
            signals,
        };
    }

    DesktopProbeResult {
        available: true,
        platform: "windows",
        backend: backend_name(),
        tray_feature_compiled: true,
        reason: None,
        signals,
    }
}

#[cfg(all(target_os = "windows", feature = "tray"))]
fn windows_interactive_session() -> bool {
    use windows_sys::Win32::System::StationsAndDesktops::{
        GetProcessWindowStation, GetUserObjectInformationW, UOI_FLAGS, USEROBJECTFLAGS,
    };
    const WSF_VISIBLE: u32 = 0x0001;
    unsafe {
        let station = GetProcessWindowStation();
        if station.is_null() {
            return false;
        }
        let mut flags = USEROBJECTFLAGS {
            fInherit: 0,
            fReserved: 0,
            dwFlags: 0,
        };
        let mut needed = 0u32;
        let ok = GetUserObjectInformationW(
            station,
            UOI_FLAGS,
            (&mut flags as *mut USEROBJECTFLAGS).cast(),
            std::mem::size_of::<USEROBJECTFLAGS>() as u32,
            &mut needed,
        );
        ok != 0 && (flags.dwFlags & WSF_VISIBLE) != 0
    }
}

#[cfg(not(all(target_os = "windows", feature = "tray")))]
fn windows_interactive_session() -> bool {
    !std::env::var("SESSIONNAME")
        .ok()
        .is_some_and(|s| s.eq_ignore_ascii_case("services"))
}

fn unavailable(
    platform: &'static str,
    reason: impl Into<String>,
    signals: Vec<ProbeSignal>,
) -> DesktopProbeResult {
    DesktopProbeResult {
        available: false,
        platform,
        backend: backend_name(),
        tray_feature_compiled: cfg!(feature = "tray"),
        reason: Some(reason.into()),
        signals,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};

    use super::*;

    struct FakeEnv {
        vars: HashMap<String, String>,
        paths: HashSet<PathBuf>,
        dbus_ok: HashSet<PathBuf>,
        uid: Option<u32>,
    }

    impl FakeEnv {
        fn new() -> Self {
            Self {
                vars: HashMap::new(),
                paths: HashSet::new(),
                dbus_ok: HashSet::new(),
                uid: Some(1000),
            }
        }
        fn with_var(mut self, k: &str, v: &str) -> Self {
            self.vars.insert(k.into(), v.into());
            self
        }
        fn with_path(mut self, p: &str) -> Self {
            self.paths.insert(PathBuf::from(p));
            self
        }
        fn with_dbus(mut self, p: &str) -> Self {
            self.dbus_ok.insert(PathBuf::from(p));
            self
        }
    }

    impl LinuxProbeEnv for FakeEnv {
        fn var(&self, key: &str) -> Option<String> {
            self.vars.get(key).cloned().filter(|v| !v.is_empty())
        }
        fn path_exists(&self, path: &Path) -> bool {
            self.paths.contains(path)
        }
        fn dbus_socket_reachable(&self, path: &Path) -> bool {
            self.dbus_ok.contains(path)
        }
        fn uid(&self) -> Option<u32> {
            self.uid
        }
    }

    #[test]
    fn linux_skips_ssh_session() {
        let env = FakeEnv::new()
            .with_var("SSH_CONNECTION", "10.0.0.1 12345 10.0.0.2 22")
            .with_var("DISPLAY", ":0")
            .with_path("/tmp/.X11-unix/X0");
        let res = detect_linux(&env);
        assert!(!res.available);
        assert!(res.reason.unwrap().contains("SSH"));
    }

    #[test]
    fn linux_skips_tty_session() {
        let env = FakeEnv::new()
            .with_var("XDG_SESSION_TYPE", "tty")
            .with_var("DISPLAY", ":0");
        let res = detect_linux(&env);
        assert!(!res.available);
        assert!(res.reason.unwrap().contains("TTY"));
    }

    #[test]
    fn linux_skips_when_no_display_vars() {
        let env = FakeEnv::new();
        let res = detect_linux(&env);
        assert!(!res.available);
        assert!(res.reason.unwrap().contains("DISPLAY"));
    }

    #[test]
    fn linux_skips_container_without_display_socket() {
        let env = FakeEnv::new()
            .with_var("DISPLAY", ":0")
            .with_path("/.dockerenv");
        let res = detect_linux(&env);
        assert!(!res.available);
        assert!(res.reason.unwrap().contains("Container"));
    }

    #[test]
    fn linux_skips_stale_wayland_socket() {
        let env = FakeEnv::new()
            .with_var("WAYLAND_DISPLAY", "wayland-0")
            .with_var("XDG_RUNTIME_DIR", "/run/user/1000");
        let res = detect_linux(&env);
        assert!(!res.available);
        assert!(res.reason.unwrap().contains("Wayland socket"));
    }

    #[test]
    fn linux_skips_missing_dbus_socket() {
        let env = FakeEnv::new()
            .with_var("WAYLAND_DISPLAY", "wayland-1")
            .with_var("XDG_RUNTIME_DIR", "/run/user/1000")
            .with_path("/run/user/1000/wayland-1")
            .with_var("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/1000/bus");
        let res = detect_linux(&env);
        assert!(!res.available);
        assert!(res.reason.unwrap().contains("D-Bus"));
    }

    #[test]
    fn linux_succeeds_with_wayland_and_dbus() {
        let env = FakeEnv::new()
            .with_var("WAYLAND_DISPLAY", "wayland-1")
            .with_var("XDG_RUNTIME_DIR", "/run/user/1000")
            .with_path("/run/user/1000/wayland-1")
            .with_var("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/1000/bus")
            .with_dbus("/run/user/1000/bus");
        let res = detect_linux(&env);
        assert_eq!(res.available, cfg!(feature = "tray"));
        assert!(
            res.signals
                .iter()
                .any(|s| s.name == "Wayland display" && s.status == SignalStatus::Ok)
        );
    }

    #[test]
    fn parses_x11_and_dbus_paths() {
        assert_eq!(
            x11_socket_path(":0"),
            Some(PathBuf::from("/tmp/.X11-unix/X0"))
        );
        assert_eq!(
            x11_socket_path(":1.0"),
            Some(PathBuf::from("/tmp/.X11-unix/X1"))
        );
        assert_eq!(x11_socket_path("localhost:10.0"), None);
        assert_eq!(
            parse_dbus_unix_path("unix:path=/run/user/1000/bus,guid=abc"),
            Some(PathBuf::from("/run/user/1000/bus"))
        );
    }
}
