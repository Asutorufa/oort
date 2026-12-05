//! Best-effort OS login-item ("Launch at login") management.
//!
//! - macOS: `~/Library/LaunchAgents/io.oort.server.plist`
//! - Linux: `~/.config/autostart/oort.desktop`
//! - Windows: `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\Oort`

#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::path::PathBuf;

/// Attempts to register or unregister `oort-server --tray` to start at OS login.
///
/// Errors are returned as human-readable strings and should be treated as non-fatal warnings
/// when running in restricted or headless environments.
pub fn apply_launch_at_login(enabled: bool) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("resolve executable path: {e}"))?;
    apply_for_exe(enabled, &exe)
}

#[cfg(target_os = "macos")]
fn apply_for_exe(enabled: bool, exe: &std::path::Path) -> Result<(), String> {
    let home = std::env::var("HOME").map_err(|_| "HOME is not set".to_string())?;
    let dir = PathBuf::from(home).join("Library/LaunchAgents");
    let plist = dir.join("io.oort.server.plist");
    if !enabled {
        if plist.exists() {
            std::fs::remove_file(&plist).map_err(|e| format!("remove {}: {e}", plist.display()))?;
        }
        return Ok(());
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let exe_str = exe.display();
    let content = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>io.oort.server</string>
    <key>ProgramArguments</key>
    <array>
        <string>{exe_str}</string>
        <string>--tray</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
</dict>
</plist>
"#
    );
    std::fs::write(&plist, content).map_err(|e| format!("write {}: {e}", plist.display()))
}

#[cfg(target_os = "linux")]
fn apply_for_exe(enabled: bool, exe: &std::path::Path) -> Result<(), String> {
    let config_home = std::env::var("XDG_CONFIG_HOME")
        .ok()
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var("HOME")
                .ok()
                .map(|h| PathBuf::from(h).join(".config"))
        })
        .ok_or_else(|| "HOME / XDG_CONFIG_HOME is not set".to_string())?;
    let dir = config_home.join("autostart");
    let desktop = dir.join("oort.desktop");
    if !enabled {
        if desktop.exists() {
            std::fs::remove_file(&desktop)
                .map_err(|e| format!("remove {}: {e}", desktop.display()))?;
        }
        return Ok(());
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let content = format!(
        "[Desktop Entry]\nType=Application\nName=Oort\nExec=\"{}\" --tray\nX-GNOME-Autostart-enabled=true\n",
        exe.display()
    );
    std::fs::write(&desktop, content).map_err(|e| format!("write {}: {e}", desktop.display()))
}

#[cfg(target_os = "windows")]
fn apply_for_exe(enabled: bool, exe: &std::path::Path) -> Result<(), String> {
    use std::process::Command;
    let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
    let status = if enabled {
        let cmd = format!("\"{}\" --tray", exe.display());
        Command::new("reg")
            .args(["add", key, "/v", "Oort", "/t", "REG_SZ", "/d", &cmd, "/f"])
            .status()
            .map_err(|e| format!("reg add: {e}"))?
    } else {
        Command::new("reg")
            .args(["delete", key, "/v", "Oort", "/f"])
            .status()
            .map_err(|e| format!("reg delete: {e}"))?
    };
    if status.success() || !enabled {
        Ok(())
    } else {
        Err(format!("reg exited with {status}"))
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn apply_for_exe(_enabled: bool, _exe: &std::path::Path) -> Result<(), String> {
    Err("launch at login is not supported on this platform".into())
}
