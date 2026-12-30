//! `run_command`: on a managed pseudo terminal where one is available, over pipes otherwise.

use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use oort_agent::{LocalTool, ToolContext, ToolError, ToolOutput};
use serde_json::{Value, json};

use super::workspace::{append_nested_instructions, resolve_existing};
use super::{BuiltinContext, opt_str, str_arg, tool_def};
use crate::workspace_backend::{NamedRoot, RemoteHost};
use crate::{CommandPtySpec, PreparedSandbox, RemotePty};

pub struct RunCommand {
    pub(super) ctx: BuiltinContext,
}

tool_def!(RunCommand, "run_command", false,
"Run a shell command in the workspace root (defaults to the primary root in multi-root projects; pass `root` alias or `cwd` inside any attached root) and return its exit code, stdout and stderr. Set `background: true` for long-running servers or builds. Foreground commands close stdin (`/dev/null`) by default so accidental stdin reads return EOF instead of hanging; set `interactive: true` only when manual input via Terminal takeover is needed. When an OS sandbox is configured the command runs confined (writes only inside writable workspace roots and the temp dir, credential directories hidden, network off by default); the first output line says how it ran. Set `network: true` only when the command needs the network, and `sandbox: false` only when it cannot work sandboxed — both make the user approve it. Usually asks the user first.",
{
    "type": "object",
    "properties": {
        "command": { "type": "string", "description": "Shell command executed via `sh -c` in the selected workspace root" },
        "root": { "type": "string", "description": "Optional root alias in a multi-root project (defaults to the primary root)" },
        "cwd": { "type": "string", "description": "Optional working directory relative to the selected root (or `<root>/<subpath>`)" },
        "timeout_secs": { "type": "integer", "minimum": 1, "maximum": 600, "description": "Execution timeout in seconds for foreground commands (default 120, max 600)" },
        "background": { "type": "boolean", "description": "Run detached in the background and return a task_id immediately (default false)" },
        "interactive": { "type": "boolean", "description": "Keep stdin attached to the PTY for interactive input via Terminal takeover (default false; stdin reads EOF from /dev/null)" },
        "network": { "type": "boolean", "description": "Allow network access inside the sandbox (default false; needs the user's approval)" },
        "sandbox": { "type": "boolean", "description": "Set false to run outside the OS sandbox (default true; needs the user's approval)" }
    },
    "required": ["command"]
});

impl RunCommand {
    fn timeout(&self, args: &Value) -> Duration {
        args.get("timeout_secs")
            .and_then(Value::as_u64)
            .map(Duration::from_secs)
            .unwrap_or(self.ctx.commands.default_timeout)
            .min(self.ctx.commands.max_timeout)
    }
}

#[async_trait]
impl LocalTool for RunCommand {
    async fn run(&self, args: Value, ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let ws = self.ctx.workspace_set()?;
        let (target, cwd_rel) =
            ws.resolve_command_root(opt_str(&args, "root"), opt_str(&args, "cwd"))?;
        let command = str_arg(&args, "command")?;
        let sandbox = local_sandbox(&self.ctx, &ws, target, &args);
        if args
            .get("background")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            let local_root = target.backend.local_path().ok_or_else(|| {
                ToolError::Failed("background tasks are only supported on local roots".into())
            })?;
            let dir = match cwd_rel {
                Some(rel) => resolve_existing(local_root, rel)?,
                None => local_root.to_path_buf(),
            };
            let summary = self
                .ctx
                .bg_tasks
                .start(command, &dir, sandbox.as_ref())
                .await?;
            let body = json!({
                "task_id": summary.task_id,
                "pid": summary.pid,
                "status": summary.status,
                "command": summary.command,
                "sandbox": summary.sandbox,
                "root": if target.alias.is_empty() { None } else { Some(target.alias.as_str()) },
                "hint": "Background task started. Use read_background_task, list_background_tasks, or stop_background_task to inspect or stop it."
            });
            return Ok(ToolOutput::ok(
                serde_json::to_string_pretty(&body).unwrap_or_default(),
            ));
        }
        let timeout = self.timeout(&args);
        let interactive = args
            .get("interactive")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if let (Some(backend), Some(session_id)) = (
            self.ctx.command_terminal.as_ref(),
            self.ctx.session_id.as_deref(),
        ) {
            let place = match target.backend.local_path() {
                Some(local_root) => {
                    let dir = match cwd_rel.filter(|s| !s.trim().is_empty()) {
                        Some(rel) => {
                            let d = resolve_existing(local_root, rel)?;
                            if !d.is_dir() {
                                return Err(ToolError::InvalidArguments(format!(
                                    "cwd `{rel}` is not a directory"
                                )));
                            }
                            d
                        }
                        None => local_root.to_path_buf(),
                    };
                    Some(Place::Local {
                        dir,
                        sandbox: sandbox.as_ref(),
                    })
                }
                None => target
                    .backend
                    .remote_pty(cwd_rel, command, interactive)
                    .map(Place::Node),
            };
            if let Some(place) = place
                && let Some(res) = run_command_via_pty(
                    backend.as_ref(),
                    session_id,
                    &target.alias,
                    command,
                    place,
                    timeout,
                    interactive,
                    self.ctx.commands.max_output_bytes,
                    &ctx,
                )
                .await?
            {
                return Ok(append_nested_instructions(&self.ctx, target, cwd_rel, res));
            }
        }
        let res = target
            .backend
            .run_command(
                command,
                cwd_rel,
                timeout,
                self.ctx.commands.max_output_bytes,
                sandbox.as_ref(),
                ctx,
            )
            .await?;
        Ok(append_nested_instructions(&self.ctx, target, cwd_rel, res))
    }
}

