//! A systemd unit: the user's own, or a system one for root.

#[cfg(not(any(target_os = "macos", windows)))]
use std::path::PathBuf;
#[cfg(not(any(target_os = "macos", windows)))]
use std::process::Command;

use super::{Launch, text};

#[cfg(not(any(target_os = "macos", windows)))]
const UNIT: &str = "oort-node.service";

fn quote(s: &str) -> String {
    let s = s.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{}\"", s.replace('%', "%%"))
}

/// Leaving with success, as after being removed on the server, is final; anything else is
/// tried again.
fn unit(launch: &Launch, path: Option<&str>, root: bool) -> Result<String, String> {
    // Only the arguments of a command expand variables.
    let exe = quote(text(&launch.exe)?);
    let config = quote(text(&launch.config)?).replace('$', "$$");
    let path = path
        .map(|p| format!("Environment={}\n", quote(&format!("PATH={p}"))))
        .unwrap_or_default();
    let (user, target) = if root {
        ("User=root\n", "multi-user.target")
    } else {
        ("", "default.target")
    };
    Ok(format!(
        "# Written by `oort-node service install`.\n\
         [Unit]\n\
         Description=Oort remote node\n\
         \n\
         [Service]\n\
         ExecStart={exe} --config {config} service run\n\
         {user}{path}\
         Restart=on-failure\n\
         RestartSec=10\n\
         \n\
         [Install]\n\
         WantedBy={target}\n"
    ))
}

#[cfg(not(any(target_os = "macos", windows)))]
pub use real::*;

#[cfg(not(any(target_os = "macos", windows)))]
mod real {
    use super::super::{call, is_root, path_env, remove, write};
    use super::*;

    fn unit_path() -> Result<PathBuf, String> {
        if is_root() {
            return Ok(PathBuf::from("/etc/systemd/system").join(UNIT));
        }
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| crate::config::home_dir().map(|h| h.join(".config")))
            .ok_or("no home directory")?;
        Ok(config.join("systemd/user").join(UNIT))
    }

    fn systemctl(args: &[&str]) -> Result<(), String> {
        let mut c = Command::new("systemctl");
        if !is_root() {
            c.arg("--user");
            // Missing in shells that did not go through a login, such as `su`.
            if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
                // SAFETY: reads a number and cannot fail.
                c.env(
                    "XDG_RUNTIME_DIR",
                    format!("/run/user/{}", unsafe { libc::getuid() }),
                );
            }
        }
        call(c.args(args)).map_err(|e| {
            format!(
                "{e}\nThis needs systemd. Without it, have the machine's own init system run \
                 `oort-node connect` with the same options."
            )
        })
    }

    /// Registers and (re)starts it; what the user should know.
    pub fn start(launch: &Launch) -> Result<Vec<String>, String> {
        let path = unit_path()?;
        let fresh = !path.exists();
        write(&path, &unit(launch, path_env().as_deref(), is_root())?)?;
        let started = systemctl(&["daemon-reload"])
            .and_then(|()| systemctl(&["enable", UNIT]))
            .and_then(|()| systemctl(&["restart", UNIT]));
        if let Err(e) = started {
            if fresh {
                let _ = systemctl(&["disable", UNIT]);
                let _ = remove(&path);
            }
            return Err(e);
        }
        if is_root() {
            return Ok(vec!["It runs as root, with root's rights.".into()]);
        }
        // Otherwise it would end with the last login session and wait for the next one.
        let linger = call(Command::new("loginctl").arg("enable-linger"));
        Ok(linger
            .err()
            .map(|e| {
                format!(
                    "Note: it stops when you log out, and does not start at boot ({e}). To \
                     change that, run: sudo loginctl enable-linger \"$USER\""
                )
            })
            .into_iter()
            .collect())
    }

    pub fn uninstall(_: &Launch) -> Result<(), String> {
        let path = unit_path()?;
        if path.exists() {
            systemctl(&["disable", "--now", UNIT])?;
            remove(&path)?;
            systemctl(&["daemon-reload"])?;
        }
        Ok(())
    }

    pub fn log_hint(_: &Launch) -> String {
        let user = if is_root() { "" } else { "--user " };
        format!("`journalctl {user}-u oort-node`")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn units_escape_what_systemd_expands() {
        let launch = Launch {
            exe: "/home/me/my bin/oort-node".into(),
            config: "/home/me/$x 100%/\"c\".json".into(),
        };
        let u = unit(&launch, Some("/usr/bin:/a b/%h:/$HOME"), false).unwrap();
        assert!(u.contains(
            "ExecStart=\"/home/me/my bin/oort-node\" --config \
             \"/home/me/$$x 100%%/\\\"c\\\".json\" service run\n"
        ));
        assert!(u.contains("Environment=\"PATH=/usr/bin:/a b/%%h:/$HOME\"\n"));
        assert!(u.contains("WantedBy=default.target") && !u.contains("User="));
        let u = unit(&launch, None, true).unwrap();
        assert!(u.contains("User=root\n") && u.contains("WantedBy=multi-user.target"));
        let bad = Launch {
            exe: "/a\nb".into(),
            config: "/c".into(),
        };
        assert!(unit(&bad, None, false).is_err());
    }
}
