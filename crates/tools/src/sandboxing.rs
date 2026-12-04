//! How `run_command` and background tasks use [`oort_sandbox`]: the per-command policy built
//! from the session's workspace roots and the user's sandbox settings.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use oort_agent::ToolError;
use oort_sandbox::policy::{DEFAULT_DENY_WRITE, default_deny_read, expand_home, home_dir};
use oort_sandbox::{
    ActiveSandbox, BlockKind, CommandMode, CommandSpec, SandboxDriver, SandboxPolicy,
    WrappedCommand,
};
use serde_json::{Value, json};

use crate::WorkspaceSet;

/// The sandbox one command runs under.
#[derive(Clone)]
pub struct PreparedSandbox {
    pub mode: CommandMode,
    pub driver: Arc<dyn SandboxDriver>,
    pub policy: SandboxPolicy,
}

impl std::fmt::Debug for PreparedSandbox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedSandbox")
            .field("mode", &self.mode)
            .field("policy", &self.policy)
            .finish()
    }
}

/// The `network` / `sandbox` flags of a `run_command` call.
pub fn command_flags(args: &Value) -> (bool, bool) {
    let network = args
        .get("network")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let unsandboxed = args.get("sandbox").and_then(Value::as_bool) == Some(false);
    (network, unsandboxed)
}

/// Builds the policy for a command in `ws`.
pub fn policy_for(
    active: &ActiveSandbox,
    ws: Option<&WorkspaceSet>,
    network: bool,
) -> SandboxPolicy {
    let s = &active.settings;
    let home = home_dir();
    let mut writable: Vec<PathBuf> = Vec::new();
    let mut read_only: Vec<PathBuf> = Vec::new();
    if let Some(ws) = ws {
        for r in ws.roots() {
            let Some(path) = r.backend.local_path() else {
                continue;
            };
            if r.read_only || r.backend.read_only() {
                read_only.push(path.to_path_buf());
            } else {
                writable.push(path.to_path_buf());
            }
        }
    }
    let mut deny_write: Vec<PathBuf> = Vec::new();
    for root in &writable {
        for rel in DEFAULT_DENY_WRITE {
            deny_write.push(root.join(rel));
        }
        for extra in &s.extra_deny_write {
            let p = Path::new(extra.trim());
            if !p.as_os_str().is_empty() && !p.is_absolute() && !extra.trim().starts_with('~') {
                deny_write.push(root.join(p));
            }
        }
    }
    for extra in &s.extra_deny_write {
        let t = extra.trim();
        if t.starts_with('/') || t.starts_with('~') {
            deny_write.push(expand_home(t, home.as_deref()));
        }
    }
    // A linked Git worktree (#106) commits through its `.git/worktrees/<name>` directory and
    // the shared objects / refs / logs; hooks and config stay read-only.
    let git_dirs: Vec<PathBuf> = writable
        .iter()
        .flat_map(|root| crate::worktree::linked_worktree_git_dirs(root))
        .collect();
    for dir in &git_dirs {
        deny_write.push(dir.join("hooks"));
    }
    writable.extend(git_dirs);
    let temp = std::env::temp_dir();
    writable.push(temp.canonicalize().unwrap_or(temp));
    writable.extend(
        s.extra_writable
            .iter()
            .filter(|p| !p.trim().is_empty())
            .map(|p| expand_home(p, home.as_deref())),
    );
    let mut deny_read = default_deny_read(home.as_deref());
    deny_read.extend(
        s.extra_deny_read
            .iter()
            .filter(|p| !p.trim().is_empty())
            .map(|p| expand_home(p, home.as_deref())),
    );
    SandboxPolicy {
        writable_roots: writable,
        read_only_roots: read_only,
        deny_read,
        deny_write,
        network: active.network_for(network),
        allow_local_binding: s.allow_local_binding,
    }
    .normalized()
}