/// Builds the shell script run inside a managed command PTY.
/// Non-interactive calls redirect fd 0 from `/dev/null` so accidental stdin reads
/// (e.g. `sed -n 1,120p` without a filename) get EOF immediately instead of blocking until timeout,
/// while stdout/stderr stay attached to the PTY for live output and ANSI colors.
fn pty_shell_command(command: &str, interactive: bool) -> String {
    if interactive || cfg!(windows) {
        command.to_string()
    } else {
        format!("exec </dev/null\n{command}")
    }
}

/// Where a command runs on a pseudo terminal.
enum Place<'a> {
    Local {
        dir: PathBuf,
        sandbox: Option<&'a PreparedSandbox>,
    },
    Node(RemotePty),
}

/// Runs a foreground `run_command` via the managed Command PTY backend (#127).
/// Returns `Ok(None)` if PTY allocation fails so the caller can fall back to pipe execution.
#[allow(clippy::too_many_arguments)]
async fn run_command_via_pty(
    backend: &dyn crate::CommandTerminalBackend,
    session_id: &str,
    root_alias: &str,
    command: &str,
    place: Place<'_>,
    timeout: Duration,
    interactive: bool,
    max_output_bytes: usize,
    ctx: &ToolContext,
) -> Result<Option<ToolOutput>, ToolError> {
    let mut pty_spec = CommandPtySpec {
        session_id: session_id.to_string(),
        root: root_alias.to_string(),
        tool_call_id: (!ctx.call_id.is_empty()).then(|| ctx.call_id.clone()),
        command_display: command.to_string(),
        program: "sh".into(),
        args: Vec::new(),
        cwd: PathBuf::new(),
        env: Vec::new(),
        cols: 120,
        rows: 36,
        sandbox_driver: None,
        output_byte_limit: Some(max_output_bytes),
        origin: crate::CommandOrigin::Command,
        remote: None,
    };
    // `wrapped` keeps temp profiles alive until the child has exited.
    let (wrapped, sandbox, header) = match place {
        Place::Local { dir, sandbox } => {
            let base =
                oort_sandbox::CommandSpec::shell(&pty_shell_command(command, interactive), dir);
            let wrapped = crate::sandboxing::wrap_spec(base, sandbox)?;
            pty_spec.program = wrapped.spec.program.clone();
            pty_spec.args = wrapped.spec.args.clone();
            pty_spec.cwd = wrapped.spec.cwd.clone();
            pty_spec.env = wrapped
                .spec
                .env
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            pty_spec.sandbox_driver = crate::sandboxing::driver_name(sandbox);
            (Some(wrapped), sandbox, crate::sandboxing::header(sandbox))
        }
        Place::Node(remote) => {
            pty_spec.cwd = Path::new(&remote.root).join(&remote.cwd);
            let header = crate::node::header(&remote.node, &remote.root);
            pty_spec.remote = Some(remote);
            (None, None, Some(header))
        }
    };
    let handle = match backend.spawn_command(pty_spec).await {
        Ok(h) => h,
        Err(e) => {
            tracing::debug!(error = %e, "command PTY spawn unavailable; falling back to pipe");
            drop(wrapped);
            return Ok(None);
        }
    };

    // Forward live PTY chunks to the inline chat tool card.
    let mut rx = handle.subscribe_chunks();
    let emit_ctx = ctx.clone();
    let forwarder = tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(bytes) => {
                    let s = String::from_utf8_lossy(&bytes);
                    emit_ctx.emit_output("stdout", &s);
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    let (exit, timed_out) = tokio::select! {
        st = handle.wait_for_exit() => (Some(st), false),
        _ = tokio::time::sleep(timeout) => {
            handle.kill();
            if let Some(w) = &wrapped {
                w.spawn_cleanup();
            }
            (None, true)
        }
        _ = ctx.cancel.cancelled() => {
            handle.kill();
            if let Some(w) = &wrapped {
                w.spawn_cleanup();
            }
            forwarder.abort();
            return Err(ToolError::Cancelled);
        }
    };

    // Let trailing PTY bytes flush into the accumulator and chat card.
    tokio::time::sleep(Duration::from_millis(30)).await;
    forwarder.abort();
    handle.release();
    drop(wrapped);

    let (mut stdout, _truncated, final_status) = handle.output(Some(max_output_bytes));
    let exit_status = exit.or(final_status);
    let aborted_by_user = exit_status.as_ref().is_some_and(|s| s.aborted_by_user);
    if aborted_by_user {
        if !stdout.is_empty() && !stdout.ends_with('\n') {
            stdout.push('\n');
        }
        stdout.push_str("[command aborted by user]");
    }
    let exit_code = exit_status.and_then(|s| s.exit_code);
    let failed = timed_out || aborted_by_user || exit_code != Some(0);
    let hint = if failed && !timed_out && !aborted_by_user {
        crate::sandboxing::block_hint(sandbox, &stdout).map(|(_, h)| h)
    } else {
        None
    };
    Ok(Some(crate::workspace_backend::command_output(
        header,
        exit_code,
        timed_out,
        timeout,
        stdout,
        String::new(),
        hint,
    )))
}

/// The sandbox for a call on `target` (remote roots are never wrapped locally).
fn local_sandbox(
    ctx: &BuiltinContext,
    ws: &crate::WorkspaceSet,
    target: &NamedRoot,
    args: &Value,
) -> Option<crate::PreparedSandbox> {
    if target.backend.is_remote() {
        return None;
    }
    let (network, unsandboxed) = crate::sandboxing::command_flags(args);
    crate::sandboxing::prepare(&ctx.sandbox.current(), Some(ws), network, unsandboxed)
}

/// Approval preview: the command, where it runs and for how long at most.
pub fn command_preview(args: &Value, ctx: &BuiltinContext) -> Option<Value> {
    let cmd = args.get("command")?.as_str()?;
    let opts = &ctx.commands;
    let timeout = args
        .get("timeout_secs")
        .and_then(Value::as_u64)
        .map(Duration::from_secs)
        .unwrap_or(opts.default_timeout)
        .min(opts.max_timeout);
    let background = args
        .get("background")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let (network, unsandboxed) = crate::sandboxing::command_flags(args);
    let active = ctx.sandbox.current();
    let ws = ctx.workspace_set().ok();
    let prepared = crate::sandboxing::prepare(&active, ws.as_deref(), network, unsandboxed);
    let sandbox = crate::sandboxing::preview(prepared.as_ref(), &active);
    let (root_alias, cwd_display, host) = match ctx.workspace_set().ok().and_then(|ws| {
        ws.resolve_command_root(opt_str(args, "root"), opt_str(args, "cwd"))
            .ok()
            .map(|(t, rel)| {
                let base = t.backend.root_display();
                let full = match rel {
                    Some(r) => format!("{base}/{r}"),
                    None => base,
                };
                let alias = (!t.alias.is_empty()).then(|| t.alias.clone());
                (alias, Some(full), t.backend.remote_host())
            })
    }) {
        Some(found) => found,
        None => (
            None,
            ctx.workspace_root.as_ref().map(|p| p.display().to_string()),
            None,
        ),
    };
    // Remote commands are never wrapped by the local OS sandbox.
    let sandbox = if host.is_some() { Value::Null } else { sandbox };
    Some(json!({
        "kind": "command",
        "command": cmd,
        "root": root_alias,
        "cwd": cwd_display,
        "timeout_secs": timeout.as_secs(),
        "background": background,
        "sandbox": sandbox,
        "ssh_host": host.as_ref().and_then(RemoteHost::ssh_host),
        "remote_node": host.as_ref().and_then(RemoteHost::remote_node),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    struct RecordingHandle;

    #[async_trait]
    impl crate::ManagedCommandHandle for RecordingHandle {
        fn term_id(&self) -> &str {
            "term_test"
        }

        fn subscribe_chunks(&self) -> tokio::sync::broadcast::Receiver<Vec<u8>> {
            let (_tx, rx) = tokio::sync::broadcast::channel(1);
            rx
        }

        fn output(
            &self,
            _byte_limit: Option<usize>,
        ) -> (String, bool, Option<crate::CommandExitStatus>) {
            (
                String::new(),
                false,
                Some(crate::CommandExitStatus {
                    exit_code: Some(0),
                    signal: None,
                    aborted_by_user: false,
                }),
            )
        }

        async fn wait_for_exit(&self) -> crate::CommandExitStatus {
            crate::CommandExitStatus {
                exit_code: Some(0),
                signal: None,
                aborted_by_user: false,
            }
        }

        fn kill(&self) {}

        fn release(&self) {}
    }

    struct RecordingBackend {
        specs: Mutex<Vec<crate::CommandPtySpec>>,
    }

    #[async_trait]
    impl crate::CommandTerminalBackend for RecordingBackend {
        async fn spawn_command(
            &self,
            spec: crate::CommandPtySpec,
        ) -> Result<Arc<dyn crate::ManagedCommandHandle>, ToolError> {
            self.specs.lock().unwrap().push(spec);
            Ok(Arc::new(RecordingHandle))
        }
    }

    #[test]
    fn pty_shell_command_closes_stdin_unless_interactive() {
        assert_eq!(pty_shell_command("sed -n 1,120p", true), "sed -n 1,120p");
        #[cfg(not(windows))]
        assert_eq!(
            pty_shell_command("sed -n 1,120p", false),
            "exec </dev/null\nsed -n 1,120p"
        );
    }

    #[tokio::test]
    async fn run_command_via_pty_keeps_display_clean_and_wraps_non_interactive() {
        let backend = RecordingBackend {
            specs: Mutex::new(Vec::new()),
        };
        let local = || Place::Local {
            dir: std::env::temp_dir(),
            sandbox: None,
        };
        let ctx = ToolContext::new("c1", tokio_util::sync::CancellationToken::new());

        let _ = run_command_via_pty(
            &backend,
            "s1",
            "",
            "sed -n 1,120p",
            local(),
            Duration::from_secs(5),
            false,
            1024,
            &ctx,
        )
        .await
        .unwrap();

        let _ = run_command_via_pty(
            &backend,
            "s1",
            "",
            "sed -n 1,120p",
            local(),
            Duration::from_secs(5),
            true,
            1024,
            &ctx,
        )
        .await
        .unwrap();

        let specs = backend.specs.lock().unwrap();
        assert_eq!(specs.len(), 2);
        assert_eq!(specs[0].command_display, "sed -n 1,120p");
        assert_eq!(specs[1].command_display, "sed -n 1,120p");
        #[cfg(not(windows))]
        assert_eq!(specs[0].args, vec!["-c", "exec </dev/null\nsed -n 1,120p"]);
        #[cfg(not(windows))]
        assert_eq!(specs[1].args, vec!["-c", "sed -n 1,120p"]);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn non_interactive_wrapper_returns_eof_and_preserves_pipes_and_heredocs() {
        let sed_eof = tokio::time::timeout(
            Duration::from_secs(2),
            tokio::process::Command::new("sh")
                .args(["-c", &pty_shell_command("sed -n 1,120p", false)])
                .stdin(std::process::Stdio::piped())
                .output(),
        )
        .await
        .expect("sed must not block waiting for stdin")
        .unwrap();
        assert!(sed_eof.status.success());
        assert!(sed_eof.stdout.is_empty());

        for (script, expected) in [
            ("echo hi | sed -n 1p", "hi\n"),
            ("# leading comment\necho ok", "ok\n"),
            ("cat <<'EOF'\nheredoc\nEOF", "heredoc\n"),
        ] {
            let out = tokio::process::Command::new("sh")
                .args(["-c", &pty_shell_command(script, false)])
                .output()
                .await
                .unwrap();
            assert!(out.status.success(), "{script}");
            assert_eq!(String::from_utf8_lossy(&out.stdout), expected, "{script}");
        }
    }
}
