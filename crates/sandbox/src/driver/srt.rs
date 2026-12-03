//! Anthropic `sandbox-runtime` (`srt`) adapter: the policy becomes a temporary settings JSON
//! and the command runs as `srt --settings <tmp> -- <cmd>`. Supports domain allowlists.

use async_trait::async_trait;
use serde_json::{Value, json};

use super::lossy;
use crate::detect::{find_executable, run_probe};
use crate::{
    Capabilities, CommandSpec, NetworkMode, SandboxAvailability, SandboxDriver, SandboxError,
    SandboxPolicy, TempGuard, WrappedCommand,
};

#[derive(Debug, Clone)]
pub struct SrtDriver {
    /// Configured executable; otherwise `srt` on `PATH`.
    pub program: Option<String>,
}

impl SrtDriver {
    pub fn new(program: Option<String>) -> Self {
        Self {
            program: program.filter(|p| !p.trim().is_empty()),
        }
    }

    fn resolve(&self) -> Option<std::path::PathBuf> {
        find_executable(self.program.as_deref().unwrap_or("srt"))
    }
}

/// The `srt` settings document for `policy`.
pub fn settings_json(policy: &SandboxPolicy) -> Value {
    let paths = |v: &[std::path::PathBuf]| v.iter().map(|p| lossy(p)).collect::<Vec<_>>();
    let allowed: Vec<String> = match &policy.network {
        NetworkMode::Disabled => Vec::new(),
        NetworkMode::AllowDomains(d) => d.clone(),
        NetworkMode::Full => vec!["*".into()],
    };
    json!({
        "network": {
            "allowedDomains": allowed,
            "deniedDomains": [],
            "allowLocalBinding": policy.allow_local_binding,
        },
        "filesystem": {
            "denyRead": paths(&policy.deny_read),
            "allowWrite": paths(&policy.writable_roots),
            "denyWrite": paths(&policy.deny_write),
        }
    })
}

#[async_trait]
impl SandboxDriver for SrtDriver {
    fn id(&self) -> &'static str {
        "srt"
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            filesystem: true,
            network: true,
            domain_filter: true,
        }
    }

    async fn probe(&self) -> SandboxAvailability {
        let Some(path) = self.resolve() else {
            return SandboxAvailability::Unavailable {
                reason: "`srt` was not found (not installed)".into(),
                hint: Some("npm install -g @anthropic-ai/sandbox-runtime".into()),
            };
        };
        match run_probe(&path, &["--version"]).await {
            Ok(r) if r.success => SandboxAvailability::Available {
                path: Some(lossy(&path)),
                detail: Some(r.stdout).filter(|s| !s.is_empty()),
            },
            Ok(r) => SandboxAvailability::Unavailable {
                reason: format!("`srt --version` failed: {}", r.stderr),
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
        let program = self
            .resolve()
            .ok_or_else(|| SandboxError::Unavailable("srt".into(), "not installed".into()))?;
        let doc = serde_json::to_vec_pretty(&settings_json(policy))
            .map_err(|e| SandboxError::Io(e.to_string()))?;
        let guard = TempGuard::write(".srt-settings.json", &doc)?;
        let mut args = vec![
            "--settings".to_string(),
            lossy(guard.path()),
            "--".into(),
            cmd.program.clone(),
        ];
        args.extend(cmd.args.iter().cloned());
        Ok(WrappedCommand {
            spec: CommandSpec {
                program: lossy(&program),
                args,
                cwd: cmd.cwd.clone(),
                env: cmd.env.clone(),
            },
            guards: vec![guard],
            cleanup: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serializes_policy() {
        let v = settings_json(&SandboxPolicy {
            writable_roots: vec!["/w".into(), "/tmp".into()],
            deny_read: vec!["/h/.ssh".into()],
            deny_write: vec!["/w/.env".into()],
            network: NetworkMode::AllowDomains(vec!["crates.io".into()]),
            allow_local_binding: false,
            ..Default::default()
        });
        assert_eq!(v["network"]["allowedDomains"], json!(["crates.io"]));
        assert_eq!(v["network"]["allowLocalBinding"], json!(false));
        assert_eq!(v["filesystem"]["allowWrite"], json!(["/w", "/tmp"]));
        assert_eq!(v["filesystem"]["denyRead"], json!(["/h/.ssh"]));
        assert_eq!(v["filesystem"]["denyWrite"], json!(["/w/.env"]));
        let off = settings_json(&SandboxPolicy::default());
        assert_eq!(off["network"]["allowedDomains"], json!([]));
    }

    #[test]
    fn temp_settings_live_until_dropped() {
        // Uses a fake `srt` path so wrap can run without srt installed.
        let exe = std::env::current_exe().unwrap();
        let d = SrtDriver::new(Some(exe.to_string_lossy().into_owned()));
        let w = d
            .wrap(&CommandSpec::shell("true", "/"), &SandboxPolicy::default())
            .unwrap();
        let path = w.guards[0].path().to_path_buf();
        assert!(path.exists());
        assert_eq!(w.spec.args[0], "--settings");
        assert_eq!(w.spec.args[2], "--");
        drop(w);
        assert!(!path.exists());
    }
}
