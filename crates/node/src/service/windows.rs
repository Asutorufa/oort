//! A program started at sign-in, from the user's own `Run` key: unlike a Windows service or a
//! scheduled task it needs no administrator and runs with the user's own rights and drives.
//! Nothing restarts it if it crashes; it reconnects by itself.

use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::Launch;

/// Windows ignores longer values of the `Run` key.
const MAX_COMMAND: usize = 260;

fn command(launch: &Launch) -> Result<String, String> {
    let line = format!(
        "\"{}\" --config \"{}\" service run",
        launch.exe.display(),
        launch.config.display()
    );
    if line.encode_utf16().count() > MAX_COMMAND {
        return Err(format!(
            "`{line}` is too long to be started at sign-in; move oort-node to a shorter path"
        ));
    }
    Ok(line)
}

/// Asks the background node to end. Windows has no signal for a program without a window, and
/// ending it by force would leave behind what it runs.
fn stop_file(config: &Path) -> PathBuf {
    config.with_extension("stop")
}

/// Returns once [`stop`] was called; the request is then used up.
pub async fn stop_requested(config: &Path) {
    let file = stop_file(config);
    while std::fs::remove_file(&file).is_err() {
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// Ends the background node of this configuration, if one runs. A manual `connect` goes on: it
/// does not listen here.
fn stop(config: &Path) -> Result<(), String> {
    let Some(running) = crate::status::running(config) else {
        return Ok(());
    };
    let file = stop_file(config);
    std::fs::write(&file, "").map_err(|e| format!("{}: {e}", file.display()))?;
    let asked = Instant::now();
    while file.exists() {
        if asked.elapsed() > Duration::from_secs(3) {
            // Nobody is listening.
            let _ = std::fs::remove_file(&file);
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    while crate::status::running(config).is_some_and(|s| s.pid == running.pid) {
        if asked.elapsed() > Duration::from_secs(10) {
            return Err(format!(
                "oort-node (process {}) does not stop; end it in the Task Manager",
                running.pid
            ));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

#[cfg(windows)]
pub use real::*;

#[cfg(windows)]
mod real {
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;

    use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};

    use super::super::call;
    use super::*;

    const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
    const NAME: &str = "oort-node";
    /// A console nobody sees, which the commands it runs share.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    /// Set for the copy that has no window.
    const HIDDEN: &str = "OORT_NODE_HIDDEN";

    fn log_path(config: &Path) -> PathBuf {
        config.with_extension("log")
    }

    /// Every inheritable handle goes to a new process, also the pipe this one may write to:
    /// whoever reads it would then wait for the background node to end.
    fn keep_output() {
        for h in [
            std::io::stdin().as_raw_handle(),
            std::io::stdout().as_raw_handle(),
            std::io::stderr().as_raw_handle(),
        ] {
            // SAFETY: only changes a flag; a missing or invalid handle is refused.
            unsafe { SetHandleInformation(h, HANDLE_FLAG_INHERIT, 0) };
        }
    }

    fn spawn_hidden(launch: &Launch) -> Result<(), String> {
        let log = log_path(&launch.config);
        let out = std::fs::File::create(&log).map_err(|e| format!("{}: {e}", log.display()))?;
        let err = out
            .try_clone()
            .map_err(|e| format!("{}: {e}", log.display()))?;
        keep_output();
        Command::new(&launch.exe)
            .arg("--config")
            .arg(&launch.config)
            .args(["service", "run"])
            .env(HIDDEN, "1")
            .stdin(Stdio::null())
            .stdout(out)
            .stderr(err)
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map(drop)
            .map_err(|e| format!("{}: {e}", launch.exe.display()))
    }

    pub fn detach(launch: &Launch) -> Result<bool, String> {
        if std::env::var_os(HIDDEN).is_some() {
            return Ok(true);
        }
        spawn_hidden(launch).map(|()| false)
    }

    pub fn start(launch: &Launch) -> Result<Vec<String>, String> {
        let line = command(launch)?;
        call(Command::new("reg").args([
            "add", RUN_KEY, "/v", NAME, "/t", "REG_SZ", "/d", &line, "/f",
        ]))?;
        stop(&launch.config)?;
        spawn_hidden(launch)?;
        Ok(vec!["It starts when you sign in to Windows.".into()])
    }

    pub fn uninstall(launch: &Launch) -> Result<(), String> {
        // Fails when it is not there, which is what is wanted.
        let _ = call(Command::new("reg").args(["delete", RUN_KEY, "/v", NAME, "/f"]));
        stop(&launch.config)
    }

    pub fn log_hint(launch: &Launch) -> String {
        log_path(&launch.config).display().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "multi_thread")]
    async fn stopping_waits_for_the_node_to_end() {
        let dir = crate::tests::temp_dir("stop");
        let config = dir.join("config.json");
        stop(&config).unwrap();
        assert!(!stop_file(&config).exists());
        let mut report = crate::status::Reporter::new(&config, Vec::new());
        report.touch();
        let node = tokio::spawn({
            let config = config.clone();
            async move {
                stop_requested(&config).await;
                drop(report);
            }
        });
        stop(&config).unwrap();
        assert!(crate::status::running(&config).is_none());
        node.await.unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_run_key_holds_a_short_quoted_command() {
        let launch = |exe: String| Launch {
            exe: exe.into(),
            config: "C:/Users/me/config.json".into(),
        };
        assert_eq!(
            command(&launch("C:/My Apps/oort-node.exe".into())).unwrap(),
            "\"C:/My Apps/oort-node.exe\" --config \"C:/Users/me/config.json\" service run"
        );
        assert!(command(&launch("x".repeat(250))).is_err());
    }
}
