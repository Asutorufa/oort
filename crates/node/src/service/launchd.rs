//! A launchd agent: the user's own, or a daemon for root.

use std::path::Path;
#[cfg(target_os = "macos")]
use std::path::PathBuf;
#[cfg(target_os = "macos")]
use std::process::Command;

use super::{Launch, text};

const LABEL: &str = "io.github.asutorufa.oort-node";

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Leaving with success, as after being removed on the server, is final; anything else is
/// tried again.
fn plist(launch: &Launch, path: Option<&str>, log: &Path) -> Result<String, String> {
    let exe = escape(text(&launch.exe)?);
    let config = escape(text(&launch.config)?);
    let log = escape(text(log)?);
    let env = path
        .map(|p| {
            format!(
                "  <key>EnvironmentVariables</key>\n  <dict>\n    <key>PATH</key>\n    \
                 <string>{}</string>\n  </dict>\n",
                escape(p)
            )
        })
        .unwrap_or_default();
    Ok(format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{LABEL}</string>
  <key>ProgramArguments</key>
  <array>
    <string>{exe}</string>
    <string>--config</string>
    <string>{config}</string>
    <string>service</string>
    <string>run</string>
  </array>
{env}  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <dict>
    <key>SuccessfulExit</key>
    <false/>
  </dict>
  <key>ThrottleInterval</key>
  <integer>10</integer>
  <key>ProcessType</key>
  <string>Interactive</string>
  <key>StandardOutPath</key>
  <string>{log}</string>
  <key>StandardErrorPath</key>
  <string>{log}</string>
</dict>
</plist>
"#
    ))
}

#[cfg(target_os = "macos")]
pub use real::*;

#[cfg(target_os = "macos")]
mod real {
    use std::time::Duration;

    use super::super::{call, is_root, path_env, remove, write};
    use super::*;

    struct Files {
        plist: PathBuf,
        log: PathBuf,
        /// The launchd domain it lives in.
        domain: String,
    }

    fn files() -> Result<Files, String> {
        let (library, dir, domain) = if is_root() {
            ("/Library".into(), "LaunchDaemons", "system".to_string())
        } else {
            let home = crate::config::home_dir().ok_or("no home directory")?;
            // SAFETY: reads a number and cannot fail.
            let uid = unsafe { libc::getuid() };
            (home.join("Library"), "LaunchAgents", format!("gui/{uid}"))
        };
        let library: PathBuf = library;
        Ok(Files {
            plist: library.join(dir).join(format!("{LABEL}.plist")),
            log: library.join("Logs/oort-node.log"),
            domain,
        })
    }

    fn launchctl(args: &[&str]) -> Result<(), String> {
        call(Command::new("launchctl").args(args))
    }

    pub fn start(launch: &Launch) -> Result<Vec<String>, String> {
        let f = files()?;
        if let Some(dir) = f.log.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let fresh = !f.plist.exists();
        write(&f.plist, &plist(launch, path_env().as_deref(), &f.log)?)?;
        let target = format!("{}/{LABEL}", f.domain);
        let _ = launchctl(&["bootout", &target]);
        let _ = launchctl(&["enable", &target]);
        let plist = f.plist.display().to_string();
        // It cannot be loaded again before the old one is completely gone.
        let mut tries = 0;
        while let Err(e) = launchctl(&["bootstrap", &f.domain, &plist]) {
            tries += 1;
            if tries == 20 {
                if fresh {
                    let _ = remove(&f.plist);
                }
                return Err(format!(
                    "{e}\nRun this in a terminal on the Mac itself, with its user logged in."
                ));
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        Ok(if is_root() {
            vec!["It runs as root, with root's rights.".into()]
        } else {
            Vec::new()
        })
    }

    pub fn uninstall(_: &Launch) -> Result<(), String> {
        let f = files()?;
        // Fails when it is not loaded, which is what is wanted.
        let _ = launchctl(&["bootout", &format!("{}/{LABEL}", f.domain)]);
        remove(&f.plist)
    }

    pub fn log_hint(_: &Launch) -> String {
        files().map_or_else(|e| e, |f| f.log.display().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plists_are_valid_xml() {
        let launch = Launch {
            exe: "/Users/me/a & b/oort-node".into(),
            config: "/Users/me/<c>.json".into(),
        };
        let p = plist(&launch, Some("/usr/bin:/x&y"), Path::new("/l.log")).unwrap();
        assert!(p.contains("<string>/Users/me/a &amp; b/oort-node</string>"));
        assert!(p.contains("<string>/Users/me/&lt;c&gt;.json</string>"));
        assert!(p.contains("<key>PATH</key>\n    <string>/usr/bin:/x&amp;y</string>"));
        assert!(p.contains("<key>SuccessfulExit</key>\n    <false/>"));
        let p = plist(&launch, None, Path::new("/l.log")).unwrap();
        assert!(!p.contains("EnvironmentVariables"));
    }
}
