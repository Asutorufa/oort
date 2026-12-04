//! Linux Bubblewrap (`bwrap`): read-only host, writable workspace binds, tmpfs over secrets,
//! optional `--unshare-net`. Needs unprivileged user namespaces.

use std::path::Path;

use async_trait::async_trait;

use super::{existing, lossy};
use crate::detect::{find_executable, run_probe};
use crate::{
    Capabilities, CommandSpec, NetworkMode, SandboxAvailability, SandboxDriver, SandboxError,
    SandboxPolicy, WrappedCommand,
};

#[derive(Debug, Clone)]
pub struct BwrapDriver {
    /// Executable (default `bwrap` on `PATH`).
    pub program: String,
}

impl Default for BwrapDriver {
    fn default() -> Self {
        Self {
            program: "bwrap".into(),
        }
    }
}

/// A command that may lift a distro's user-namespace restriction.
fn userns_hint() -> String {
    let apparmor = Path::new("/proc/sys/kernel/apparmor_restrict_unprivileged_userns");
    if std::fs::read_to_string(apparmor).is_ok_and(|v| v.trim() == "1") {
        "sudo sysctl -w kernel.apparmor_restrict_unprivileged_userns=0".into()
    } else {
        "sudo sysctl -w kernel.unprivileged_userns_clone=1".into()
    }
}

impl BwrapDriver {
    /// The `bwrap` arguments (everything before the wrapped program).
    pub fn args(&self, cmd: &CommandSpec, policy: &SandboxPolicy) -> Vec<String> {
        let mut a: Vec<String> = [
            "--die-with-parent",
            "--new-session",
            "--unshare-pid",
            "--ro-bind",
            "/",
            "/",
            "--dev",
            "/dev",
            "--proc",
            "/proc",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        fn push(a: &mut Vec<String>, flag: &str, src: &Path, dst: &Path) {
            a.push(flag.into());
            a.push(lossy(src));
            if flag != "--tmpfs" {
                a.push(lossy(dst));
            }
        }
        // Later mounts shadow earlier ones: writable → read-only → deny_write → deny_read.
        for w in existing(&policy.writable_roots) {
            push(&mut a, "--bind", &w, &w);
        }
        for r in existing(&policy.read_only_roots) {
            push(&mut a, "--ro-bind", &r, &r);
        }
        for d in existing(&policy.deny_write) {
            push(&mut a, "--ro-bind", &d, &d);
        }
        for d in existing(&policy.deny_read) {
            if d.is_dir() {
                push(&mut a, "--tmpfs", &d, &d);
                a.push("--remount-ro".into());
                a.push(lossy(&d));
            } else {
                push(&mut a, "--ro-bind", Path::new("/dev/null"), &d);
            }
        }
        if !matches!(policy.network, NetworkMode::Full) {
            a.push("--unshare-net".into());
        }
        a.push("--chdir".into());
        a.push(lossy(&cmd.cwd));
        a
    }
}

#[async_trait]
impl SandboxDriver for BwrapDriver {
    fn id(&self) -> &'static str {
        "bwrap"
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            filesystem: true,
            network: true,
            domain_filter: false,
        }
    }

    async fn probe(&self) -> SandboxAvailability {
        if !cfg!(target_os = "linux") {
            return SandboxAvailability::Unavailable {
                reason: "Bubblewrap only runs on Linux".into(),
                hint: None,
            };
        }
        let Some(path) = find_executable(&self.program) else {
            return SandboxAvailability::Unavailable {
                reason: "`bwrap` was not found on PATH".into(),
                hint: Some("install bubblewrap (e.g. `sudo apt install bubblewrap`)".into()),
            };
        };
        let version = run_probe(&path, &["--version"])
            .await
            .ok()
            .map(|r| r.stdout);
        // A real trial run catches distros that restrict unprivileged user namespaces.
        let trial = run_probe(
            &path,
            &[
                "--die-with-parent",
                "--new-session",
                "--unshare-pid",
                "--unshare-net",
                "--ro-bind",
                "/",
                "/",
                "--dev",
                "/dev",
                "--proc",
                "/proc",
                "true",
            ],
        )
        .await;
        match trial {
            Ok(r) if r.success => SandboxAvailability::Available {
                path: Some(lossy(&path)),
                detail: version,
            },
            Ok(r) => SandboxAvailability::Unavailable {
                reason: format!(
                    "bwrap cannot create a sandbox ({}); unprivileged user namespaces may be restricted by AppArmor or sysctl",
                    if r.stderr.is_empty() {
                        "unknown error"
                    } else {
                        &r.stderr
                    }
                ),
                hint: Some(userns_hint()),
            },
            Err(e) => SandboxAvailability::Unavailable {
                reason: e,
                hint: None,
            },
        }
    }

    fn wrap(
        &self,
        cmd: &CommandSpec,
        policy: &SandboxPolicy,
    ) -> Result<WrappedCommand, SandboxError> {
        let program = find_executable(&self.program)
            .map(|p| lossy(&p))
            .unwrap_or_else(|| self.program.clone());
        let mut args = self.args(cmd, policy);
        args.push("--".into());
        args.push(cmd.program.clone());
        args.extend(cmd.args.iter().cloned());
        Ok(WrappedCommand::plain(CommandSpec {
            program,
            args,
            cwd: cmd.cwd.clone(),
            env: cmd.env.clone(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy(dir: &Path) -> SandboxPolicy {
        SandboxPolicy {
            writable_roots: vec![dir.to_path_buf()],
            deny_write: vec![dir.join(".git/hooks")],
            deny_read: vec![dir.join("secret"), dir.join("missing")],
            network: NetworkMode::Disabled,
            ..Default::default()
        }
    }

    #[test]
    fn builds_mount_order_and_network_flag() {
        let tmp = std::env::temp_dir().join(format!("oort-bwrap-args-{}", std::process::id()));
        std::fs::create_dir_all(tmp.join(".git/hooks")).unwrap();
        std::fs::create_dir_all(tmp.join("secret")).unwrap();
        let tmp = tmp.canonicalize().unwrap();
        let cmd = CommandSpec::shell("echo hi", &tmp);
        let args = BwrapDriver::default().args(&cmd, &policy(&tmp));
        let joined = args.join(" ");
        let bind = joined
            .find(&format!("--bind {0} {0}", tmp.display()))
            .unwrap();
        let ro = joined
            .find(&format!("--ro-bind {0}/.git/hooks", tmp.display()))
            .unwrap();
        let tmpfs = joined
            .find(&format!("--tmpfs {}/secret", tmp.display()))
            .unwrap();
        assert!(bind < ro && ro < tmpfs);
        assert!(!joined.contains("missing"), "nonexistent paths are skipped");
        assert!(args.iter().any(|i: &String| i == "--unshare-net"));
        let full = SandboxPolicy {
            network: NetworkMode::Full,
            ..policy(&tmp)
        };
        assert!(
            !BwrapDriver::default()
                .args(&cmd, &full)
                .iter()
                .any(|i: &String| i == "--unshare-net")
        );
        std::fs::remove_dir_all(&tmp).ok();
    }
}
