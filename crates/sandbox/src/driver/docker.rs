//! Docker / Podman: each command runs in a disposable container that only sees the
//! workspace roots (credentials are never mounted). `--network=none` when offline.
//!
//! Killing the `docker run` client does not stop the container, so the wrapped command names
//! the container and carries a `rm -f` cleanup for timeouts and cancellation.

use std::path::Path;

use async_trait::async_trait;

use super::{existing, lossy};
use crate::detect::{find_executable, run_probe};
use crate::{
    Capabilities, CommandSpec, NetworkMode, SandboxAvailability, SandboxDriver, SandboxError,
    SandboxPolicy, WrappedCommand,
};

#[derive(Debug, Clone)]
pub struct DockerDriver {
    /// Configured `docker` / `podman` executable; otherwise whichever is on `PATH`.
    pub program: Option<String>,
    pub image: String,
}

impl DockerDriver {
    pub fn new(program: Option<String>, image: String) -> Self {
        Self {
            program: program.filter(|p| !p.trim().is_empty()),
            image: if image.trim().is_empty() {
                crate::DEFAULT_DOCKER_IMAGE.into()
            } else {
                image
            },
        }
    }

    fn resolve(&self) -> Option<std::path::PathBuf> {
        match &self.program {
            Some(p) => find_executable(p),
            None => find_executable("docker").or_else(|| find_executable("podman")),
        }
    }

    fn is_podman(program: &Path) -> bool {
        program
            .file_name()
            .is_some_and(|n| n.to_string_lossy().contains("podman"))
    }

    /// `run …` arguments up to (and including) the image.
    pub fn run_args(
        &self,
        program: &Path,
        name: &str,
        cmd: &CommandSpec,
        policy: &SandboxPolicy,
    ) -> Vec<String> {
        let mut a: Vec<String> = vec![
            "run".into(),
            "--rm".into(),
            "-i".into(),
            "--init".into(),
            "--name".into(),
            name.into(),
        ];
        if !matches!(policy.network, NetworkMode::Full) {
            a.push("--network=none".into());
        }
        if Self::is_podman(program) {
            a.push("--userns=keep-id".into());
            a.push("--security-opt".into());
            a.push("label=disable".into());
        } else {
            #[cfg(unix)]
            {
                // SAFETY: plain getters without side effects.
                let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
                a.push("--user".into());
                a.push(format!("{uid}:{gid}"));
            }
        }
        fn vol(a: &mut Vec<String>, src: &Path, dst: &Path, ro: bool) {
            a.push("-v".into());
            a.push(format!(
                "{}:{}{}",
                lossy(src),
                lossy(dst),
                if ro { ":ro" } else { "" }
            ));
        }
        let writable = existing(&policy.writable_roots);
        for w in &writable {
            vol(&mut a, w, w, false);
        }
        for r in existing(&policy.read_only_roots) {
            vol(&mut a, &r, &r, true);
        }
        for d in existing(&policy.deny_write) {
            if writable.iter().any(|w| d.starts_with(w)) {
                vol(&mut a, &d, &d, true);
            }
        }
        for d in existing(&policy.deny_read) {
            if writable.iter().any(|w| d.starts_with(w)) {
                if d.is_dir() {
                    a.push("--tmpfs".into());
                    a.push(lossy(&d));
                } else {
                    vol(&mut a, Path::new("/dev/null"), &d, true);
                }
            }
        }
        for (k, v) in &cmd.env {
            a.push("-e".into());
            a.push(format!("{k}={v}"));
        }
        a.push("-w".into());
        a.push(lossy(&cmd.cwd));
        a.push(self.image.clone());
        a
    }
}

#[async_trait]
impl SandboxDriver for DockerDriver {
    fn id(&self) -> &'static str {
        "docker"
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            filesystem: true,
            network: true,
            domain_filter: false,
        }
    }

    async fn probe(&self) -> SandboxAvailability {
        let Some(path) = self.resolve() else {
            return SandboxAvailability::Unavailable {
                reason: "neither `docker` nor `podman` was found on PATH".into(),
                hint: None,
            };
        };
        match run_probe(&path, &["info"]).await {
            Ok(r) if r.success => SandboxAvailability::Available {
                path: Some(lossy(&path)),
                detail: Some(self.image.clone()),
            },
            Ok(r) => SandboxAvailability::Unavailable {
                reason: format!(
                    "`{} info` failed (is the daemon running?): {}",
                    path.display(),
                    r.stderr.lines().next().unwrap_or_default()
                ),
                hint: None,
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
        let program = self.resolve().ok_or_else(|| {
            SandboxError::Unavailable("docker".into(), "docker/podman not found".into())
        })?;
        let name = format!("oort-sbx-{}", uuid::Uuid::now_v7().simple());
        let mut args = self.run_args(&program, &name, cmd, policy);
        args.push(cmd.program.clone());
        args.extend(cmd.args.iter().cloned());
        let program_s = lossy(&program);
        Ok(WrappedCommand {
            spec: CommandSpec {
                program: program_s.clone(),
                args,
                cwd: cmd.cwd.clone(),
                env: Default::default(),
            },
            guards: Vec::new(),
            cleanup: Some(CommandSpec {
                program: program_s,
                args: vec!["rm".into(), "-f".into(), name],
                cwd: cmd.cwd.clone(),
                env: Default::default(),
            }),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mounts_only_workspace() {
        let tmp = std::env::temp_dir().canonicalize().unwrap();
        let d = DockerDriver::new(None, String::new());
        let cmd = CommandSpec::shell("ls", &tmp);
        let policy = SandboxPolicy {
            writable_roots: vec![tmp.clone()],
            deny_read: vec!["/definitely/not/here/.ssh".into()],
            ..Default::default()
        };
        let a = d.run_args(Path::new("/usr/bin/docker"), "n", &cmd, &policy);
        let j = a.join(" ");
        assert!(j.contains("--network=none"));
        assert!(j.contains(&format!("-v {0}:{0}", tmp.display())));
        assert!(!j.contains(".ssh"));
        assert!(j.ends_with(crate::DEFAULT_DOCKER_IMAGE));
        let p = d.run_args(Path::new("/usr/bin/podman"), "n", &cmd, &policy);
        assert!(p.contains(&"--userns=keep-id".to_string()));
    }
}
