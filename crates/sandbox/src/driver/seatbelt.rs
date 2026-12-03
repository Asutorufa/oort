//! macOS Seatbelt (`/usr/bin/sandbox-exec`) with a profile generated from the policy.
//!
//! Every allow rule carries its own exclusions (`require-not`), so the result does not depend
//! on how Seatbelt orders overlapping rules.

use std::path::{Path, PathBuf};

use async_trait::async_trait;

use super::{lossy, real};
use crate::detect::run_probe;
use crate::{
    Capabilities, CommandSpec, NetworkMode, SandboxAvailability, SandboxDriver, SandboxError,
    SandboxPolicy, WrappedCommand,
};

const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

/// Process, IPC and system rules most toolchains (git, cargo, python, node) need.
const BASE_PROFILE: &str = include_str!("../../profiles/seatbelt_base.sbpl");

#[derive(Debug, Clone)]
pub struct SeatbeltDriver {
    pub program: PathBuf,
}

impl Default for SeatbeltDriver {
    fn default() -> Self {
        Self {
            program: PathBuf::from(SANDBOX_EXEC),
        }
    }
}

/// A Seatbelt string literal.
fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Canonical form when it exists (`/var` → `/private/var`), otherwise as given.
fn path_str(p: &Path) -> String {
    lossy(&real(p).unwrap_or_else(|| p.to_path_buf()))
}

fn subpaths(paths: &[PathBuf]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for p in paths {
        let s = format!("(subpath {})", quote(&path_str(p)));
        if !out.contains(&s) {
            out.push(s);
        }
    }
    out
}

fn any_of(filters: &[String]) -> String {
    format!("(require-any {})", filters.join(" "))
}

/// The `.sbpl` profile for `policy`.
pub fn profile(policy: &SandboxPolicy) -> String {
    let mut p = String::from(BASE_PROFILE);
    let deny_read = subpaths(&policy.deny_read);
    let deny_write = subpaths(&policy.deny_write);
    let writable = subpaths(&policy.writable_roots);

    p.push_str("\n; reads: everything except deny_read\n");
    if deny_read.is_empty() {
        p.push_str("(allow file-read*)\n");
    } else {
        p.push_str(&format!(
            "(allow file-read* (require-not {}))\n",
            any_of(&deny_read)
        ));
    }

    p.push_str("\n; writes: writable roots minus deny_write / deny_read\n");
    if !writable.is_empty() {
        let mut excluded = deny_write.clone();
        excluded.extend(deny_read.iter().cloned());
        if excluded.is_empty() {
            p.push_str(&format!("(allow file-write* {})\n", any_of(&writable)));
        } else {
            p.push_str(&format!(
                "(allow file-write* (require-all {} (require-not {})))\n",
                any_of(&writable),
                any_of(&excluded)
            ));
        }
    }

    p.push_str("\n; network\n");
    match &policy.network {
        NetworkMode::Full => p.push_str("(allow network*)\n"),
        NetworkMode::Disabled | NetworkMode::AllowDomains(_) => {
            if policy.allow_local_binding {
                p.push_str(
                    "(allow network-bind (local ip \"localhost:*\"))\n\
                     (allow network-inbound (local ip \"localhost:*\"))\n\
                     (allow network-outbound (remote ip \"localhost:*\"))\n",
                );
            }
        }
    }
    p
}

#[async_trait]
impl SandboxDriver for SeatbeltDriver {
    fn id(&self) -> &'static str {
        "seatbelt"
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            filesystem: true,
            network: true,
            domain_filter: false,
        }
    }

    async fn probe(&self) -> SandboxAvailability {
        if !cfg!(target_os = "macos") {
            return SandboxAvailability::Unavailable {
                reason: "Seatbelt (sandbox-exec) only runs on macOS".into(),
                hint: None,
            };
        }
        if !self.program.is_file() {
            return SandboxAvailability::Unavailable {
                reason: format!("{} was not found", self.program.display()),
                hint: None,
            };
        }
        match run_probe(
            &self.program,
            &["-p", "(version 1)(allow default)", "/usr/bin/true"],
        )
        .await
        {
            Ok(r) if r.success => SandboxAvailability::Available {
                path: Some(lossy(&self.program)),
                detail: None,
            },
            Ok(r) => SandboxAvailability::Unavailable {
                reason: format!("sandbox-exec failed: {}", r.stderr),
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
        let mut args = vec!["-p".to_string(), profile(policy), "--".into()];
        args.push(cmd.program.clone());
        args.extend(cmd.args.iter().cloned());
        Ok(WrappedCommand::plain(CommandSpec {
            program: lossy(&self.program),
            args,
            cwd: cmd.cwd.clone(),
            env: cmd.env.clone(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_and_generates_rules() {
        assert_eq!(quote(r#"a"b\c"#), r#""a\"b\\c""#);
        let policy = SandboxPolicy {
            writable_roots: vec!["/nonexistent/work space".into()],
            deny_write: vec!["/nonexistent/work space/.git/hooks".into()],
            deny_read: vec!["/nonexistent/home/.ssh".into()],
            network: NetworkMode::Disabled,
            allow_local_binding: true,
            ..Default::default()
        };
        let p = profile(&policy);
        assert!(p.starts_with("(version 1)"));
        assert!(p.contains("(deny default)"));
        assert!(p.contains(
            r#"(allow file-read* (require-not (require-any (subpath "/nonexistent/home/.ssh"))))"#
        ));
        assert!(p.contains(r#"(allow file-write* (require-all (require-any (subpath "/nonexistent/work space")) (require-not (require-any (subpath "/nonexistent/work space/.git/hooks") (subpath "/nonexistent/home/.ssh")))))"#));
        assert!(!p.contains("(allow network*)"));
        assert!(p.contains("localhost:*"));
        let full = profile(&SandboxPolicy {
            network: NetworkMode::Full,
            ..policy
        });
        assert!(full.contains("(allow network*)"));
    }
}