/// The sandbox for one call, or `None` when sandboxing is off entirely.
pub fn prepare(
    active: &ActiveSandbox,
    ws: Option<&WorkspaceSet>,
    network: bool,
    unsandboxed: bool,
) -> Option<PreparedSandbox> {
    if active.settings.driver == oort_sandbox::DriverKind::None {
        return None;
    }
    Some(PreparedSandbox {
        mode: active.mode_for(network, unsandboxed),
        driver: Arc::clone(&active.selected),
        policy: policy_for(active, ws, network),
    })
}

/// Wraps an arbitrary [`CommandSpec`] with `sandbox` when enforcing.
pub fn wrap_spec(
    spec: CommandSpec,
    sandbox: Option<&PreparedSandbox>,
) -> Result<WrappedCommand, ToolError> {
    match sandbox {
        Some(sb) if sb.mode.is_sandboxed() => sb
            .driver
            .wrap(&spec, &sb.policy)
            .map_err(|e| ToolError::Failed(format!("sandbox: {e}"))),
        _ => Ok(WrappedCommand::plain(spec)),
    }
}

/// Name of the active sandbox driver (`bwrap`, `seatbelt`, `docker`, ...), if enforcing.
pub fn driver_name(sandbox: Option<&PreparedSandbox>) -> Option<String> {
    match sandbox.map(|s| &s.mode) {
        Some(CommandMode::Sandboxed { driver, .. }) => Some((*driver).to_string()),
        _ => None,
    }
}

/// `sh -c command` in `dir`, wrapped when `sandbox` enforces, in its own process group.
pub fn shell_command(
    command: &str,
    dir: &Path,
    sandbox: Option<&PreparedSandbox>,
) -> Result<(tokio::process::Command, WrappedCommand), ToolError> {
    let spec = CommandSpec::shell(command, dir);
    let wrapped = match sandbox {
        Some(sb) if sb.mode.is_sandboxed() => sb
            .driver
            .wrap(&spec, &sb.policy)
            .map_err(|e| ToolError::Failed(format!("sandbox: {e}")))?,
        _ => WrappedCommand::plain(spec),
    };
    #[allow(unused_mut)]
    let mut cmd = wrapped.spec.to_tokio();
    #[cfg(unix)]
    cmd.process_group(0);
    Ok((cmd, wrapped))
}

/// The `sandbox: …` header line of a command result.
pub fn header(sandbox: Option<&PreparedSandbox>) -> Option<String> {
    sandbox.map(|s| format!("sandbox: {}", s.mode.label()))
}

/// A hint appended to a failed sandboxed command's output when the sandbox likely blocked it.
pub fn block_hint(sandbox: Option<&PreparedSandbox>, output: &str) -> Option<(BlockKind, String)> {
    let sb = sandbox?;
    let CommandMode::Sandboxed { network, .. } = &sb.mode else {
        return None;
    };
    let kind = oort_sandbox::diagnose_block(output, network)?;
    let advice = match kind {
        BlockKind::Network => {
            "network access is disabled in the sandbox; if the command needs the network, retry with `network: true` (the user will be asked)"
        }
        BlockKind::Filesystem => {
            "the sandbox only allows writes inside writable workspace roots and the temp dir; if the command must write elsewhere, retry with `sandbox: false` (the user will be asked)"
        }
    };
    Some((
        kind,
        format!("[sandbox-blocked: {}] {advice}", kind.as_str()),
    ))
}

/// Approval preview fields describing how the command would run.
pub fn preview(sandbox: Option<&PreparedSandbox>, active: &ActiveSandbox) -> Value {
    match sandbox {
        None => {
            json!({ "sandboxed": false, "driver": "none", "network": "unsandboxed", "enabled": false })
        }
        Some(sb) => match &sb.mode {
            CommandMode::Sandboxed { driver, network } => json!({
                "sandboxed": true,
                "enabled": true,
                "driver": driver,
                "network": network.label(),
                "domains": match network {
                    oort_sandbox::NetworkMode::AllowDomains(d) => d.clone(),
                    _ => Vec::new(),
                },
            }),
            CommandMode::Unsandboxed => json!({
                "sandboxed": false,
                "enabled": true,
                "driver": "none",
                "network": "unsandboxed",
                "reason": if active.enforcing() { "requested" } else { "unavailable" },
            }),
        },
    }
}
