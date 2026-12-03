//! Remote SSH workspaces (#100) over the system OpenSSH client.
//!
//! Every call runs `ssh` with a shared `ControlMaster` socket per host (`ControlPersist`), so
//! `~/.ssh/config` (`ProxyJump`, `Match`, agents, FIDO2 keys, …) works unchanged, keys never
//! touch oort, and repeated tool calls reuse one authenticated connection. Nothing has to be
//! installed on the remote host: operations are small POSIX `sh` scripts confined to the root
//! (`..` and symlink escapes are rejected on the remote side, after `realpath`).

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use oort_agent::{ToolContext, ToolError, ToolOutput};
use serde::Serialize;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

use crate::builtin::MAX_RAW_OUTPUT_BYTES;
use crate::builtin::workspace::{MAX_FILE_INDEX_BYTES, summary};
use crate::sandboxing::PreparedSandbox;
use crate::workspace_backend::{
    GrepRequest, GrepResult, PlannedFileChange, WorkspaceBackend, command_output, compute_edit,
    compute_write, format_read, format_search_in_file, glob_matcher, grab, spawn_readers,
};

/// Timeout of one short remote operation (file read/write, listing, git).
const OP_TIMEOUT: Duration = Duration::from_secs(60);
/// Upper bound of files listed for `glob` and `@` mentions.
const MAX_LISTED_FILES: usize = 50_000;
/// Exit code of the confinement prelude (`die`).
const DIE: i32 = 97;

// ----- target & command line -----------------------------------------------------------------

/// `StrictHostKeyChecking` value (never `no`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum StrictHostKey {
    #[default]
    Yes,
    AcceptNew,
}

impl StrictHostKey {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim() {
            "yes" | "" => Some(Self::Yes),
            "accept-new" => Some(Self::AcceptNew),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Yes => "yes",
            Self::AcceptNew => "accept-new",
        }
    }
}

/// One configured SSH host (credentials are resolved by OpenSSH itself).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshTarget {
    pub id: String,
    /// Display label (`gpu-box`).
    pub name: String,
    /// Hostname, IP address or `~/.ssh/config` alias.
    pub host: String,
    pub port: Option<u16>,
    pub username: Option<String>,
    pub identity_file: Option<String>,
    pub proxy_jump: Option<String>,
    pub strict_host_key: StrictHostKey,
}

fn bad_token(field: &str, v: &str) -> Option<String> {
    if v.is_empty() {
        return Some(format!("{field} must not be empty"));
    }
    if v.starts_with('-') {
        return Some(format!("{field} may not start with `-`"));
    }
    if v.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Some(format!(
            "{field} may not contain spaces or control characters"
        ));
    }
    None
}

impl SshTarget {
    /// Rejects values that could be read as `ssh` options.
    pub fn validate(&self) -> Result<(), String> {
        if let Some(e) = bad_token("host", self.host.trim()) {
            return Err(e);
        }
        if let Some(u) = &self.username
            && let Some(e) = bad_token("username", u)
        {
            return Err(e);
        }
        if let Some(j) = &self.proxy_jump
            && let Some(e) = bad_token("proxy_jump", j)
        {
            return Err(e);
        }
        if let Some(i) = &self.identity_file
            && (i.trim().is_empty() || i.chars().any(char::is_control))
        {
            return Err("identity_file must be a path".into());
        }
        if self.port == Some(0) {
            return Err("port must be between 1 and 65535".into());
        }
        Ok(())
    }

    /// `ssh` options shared by every call (without the destination).
    fn options(&self) -> Vec<String> {
        let control = control_dir().join("%C");
        let mut a: Vec<String> = [
            "-T",
            "-o",
            "BatchMode=yes",
            "-o",
            "ConnectTimeout=10",
            "-o",
            "ServerAliveInterval=30",
            "-o",
            "ServerAliveCountMax=3",
            "-o",
            "ControlMaster=auto",
            "-o",
            "ControlPersist=300",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        a.push("-o".into());
        a.push(format!("ControlPath={}", control.display()));
        a.push("-o".into());
        a.push(format!(
            "StrictHostKeyChecking={}",
            self.strict_host_key.as_str()
        ));
        if let Some(p) = self.port {
            a.push("-p".into());
            a.push(p.to_string());
        }
        if let Some(u) = self.username.as_deref().filter(|u| !u.is_empty()) {
            a.push("-l".into());
            a.push(u.to_string());
        }
        if let Some(i) = self.identity_file.as_deref().filter(|i| !i.is_empty()) {
            a.push("-i".into());
            a.push(expand_home(i));
            a.push("-o".into());
            a.push("IdentitiesOnly=yes".into());
        }
        if let Some(j) = self.proxy_jump.as_deref().filter(|j| !j.is_empty()) {
            a.push("-J".into());
            a.push(j.to_string());
        }
        a
    }

    /// `ssh <options> -- <host> <remote>`, with all stdio piped.
    fn command(&self, remote: &str) -> Command {
        let mut cmd = Command::new("ssh");
        cmd.args(self.options())
            .arg("--")
            .arg(self.host.trim())
            .arg(remote)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        cmd
    }

    /// `ssh` arguments (without `ssh` itself) that run `remote` with its stdin and stdout
    /// connected to the caller (a remote ACP agent over stdio, #118).
    pub fn stdio_args(&self, remote: &str) -> Vec<String> {
        let mut a = self.options();
        a.push("--".into());
        a.push(self.host.trim().to_string());
        a.push(remote.to_string());
        a
    }

    /// `ssh` arguments for an interactive login shell in `dir` on a forced TTY (`-tt`), for
    /// the user-opened terminal drawer (#107). It reuses the shared `ControlMaster` socket and
    /// stays in `BatchMode` (keys and agents only, never a password prompt).
    pub fn interactive_args(&self, dir: &str) -> Vec<String> {
        let mut a: Vec<String> = self
            .options()
            .into_iter()
            .map(|o| if o == "-T" { "-tt".to_string() } else { o })
            .collect();
        a.push("--".into());
        a.push(self.host.trim().to_string());
        a.push(format!(
            "cd {} 2>/dev/null || cd; exec \"${{SHELL:-/bin/sh}}\" -l",
            sh_quote(dir)
        ));
        a
    }

    /// `ssh -O <op>` on the control socket (`check`, `exit`).
    async fn control(&self, op: &str) -> bool {
        let mut cmd = Command::new("ssh");
        cmd.args(self.options())
            .args(["-O", op, "--", self.host.trim()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        matches!(
            tokio::time::timeout(Duration::from_secs(5), cmd.status()).await,
            Ok(Ok(s)) if s.success()
        )
    }

    /// Whether a multiplexed master connection is currently open.
    pub async fn is_connected(&self) -> bool {
        self.control("check").await
    }

    /// Closes the master connection (the next call reconnects).
    pub async fn disconnect(&self) {
        self.control("exit").await;
    }

    /// Runs `script` with `sh` on the host (`$1…` = `args`), optionally feeding `stdin`.
    async fn exec(
        &self,
        script: &str,
        args: &[&str],
        stdin: Option<&[u8]>,
        timeout: Duration,
    ) -> Result<std::process::Output, ToolError> {
        let mut cmd = self.command(&remote_sh(script, args));
        if stdin.is_some() {
            cmd.stdin(Stdio::piped());
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| ToolError::Failed(format!("ssh: {e} (is OpenSSH installed?)")))?;
        if let (Some(data), Some(mut pipe)) = (stdin, child.stdin.take()) {
            let data = data.to_vec();
            tokio::spawn(async move {
                let _ = pipe.write_all(&data).await;
                let _ = pipe.shutdown().await;
            });
        }
        let out = tokio::time::timeout(timeout, child.wait_with_output())
            .await
            .map_err(|_| {
                ToolError::Failed(format!(
                    "ssh {}: timed out after {}s",
                    self.name,
                    timeout.as_secs()
                ))
            })?
            .map_err(|e| ToolError::Failed(format!("ssh: {e}")))?;
        if out.status.code() == Some(255) {
            let diag = SshDiagnosis::from_stderr(&String::from_utf8_lossy(&out.stderr));
            return Err(ToolError::Failed(format!(
                "ssh {}: {}",
                self.name, diag.message
            )));
        }
        Ok(out)
    }

    /// Like [`Self::exec`], mapping the confinement prelude's `die` and other failures to errors.
    async fn exec_ok(
        &self,
        script: &str,
        args: &[&str],
        stdin: Option<&[u8]>,
    ) -> Result<Vec<u8>, ToolError> {
        let out = self.exec(script, args, stdin, OP_TIMEOUT).await?;
        if out.status.success() {
            return Ok(out.stdout);
        }
        Err(remote_failure(&out))
    }
}

fn remote_failure(out: &std::process::Output) -> ToolError {
    let err = String::from_utf8_lossy(&out.stderr);
    if out.status.code() == Some(DIE)
        && let Some(msg) = err.lines().rev().find_map(|l| l.strip_prefix("oort: "))
    {
        return if msg.contains("outside the workspace") || msg.contains("read-only") {
            ToolError::InvalidArguments(msg.to_string())
        } else {
            ToolError::Failed(msg.to_string())
        };
    }
    let msg = err.trim();
    ToolError::Failed(if msg.is_empty() {
        format!("remote command failed ({})", out.status)
    } else {
        msg.chars().take(2000).collect()
    })
}

/// Per-user directory of the `ControlPath` sockets (short: socket paths are limited).
fn control_dir() -> PathBuf {
    #[cfg(unix)]
    let uid = unsafe { libc::getuid() };
    #[cfg(not(unix))]
    let uid = 0;
    let dir = PathBuf::from("/tmp").join(format!("oort-ssh-{uid}"));
    if !dir.exists() {
        let _ = std::fs::create_dir_all(&dir);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        }
    }
    dir
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

fn expand_home(p: &str) -> String {
    match (p.strip_prefix("~/"), home()) {
        (Some(rest), Some(h)) => h.join(rest).display().to_string(),
        _ => p.to_string(),
    }
}

/// POSIX single-quoting.
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// `sh -c '<script>' oort '<arg>'…`, independent of the remote login shell.
fn remote_sh(script: &str, args: &[&str]) -> String {
    let mut out = format!("sh -c {} oort", sh_quote(script));
    for a in args {
        out.push(' ');
        out.push_str(&sh_quote(a));
    }
    out
}

// ----- remote scripts ------------------------------------------------------------------------

/// Defines `die`, `tilde` and `confine REL MODE` (sets `P`; MODE = `existing` | `write`), and
/// resolves the root (`$1`) to `R`, shifting it off.
const PRELUDE: &str = r#"
die() { printf 'oort: %s\n' "$*" >&2; exit 97; }
rp() { realpath -- "$1" 2>/dev/null || readlink -f -- "$1" 2>/dev/null; }
tilde() { case "$1" in "~") printf '%s' "$HOME";; "~/"*) printf '%s/%s' "$HOME" "${1#??}";; *) printf '%s' "$1";; esac; }
r0=$(tilde "$1"); shift
R=$(cd -- "$r0" 2>/dev/null && pwd -P) || die "workspace root $r0 does not exist on the remote host"
confine() {
  case "$1" in /*) die "$1 is outside the workspace";; esac
  case "/$1/" in */../*) die "$1 is outside the workspace";; esac
  P="$R/$1"
  c="$P"
  while [ ! -e "$c" ] && [ ! -L "$c" ]; do
    [ "$2" = existing ] && die "$1: No such file or directory"
    c=$(dirname -- "$c")
  done
  rc=$(rp "$c")
  [ -n "$rc" ] || die "$1: cannot resolve path"
  case "$rc" in "$R"|"$R"/*) ;; *) die "$1 is outside the workspace";; esac
  if [ "$2" = existing ]; then P="$rc"; elif [ -L "$P" ]; then die "$1 is a symlink"; fi
}
"#;

fn script(body: &str) -> String {
    format!("{PRELUDE}{body}")
}

const READ: &str = r#"
confine "$1" existing
[ -f "$P" ] || die "$1: not a regular file"
wc -c < "$P" | tr -d ' '
head -c "$2" -- "$P"
"#;

/// Prints `N` for a new file, or `E` followed by its (indexed) bytes.
const READ_FOR_WRITE: &str = r#"
confine "$1" write
if [ -e "$P" ]; then
  [ -f "$P" ] || die "$1: not a regular file"
  printf 'E\n'
  head -c "$2" -- "$P"
else
  printf 'N\n'
fi
"#;

/// Atomic write of stdin (temp file + `mv`), re-confined after creating parents.
const WRITE: &str = r#"
confine "$1" write
mkdir -p -- "$(dirname -- "$P")" || die "$1: cannot create parent directory"
confine "$1" write
t="$P.oort-tmp.$$"
cat > "$t" || { rm -f -- "$t"; die "$1: write failed"; }
[ -f "$P" ] && chmod "$(stat -c %a -- "$P" 2>/dev/null || stat -f %Lp -- "$P" 2>/dev/null)" "$t" 2>/dev/null
mv -f -- "$t" "$P" || { rm -f -- "$t"; die "$1: rename failed"; }
"#;

/// Lists files below `$1` (relative to it): `rg --files`, else `find`.
const FILES: &str = r#"
confine "$1" existing
[ -d "$P" ] || die "$1 is not a directory"
cd -- "$P" || die "$1: cannot enter directory"
if command -v rg >/dev/null 2>&1; then
  rg --files --hidden --no-messages --glob '!.git' | head -n "$2"
else
  find . -name .git -prune -o -type f -print 2>/dev/null | sed 's|^\./||' | head -n "$2"
fi
"#;

/// `$1` = search path, `$2` = `rg` or `grep`, remaining = tool arguments.
const GREP: &str = r#"
confine "$1" existing
cd -- "$R" || die "cannot enter workspace root"
shift
tool="$1"; shift
if [ "$tool" = rg ]; then
  command -v rg >/dev/null 2>&1 || { printf 'oort: rg-missing\n' >&2; exit 98; }
  exec rg "$@"
fi
exec grep "$@"
"#;

/// `$1` = cwd, `$2` = token, `$3` = command. Runs it in its own process group (`set -m`) and
/// records its pid so that a cancelled turn can kill the whole group.
const RUN: &str = r#"
confine "$1" existing
[ -d "$P" ] || die "cwd $1 is not a directory"
cd -- "$P" || die "cwd $1: cannot enter directory"
pf="${TMPDIR:-/tmp}/oort-cmd-$2.pid"
set -m
sh -c "$3" < /dev/null &
c=$!
printf '%s\n' "$c" > "$pf"
wait "$c"
s=$?
rm -f -- "$pf"
exit $s
"#;

const KILL: &str = r#"
pf="${TMPDIR:-/tmp}/oort-cmd-$1.pid"
[ -f "$pf" ] || exit 0
c=$(cat "$pf"); rm -f -- "$pf"
[ -n "$c" ] || exit 0
kill -s TERM -- "-$c" 2>/dev/null || kill -s TERM "$c" 2>/dev/null
sleep 1
kill -s KILL -- "-$c" 2>/dev/null || kill -s KILL "$c" 2>/dev/null
exit 0
"#;

const GIT: &str = r#"
r0=$(case "$1" in "~") printf '%s' "$HOME";; "~/"*) printf '%s/%s' "$HOME" "${1#??}";; *) printf '%s' "$1";; esac)
shift
cd -- "$r0" 2>/dev/null || { printf 'oort: workspace root missing\n' >&2; exit 97; }
GIT_OPTIONAL_LOCKS=0 exec git "$@"
"#;

/// Directory browser: `$HOME`, then a status line, the path, and `<is_git> <name>` lines.
const LIST_DIRS: &str = r#"
p="$1"
[ -n "$p" ] || p="~"
case "$p" in "~") p="$HOME";; "~/"*) p="$HOME/${p#??}";; esac
printf '%s\n' "$HOME"
if [ ! -e "$p" ]; then printf 'missing\n%s\n' "$p"; exit 0; fi
if [ ! -d "$p" ]; then printf 'file\n%s\n' "$p"; exit 0; fi
cd -- "$p" 2>/dev/null || { printf 'unreadable\n%s\n' "$p"; exit 0; }
printf 'ok\n'
pwd
for d in * .*; do
  case "$d" in .|..) continue;; esac
  [ -d "$d" ] || continue
  if [ -e "$d/.git" ]; then g=1; else g=0; fi
  printf '%s %s\n' "$g" "$d"
done
"#;

const PROBE: &str = r#"
printf 'oort-probe-ok\n'
printf 'os %s\n' "$(uname -sr 2>/dev/null)"
command -v git >/dev/null 2>&1 && printf 'tool git %s\n' "$(git --version 2>/dev/null | sed 's/^git version //')"
command -v rg >/dev/null 2>&1 && printf 'tool rg %s\n' "$(rg --version 2>/dev/null | head -n 1 | sed 's/^ripgrep //')"
command -v python3 >/dev/null 2>&1 && printf 'tool python3 %s\n' "$(python3 --version 2>&1 | sed 's/^Python //')"
if [ -n "$1" ]; then
  p="$1"
  case "$p" in "~") p="$HOME";; "~/"*) p="$HOME/${p#??}";; esac
  if [ -d "$p" ]; then printf 'path ok\n'; else printf 'path missing\n'; fi
fi
"#;

// ----- diagnostics ---------------------------------------------------------------------------

/// What went wrong with a connection, from `ssh`'s stderr.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SshDiagnosis {
    /// `host_key_mismatch`, `host_key_unknown`, `auth_failed`, `unreachable`, `other`.
    pub kind: &'static str,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub received_fingerprint: Option<String>,
}

impl SshDiagnosis {
    pub fn from_stderr(stderr: &str) -> Self {
        let has = |s: &str| stderr.contains(s);
        let first_line = stderr
            .lines()
            .map(str::trim)
            .rfind(|l| !l.is_empty() && !l.starts_with('@'))
            .unwrap_or("connection failed")
            .to_string();
        let fingerprint = stderr
            .split_whitespace()
            .find(|w| w.starts_with("SHA256:"))
            .map(|w| w.trim_end_matches('.').to_string());
        let (kind, message) = if has("REMOTE HOST IDENTIFICATION HAS CHANGED")
            || has("Host key for") && has("has changed")
        {
            (
                "host_key_mismatch",
                "the remote host key changed (StrictHostKeyChecking blocked the connection)"
                    .to_string(),
            )
        } else if has("Host key verification failed") || has("No ") && has("host key is known") {
            (
                "host_key_unknown",
                "the host key is not in known_hosts and strict checking is on".to_string(),
            )
        } else if has("Permission denied") || has("Too many authentication failures") {
            ("auth_failed", first_line)
        } else if has("Could not resolve hostname")
            || has("Connection refused")
            || has("timed out")
            || has("No route to host")
            || has("Network is unreachable")
            || has("Connection closed by")
        {
            ("unreachable", first_line)
        } else {
            ("other", first_line)
        };
        Self {
            kind,
            message,
            received_fingerprint: (kind == "host_key_mismatch")
                .then_some(fingerprint)
                .flatten(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct RemoteTool {
    pub name: String,
    pub version: String,
}

/// Result of `POST /api/ssh/hosts/{id}/test`.
#[derive(Debug, Clone, Serialize)]
pub struct ProbeReport {
    pub ok: bool,
    /// Full connect + probe (includes the handshake when no master was open).
    pub connect_ms: u64,
    /// Round trip of a trivial command over the multiplexed connection.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rtt_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub os: Option<String>,
    pub tools: Vec<RemoteTool>,
    /// Whether the host's default path exists (`None` without one).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_path_exists: Option<bool>,
    /// The `known_hosts` entry of the resolved host (`ED25519 SHA256:…`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub known_host_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<SshDiagnosis>,
    /// Fix-it command for the error (`ssh-keygen -R …`, `ssh-add …`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint_command: Option<String>,
    /// Hostname and port the alias resolves to (`ssh -G`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved: Option<String>,
}

/// `ssh -G`: the effective configuration of `target` (lowercased keys).
pub async fn effective_config(target: &SshTarget) -> HashMap<String, String> {
    let mut cmd = Command::new("ssh");
    cmd.arg("-G")
        .args(target.options())
        .arg("--")
        .arg(target.host.trim())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let Ok(Ok(out)) = tokio::time::timeout(Duration::from_secs(5), cmd.output()).await else {
        return HashMap::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.split_once(' '))
        .map(|(k, v)| (k.to_ascii_lowercase(), v.to_string()))
        .collect()
}

/// `known_hosts` lookup name for a host and port.
fn known_hosts_name(host: &str, port: &str) -> String {
    if port == "22" || port.is_empty() {
        host.to_string()
    } else {
        format!("[{host}]:{port}")
    }
}

/// The fingerprint `ssh-keygen -l -F` reports for `name` (`ED25519 SHA256:…`).
async fn known_host_key(name: &str) -> Option<String> {
    let mut cmd = Command::new("ssh-keygen");
    cmd.args(["-l", "-F", name])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(5), cmd.output())
        .await
        .ok()?
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    // Prefer ed25519, then whatever comes first.
    let mut best: Option<String> = None;
    for line in text.lines().filter(|l| !l.starts_with('#')) {
        let fp = line.split_whitespace().find(|w| w.starts_with("SHA256:"))?;
        let kind = line
            .rsplit_once('(')
            .map(|(_, k)| k.trim_end_matches(')').to_string())
            .or_else(|| {
                line.split_whitespace()
                    .find(|w| w.starts_with("ssh-") || w.starts_with("ecdsa"))
                    .map(str::to_string)
            })
            .unwrap_or_default();
        let entry = format!("{kind} {fp}").trim().to_string();
        if kind.eq_ignore_ascii_case("ED25519") {
            return Some(entry);
        }
        best.get_or_insert(entry);
    }
    best
}

/// Connects (opening the master), checks the remote shell and tools, and measures latency.
pub async fn probe(target: &SshTarget, default_path: Option<&str>) -> ProbeReport {
    let cfg = effective_config(target).await;
    let hostname = cfg
        .get("hostname")
        .cloned()
        .unwrap_or_else(|| target.host.clone());
    let port = cfg.get("port").cloned().unwrap_or_else(|| "22".into());
    let user = cfg.get("user").cloned();
    let resolved = Some(match &user {
        Some(u) => format!("{u}@{hostname}:{port}"),
        None => format!("{hostname}:{port}"),
    });
    let kh_name = known_hosts_name(&hostname, &port);
    let known = known_host_key(&kh_name).await;
    let mut report = ProbeReport {
        ok: false,
        connect_ms: 0,
        rtt_ms: None,
        os: None,
        tools: Vec::new(),
        default_path_exists: None,
        known_host_key: known,
        error: None,
        hint_command: None,
        resolved,
    };
    if let Err(e) = target.validate() {
        report.error = Some(SshDiagnosis {
            kind: "other",
            message: e,
            received_fingerprint: None,
        });
        return report;
    }
    let started = Instant::now();
    let mut cmd = target.command(&remote_sh(PROBE, &[default_path.unwrap_or("")]));
    let out = match tokio::time::timeout(Duration::from_secs(25), cmd.output()).await {
        Ok(Ok(o)) => o,
        Ok(Err(e)) => {
            report.error = Some(SshDiagnosis {
                kind: "other",
                message: format!("could not run ssh: {e}"),
                received_fingerprint: None,
            });
            return report;
        }
        Err(_) => {
            report.error = Some(SshDiagnosis {
                kind: "unreachable",
                message: "connection timed out after 25s".into(),
                received_fingerprint: None,
            });
            return report;
        }
    };
    report.connect_ms = started.elapsed().as_millis() as u64;
    let stdout = String::from_utf8_lossy(&out.stdout);
    if !stdout.starts_with("oort-probe-ok") {
        let diag = SshDiagnosis::from_stderr(&String::from_utf8_lossy(&out.stderr));
        report.hint_command = match diag.kind {
            "host_key_mismatch" => Some(format!("ssh-keygen -R {}", sh_quote_min(&kh_name))),
            "host_key_unknown" => Some(format!("ssh {}", target.host.trim())),
            "auth_failed" => Some(match target.identity_file.as_deref() {
                Some(f) if !f.is_empty() => format!("ssh-add {f} && ssh-add -l"),
                _ => "ssh-add && ssh-add -l".into(),
            }),
            _ => None,
        };
        report.error = Some(diag);
        return report;
    }
    report.ok = true;
    for line in stdout.lines() {
        if let Some(os) = line.strip_prefix("os ") {
            report.os = Some(os.trim().to_string()).filter(|s| !s.is_empty());
        } else if let Some(rest) = line.strip_prefix("tool ") {
            let (name, version) = rest.split_once(' ').unwrap_or((rest, ""));
            report.tools.push(RemoteTool {
                name: name.to_string(),
                version: version.trim().to_string(),
            });
        } else if let Some(p) = line.strip_prefix("path ") {
            report.default_path_exists = Some(p.trim() == "ok");
        }
    }
    let t = Instant::now();
    if target
        .exec("true", &[], None, Duration::from_secs(10))
        .await
        .is_ok()
    {
        report.rtt_ms = Some(t.elapsed().as_millis() as u64);
    }
    report
}

/// Quotes only when needed (for copy-paste hints).
fn sh_quote_min(s: &str) -> String {
    if s.chars()
        .all(|c| c.is_ascii_alphanumeric() || "-_.:@/".contains(c))
    {
        s.to_string()
    } else {
        sh_quote(s)
    }
}

// ----- ~/.ssh/config import ------------------------------------------------------------------

/// One non-wildcard `Host` entry of `~/.ssh/config`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ConfigHost {
    pub alias: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hostname: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proxy_jump: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub identity_file: Option<String>,
}

/// Parses `Host` blocks (wildcard and negated patterns are skipped; `Match` ends a block).
pub fn parse_ssh_config(text: &str) -> Vec<ConfigHost> {
    let mut out: Vec<ConfigHost> = Vec::new();
    let mut current: Vec<usize> = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = match line.split_once(|c: char| c.is_whitespace() || c == '=') {
            Some((k, v)) => (
                k.to_ascii_lowercase(),
                v.trim().trim_start_matches('=').trim(),
            ),
            None => continue,
        };
        let value = value.trim_matches('"');
        match key.as_str() {
            "host" => {
                current.clear();
                for alias in value.split_whitespace() {
                    if alias.contains(['*', '?', '!']) {
                        continue;
                    }
                    if out.iter().any(|h| h.alias == alias) {
                        continue;
                    }
                    out.push(ConfigHost {
                        alias: alias.to_string(),
                        ..Default::default()
                    });
                    current.push(out.len() - 1);
                }
            }
            "match" => current.clear(),
            _ => {
                for &i in &current {
                    let h = &mut out[i];
                    match key.as_str() {
                        "hostname" => {
                            h.hostname.get_or_insert_with(|| value.to_string());
                        }
                        "user" => {
                            h.user.get_or_insert_with(|| value.to_string());
                        }
                        "port" => {
                            if h.port.is_none() {
                                h.port = value.parse().ok();
                            }
                        }
                        "proxyjump" => {
                            h.proxy_jump.get_or_insert_with(|| value.to_string());
                        }
                        "identityfile" => {
                            h.identity_file.get_or_insert_with(|| value.to_string());
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    out
}

/// Hosts of the current user's `~/.ssh/config` (empty when there is none).
pub fn config_hosts() -> Vec<ConfigHost> {
    let Some(path) = home().map(|h| h.join(".ssh/config")) else {
        return Vec::new();
    };
    std::fs::read_to_string(path)
        .map(|t| parse_ssh_config(&t))
        .unwrap_or_default()
}

// ----- remote directory browser --------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct RemoteDirEntry {
    pub name: String,
    pub path: String,
    pub is_git_repo: bool,
    pub is_hidden: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct RemoteDirListing {
    pub current_path: String,
    pub parent_path: Option<String>,
    pub home_dir: Option<String>,
    pub exists: bool,
    pub is_dir: bool,
    pub readable: bool,
    pub truncated: bool,
    pub entries: Vec<RemoteDirEntry>,
}

fn remote_parent(p: &str) -> Option<String> {
    let t = p.trim_end_matches('/');
    if t.is_empty() {
        return None;
    }
    match t.rsplit_once('/') {
        Some(("", _)) => Some("/".into()),
        Some((parent, _)) => Some(parent.to_string()),
        None => None,
    }
}

fn remote_join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

/// Lists the sub-directories of `path` on the host (`~` / empty = home).
pub async fn list_dirs(
    target: &SshTarget,
    path: &str,
    include_hidden: bool,
    prefix: &str,
    max_entries: usize,
) -> Result<RemoteDirListing, ToolError> {
    target.validate().map_err(ToolError::InvalidArguments)?;
    let out = target.exec_ok(LIST_DIRS, &[path.trim()], None).await?;
    let text = String::from_utf8_lossy(&out);
    let mut lines = text.lines();
    let home_dir = lines.next().map(str::to_string).filter(|s| !s.is_empty());
    let status = lines.next().unwrap_or("missing");
    let current = lines.next().unwrap_or(path).to_string();
    let prefix = prefix.to_lowercase();
    let mut names: Vec<(String, bool)> = if status == "ok" {
        lines
            .filter_map(|l| l.split_once(' '))
            .map(|(g, name)| (name.to_string(), g == "1"))
            .filter(|(n, _)| include_hidden || !n.starts_with('.'))
            .filter(|(n, _)| n.to_lowercase().starts_with(&prefix))
            .collect()
    } else {
        Vec::new()
    };
    names.sort_by_key(|(n, _)| n.to_lowercase());
    let truncated = names.len() > max_entries;
    names.truncate(max_entries);
    Ok(RemoteDirListing {
        parent_path: remote_parent(&current),
        home_dir,
        exists: status != "missing",
        is_dir: status == "ok" || status == "unreadable",
        readable: status == "ok",
        truncated,
        entries: names
            .into_iter()
            .map(|(name, git)| RemoteDirEntry {
                path: remote_join(&current, &name),
                is_hidden: name.starts_with('.'),
                is_git_repo: git,
                name,
            })
            .collect(),
        current_path: current,
    })
}

// ----- the workspace backend -----------------------------------------------------------------

/// A workspace root on a remote host, confined to `root`.
#[derive(Debug, Clone)]
pub struct SshWorkspaceBackend {
    target: Arc<SshTarget>,
    root: String,
    read_only: bool,
}

impl SshWorkspaceBackend {
    pub fn new(target: Arc<SshTarget>, root: impl Into<String>, read_only: bool) -> Self {
        Self {
            target,
            root: root.into(),
            read_only,
        }
    }

    pub fn target(&self) -> &SshTarget {
        &self.target
    }

    /// The configured remote root path.
    pub fn root(&self) -> &str {
        &self.root
    }

    fn ensure_writable(&self) -> Result<(), ToolError> {
        if self.read_only {
            return Err(ToolError::InvalidArguments(format!(
                "workspace root `{}` is read-only; writes are not permitted",
                self.root_display()
            )));
        }
        Ok(())
    }

    fn check_rel(rel: &str) -> Result<String, ToolError> {
        let rel = rel.trim();
        let rel = rel.strip_prefix("./").unwrap_or(rel);
        let rel = if rel.is_empty() { "." } else { rel };
        if rel.contains('\0') || rel.contains('\n') {
            return Err(ToolError::InvalidArguments(format!("{rel}: invalid path")));
        }
        if rel.starts_with('/') || rel.split('/').any(|c| c == "..") {
            return Err(ToolError::InvalidArguments(format!(
                "{rel} is outside the workspace"
            )));
        }
        Ok(rel.to_string())
    }

    fn display_path(&self, rel: &str) -> PathBuf {
        PathBuf::from(format!("{}/{rel}", self.root.trim_end_matches('/')))
    }

    async fn script(
        &self,
        body: &str,
        args: &[&str],
        stdin: Option<&[u8]>,
    ) -> Result<Vec<u8>, ToolError> {
        let mut all = vec![self.root.as_str()];
        all.extend_from_slice(args);
        self.target.exec_ok(&script(body), &all, stdin).await
    }

    /// Size and first [`MAX_FILE_INDEX_BYTES`] of an existing regular file.
    async fn fetch(&self, rel: &str) -> Result<(u64, Vec<u8>), ToolError> {
        let max = MAX_FILE_INDEX_BYTES.to_string();
        let raw = self.script(READ, &[rel, &max], None).await?;
        let nl = raw
            .iter()
            .position(|b| *b == b'\n')
            .ok_or_else(|| ToolError::Failed(format!("{rel}: unexpected remote output")))?;
        let size = String::from_utf8_lossy(&raw[..nl])
            .trim()
            .parse::<u64>()
            .unwrap_or(0);
        Ok((size, raw[nl + 1..].to_vec()))
    }

    /// Existing bytes of a file about to be written (`None` when it does not exist).
    async fn fetch_for_write(&self, rel: &str) -> Result<Option<Vec<u8>>, ToolError> {
        let max = MAX_FILE_INDEX_BYTES.to_string();
        let raw = self.script(READ_FOR_WRITE, &[rel, &max], None).await?;
        match raw.split_first() {
            Some((b'N', _)) => Ok(None),
            Some((b'E', rest)) => Ok(Some(rest.strip_prefix(b"\n").unwrap_or(rest).to_vec())),
            _ => Err(ToolError::Failed(format!(
                "{rel}: unexpected remote output"
            ))),
        }
    }

    async fn upload(&self, rel: &str, content: &str) -> Result<(), ToolError> {
        self.ensure_writable()?;
        self.script(WRITE, &[rel], Some(content.as_bytes()))
            .await
            .map(|_| ())
    }

    /// Files below `start` (relative to the root), sorted.
    pub async fn list_files(&self, start: &str, limit: usize) -> Result<Vec<String>, ToolError> {
        let start = Self::check_rel(start)?;
        let raw = self
            .script(FILES, &[&start, &limit.to_string()], None)
            .await?;
        let base = if start == "." {
            String::new()
        } else {
            format!("{}/", start.trim_end_matches('/'))
        };
        let mut files: Vec<String> = String::from_utf8_lossy(&raw)
            .lines()
            .filter(|l| !l.is_empty())
            .map(|l| format!("{base}{}", l.strip_prefix("./").unwrap_or(l)))
            .collect();
        files.sort();
        Ok(files)
    }

    /// Reads up to `max` bytes of a file for `@` mentions (`None` when unreadable).
    pub async fn read_bytes(&self, rel: &str) -> Result<(u64, Vec<u8>), ToolError> {
        let rel = Self::check_rel(rel)?;
        self.fetch(&rel).await
    }

    /// `git <args>` in the root (`None` when ssh or the root fails).
    pub async fn git(&self, args: &[&str]) -> Option<std::process::Output> {
        let mut all = vec![self.root.as_str()];
        all.extend_from_slice(args);
        self.target
            .exec(GIT, &all, None, Duration::from_secs(20))
            .await
            .ok()
    }
}

/// One `rg --json` line as `name:line: text` (matches) or `name-line- text` (context).
fn rg_json_line(line: &str, prefix: Option<&str>) -> Option<(bool, String)> {
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    let kind = v.get("type")?.as_str()?;
    let is_match = match kind {
        "match" => true,
        "context" => false,
        _ => return None,
    };
    let data = v.get("data")?;
    let path = data.get("path")?.get("text")?.as_str()?;
    let path = path.strip_prefix("./").unwrap_or(path);
    let line_no = data.get("line_number")?.as_u64()?;
    let text = data
        .get("lines")
        .and_then(|l| l.get("text"))
        .and_then(|t| t.as_str())
        .unwrap_or("")
        .trim_end_matches(['\n', '\r']);
    let name = match prefix.filter(|p| !p.is_empty()) {
        Some(p) => format!("{p}/{path}"),
        None => path.to_string(),
    };
    let sep = if is_match { ':' } else { '-' };
    Some((is_match, format!("{name}{sep}{line_no}{sep} {text}\n")))
}

/// One `grep -rnH` line (`path:12:text` / `path-12-text`) in the same format.
fn grep_line(line: &str, prefix: Option<&str>) -> Option<(bool, String)> {
    if line == "--" {
        return None;
    }
    let line = line.strip_prefix("./").unwrap_or(line);
    // Find `<sep><digits><sep>` after the path.
    let bytes = line.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if b != b':' && b != b'-' {
            continue;
        }
        let rest = &line[i + 1..];
        let digits = rest.chars().take_while(char::is_ascii_digit).count();
        if digits == 0 || rest.as_bytes().get(digits) != Some(&b) {
            continue;
        }
        let path = &line[..i];
        let num = &rest[..digits];
        let text = &rest[digits + 1..];
        let name = match prefix.filter(|p| !p.is_empty()) {
            Some(p) => format!("{p}/{path}"),
            None => path.to_string(),
        };
        let sep = b as char;
        return Some((b == b':', format!("{name}{sep}{num}{sep} {text}\n")));
    }
    None
}

#[async_trait]
impl WorkspaceBackend for SshWorkspaceBackend {
    fn root_display(&self) -> String {
        format!("ssh://{}{}", self.target.name, self.root)
    }

    fn local_path(&self) -> Option<&std::path::Path> {
        None
    }

    fn is_remote(&self) -> bool {
        true
    }

    fn remote_host(&self) -> Option<String> {
        Some(self.target.name.clone())
    }

    fn read_only(&self) -> bool {
        self.read_only
    }

    async fn read_file(
        &self,
        rel: &str,
        offset: usize,
        limit: usize,
        max_bytes: usize,
    ) -> Result<String, ToolError> {
        let rel = Self::check_rel(rel)?;
        let (size, buf) = self.fetch(&rel).await?;
        format_read(&rel, &buf, size, offset, limit, max_bytes)
    }

    async fn search_in_file(
        &self,
        rel: &str,
        pattern: &str,
        context_lines: usize,
        max_matches: usize,
    ) -> Result<String, ToolError> {
        regex::Regex::new(pattern)
            .map_err(|e| ToolError::InvalidArguments(format!("invalid regex `{pattern}`: {e}")))?;
        let rel = Self::check_rel(rel)?;
        let (_, buf) = self.fetch(&rel).await?;
        format_search_in_file(&rel, &buf, pattern, context_lines, max_matches)
    }

    async fn plan_write(
        &self,
        rel: &str,
        content: Option<&str>,
        old_string: Option<&str>,
        new_string: Option<&str>,
        replace_all: bool,
    ) -> Result<PlannedFileChange, ToolError> {
        self.ensure_writable()?;
        let rel = Self::check_rel(rel)?;
        let existing = self.fetch_for_write(&rel).await?;
        let created = existing.is_none();
        let old = match existing {
            Some(b) if b.iter().take(8192).any(|x| *x == 0) => {
                return Err(ToolError::Failed(format!("{rel} is a binary file")));
            }
            Some(b) => String::from_utf8_lossy(&b).into_owned(),
            None => String::new(),
        };
        let new = compute_write(&rel, &old, content, old_string, new_string, replace_all)?;
        Ok(PlannedFileChange {
            path: self.display_path(&rel),
            display_path: rel,
            created,
            old,
            new,
        })
    }

    async fn write_file(
        &self,
        rel: &str,
        content: Option<&str>,
        old_string: Option<&str>,
        new_string: Option<&str>,
        replace_all: bool,
    ) -> Result<String, ToolError> {
        let plan = self
            .plan_write(rel, content, old_string, new_string, replace_all)
            .await?;
        self.upload(&plan.display_path, &plan.new).await?;
        Ok(summary("Wrote", &plan.display_path, &plan.old, &plan.new))
    }

    async fn plan_edit(
        &self,
        rel: &str,
        old_text: &str,
        new_text: &str,
        replace_all: bool,
    ) -> Result<PlannedFileChange, ToolError> {
        self.ensure_writable()?;
        let rel = Self::check_rel(rel)?;
        let bytes = self
            .fetch_for_write(&rel)
            .await?
            .ok_or_else(|| ToolError::Failed(format!("{rel}: No such file or directory")))?;
        let (old, new) = compute_edit(&rel, bytes, old_text, new_text, replace_all)?;
        Ok(PlannedFileChange {
            path: self.display_path(&rel),
            display_path: rel,
            created: false,
            old,
            new,
        })
    }

    async fn edit_file(
        &self,
        rel: &str,
        old_text: &str,
        new_text: &str,
        replace_all: bool,
    ) -> Result<String, ToolError> {
        let plan = self.plan_edit(rel, old_text, new_text, replace_all).await?;
        self.upload(&plan.display_path, &plan.new).await?;
        Ok(summary("Edited", &plan.display_path, &plan.old, &plan.new))
    }

    async fn glob(
        &self,
        pattern: &str,
        path: Option<&str>,
        prefix: Option<&str>,
        cancel: CancellationToken,
    ) -> Result<Vec<String>, ToolError> {
        let matcher = glob_matcher(pattern)?;
        let start = Self::check_rel(path.unwrap_or("."))?;
        let files = tokio::select! {
            f = self.list_files(&start, MAX_LISTED_FILES) => f?,
            _ = cancel.cancelled() => return Err(ToolError::Cancelled),
        };
        let base = if start == "." {
            String::new()
        } else {
            format!("{}/", start.trim_end_matches('/'))
        };
        let prefix = prefix.filter(|p| !p.is_empty());
        Ok(files
            .into_iter()
            .filter(|f| {
                f.strip_prefix(&base)
                    .is_some_and(|r| matcher.is_match(std::path::Path::new(r)))
            })
            .map(|f| match prefix {
                Some(p) => format!("{p}/{f}"),
                None => f,
            })
            .collect())
    }

    async fn grep(
        &self,
        req: GrepRequest,
        prefix: Option<&str>,
        cancel: CancellationToken,
    ) -> Result<GrepResult, ToolError> {
        if !req.literal {
            regex::Regex::new(&req.pattern).map_err(|e| {
                ToolError::InvalidArguments(format!("invalid regex `{}`: {e}", req.pattern))
            })?;
        }
        let start = Self::check_rel(req.path.as_deref().unwrap_or("."))?;
        let ctx = req.context_lines.to_string();
        let mut rg: Vec<&str> = vec![
            "--json",
            "--hidden",
            "--no-messages",
            "--glob",
            "!.git",
            "-C",
            &ctx,
        ];
        rg.push(if req.case_sensitive { "-s" } else { "-i" });
        if req.literal {
            rg.push("-F");
        }
        if let Some(inc) = req.include.as_deref() {
            rg.push("--glob");
            rg.push(inc);
        }
        rg.extend(["-e", &req.pattern, "--", &start]);
        let mut grep: Vec<&str> = vec!["-rnHI", "--exclude-dir=.git", "-C", &ctx];
        if !req.case_sensitive {
            grep.push("-i");
        }
        grep.push(if req.literal { "-F" } else { "-E" });
        let include_arg;
        if let Some(inc) = req.include.as_deref().filter(|i| !i.contains('/')) {
            include_arg = format!("--include={inc}");
            grep.push(&include_arg);
        }
        grep.extend(["-e", &req.pattern, "--", &start]);

        let mut result = self
            .stream_grep("rg", &rg, rg_json_line, &req, prefix, &cancel)
            .await;
        if let Err(ToolError::Failed(m)) = &result
            && m == "rg-missing"
        {
            result = self
                .stream_grep("grep", &grep, grep_line, &req, prefix, &cancel)
                .await;
        }
        result
    }

    async fn run_command(
        &self,
        command: &str,
        cwd_rel: Option<&str>,
        timeout: Duration,
        max_output_bytes: usize,
        _sandbox: Option<&PreparedSandbox>,
        ctx: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let cwd = Self::check_rel(cwd_rel.unwrap_or("."))?;
        let token = uuid::Uuid::now_v7().simple().to_string();
        let remote = remote_sh(&script(RUN), &[&self.root, &cwd, &token, command]);
        let mut child = self
            .target
            .command(&remote)
            .spawn()
            .map_err(|e| ToolError::Failed(format!("ssh: {e} (is OpenSSH installed?)")))?;
        let out = child.stdout.take().expect("piped");
        let err = child.stderr.take().expect("piped");
        let (read_out, read_err) = spawn_readers(out, err, max_output_bytes, &ctx);
        let kill_remote = || async {
            let _ = self
                .target
                .exec(KILL, &[&token], None, Duration::from_secs(15))
                .await;
        };
        let (status, timed_out) = tokio::select! {
            s = child.wait() => (s.ok(), false),
            _ = tokio::time::sleep(timeout) => {
                kill_remote().await;
                let _ = child.kill().await;
                (None, true)
            }
            _ = ctx.cancel.cancelled() => {
                kill_remote().await;
                let _ = child.kill().await;
                let _ = child.wait().await;
                return Err(ToolError::Cancelled);
            }
        };
        let stdout = grab(read_out).await;
        let stderr = grab(read_err).await;
        let exit_code = status.and_then(|s| s.code());
        if exit_code == Some(255) {
            let diag = SshDiagnosis::from_stderr(&stderr);
            return Err(ToolError::Failed(format!(
                "ssh {}: {}",
                self.target.name, diag.message
            )));
        }
        if exit_code == Some(DIE)
            && let Some(msg) = stderr.lines().rev().find_map(|l| l.strip_prefix("oort: "))
        {
            return Err(ToolError::InvalidArguments(msg.to_string()));
        }
        Ok(command_output(
            Some(format!("remote: ssh {} ({})", self.target.name, self.root)),
            exit_code,
            timed_out,
            timeout,
            stdout,
            stderr,
            None,
        ))
    }
}

/// Turns one output line (and the search prefix) into `(is_match, rendered line)`.
type GrepLineParser = fn(&str, Option<&str>) -> Option<(bool, String)>;

impl SshWorkspaceBackend {
    /// Streams `rg --json` / `grep` output and stops (dropping ssh) at `max_matches`.
    async fn stream_grep(
        &self,
        tool: &str,
        args: &[&str],
        parse: GrepLineParser,
        req: &GrepRequest,
        prefix: Option<&str>,
        cancel: &CancellationToken,
    ) -> Result<GrepResult, ToolError> {
        let start = Self::check_rel(req.path.as_deref().unwrap_or("."))?;
        let mut all: Vec<&str> = vec![self.root.as_str(), &start, tool];
        all.extend_from_slice(args);
        let mut child = self
            .target
            .command(&remote_sh(&script(GREP), &all))
            .spawn()
            .map_err(|e| ToolError::Failed(format!("ssh: {e}")))?;
        let stdout = child.stdout.take().expect("piped");
        let mut stderr = child.stderr.take().expect("piped");
        let err_task = tokio::spawn(async move {
            let mut s = String::new();
            let _ = tokio::io::AsyncReadExt::read_to_string(&mut stderr, &mut s).await;
            s
        });
        let mut lines = BufReader::new(stdout).lines();
        let mut res = GrepResult::default();
        let mut last_ctx_gap = false;
        let read = async {
            while let Some(line) = lines.next_line().await.transpose() {
                let Ok(line) = line else { break };
                if tool == "grep" && line == "--" {
                    last_ctx_gap = true;
                    continue;
                }
                let Some((is_match, text)) = parse(&line, prefix) else {
                    continue;
                };
                if is_match {
                    if res.matches >= req.max_matches {
                        res.more = true;
                        break;
                    }
                    res.matches += 1;
                }
                if last_ctx_gap && req.context_lines > 0 && !res.output.is_empty() {
                    res.output.push_str("--\n");
                }
                last_ctx_gap = false;
                if res.output.len() + text.len() > MAX_RAW_OUTPUT_BYTES {
                    res.more = true;
                    break;
                }
                res.output.push_str(&text);
            }
        };
        let timed_out = tokio::select! {
            _ = read => false,
            _ = cancel.cancelled() => {
                let _ = child.kill().await;
                return Err(ToolError::Cancelled);
            }
            _ = tokio::time::sleep(Duration::from_secs(120)) => true,
        };
        if timed_out {
            res.more = true;
        }
        if res.more {
            let _ = child.kill().await;
            return Ok(res);
        }
        let status = child.wait().await.ok();
        let code = status.and_then(|s| s.code());
        let err = err_task.await.unwrap_or_default();
        match code {
            Some(0) | Some(1) => Ok(res),
            Some(98) => Err(ToolError::Failed("rg-missing".into())),
            Some(255) => Err(ToolError::Failed(format!(
                "ssh {}: {}",
                self.target.name,
                SshDiagnosis::from_stderr(&err).message
            ))),
            Some(DIE) => Err(ToolError::InvalidArguments(
                err.lines()
                    .rev()
                    .find_map(|l| l.strip_prefix("oort: "))
                    .unwrap_or("remote search failed")
                    .to_string(),
            )),
            // rg/grep exit 2 = partial errors (unreadable files): keep what was found.
            _ if !res.output.is_empty() => Ok(res),
            _ => {
                let msg: String = err.trim().chars().take(2000).collect();
                Err(ToolError::Failed(if msg.is_empty() {
                    "remote search failed".into()
                } else {
                    msg
                }))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting_survives_single_quotes() {
        assert_eq!(sh_quote("a'b"), r"'a'\''b'");
        assert_eq!(
            remote_sh("echo \"$1\"", &["it's"]),
            r#"sh -c 'echo "$1"' oort 'it'\''s'"#
        );
    }

    #[test]
    fn target_validation_rejects_option_injection() {
        let mut t = SshTarget {
            id: "1".into(),
            name: "x".into(),
            host: "-oProxyCommand=evil".into(),
            port: None,
            username: None,
            identity_file: None,
            proxy_jump: None,
            strict_host_key: StrictHostKey::Yes,
        };
        assert!(t.validate().is_err());
        t.host = "gpu box".into();
        assert!(t.validate().is_err());
        t.host = "gpu-box".into();
        assert!(t.validate().is_ok());
        t.username = Some("-l".into());
        assert!(t.validate().is_err());
    }

    #[test]
    fn interactive_args_force_a_tty_and_cd_into_the_root() {
        let t = SshTarget {
            id: "1".into(),
            name: "gpu".into(),
            host: "gpu-box".into(),
            port: Some(2222),
            username: None,
            identity_file: None,
            proxy_jump: None,
            strict_host_key: StrictHostKey::Yes,
        };
        let a = t.interactive_args("/srv/it's");
        assert!(a.contains(&"-tt".to_string()) && !a.contains(&"-T".to_string()));
        assert!(a.iter().any(|x| x == "ControlMaster=auto"));
        let n = a.len();
        assert_eq!(a[n - 3], "--");
        assert_eq!(a[n - 2], "gpu-box");
        assert!(a[n - 1].starts_with(r"cd '/srv/it'\''s'"), "{}", a[n - 1]);
    }

    #[test]
    fn relative_paths_are_confined_textually() {
        assert!(SshWorkspaceBackend::check_rel("../etc/passwd").is_err());
        assert!(SshWorkspaceBackend::check_rel("a/../../b").is_err());
        assert!(SshWorkspaceBackend::check_rel("/etc/passwd").is_err());
        assert_eq!(
            SshWorkspaceBackend::check_rel("./src/a.rs").unwrap(),
            "src/a.rs"
        );
        assert_eq!(SshWorkspaceBackend::check_rel("").unwrap(), ".");
    }

    #[test]
    fn diagnoses_common_ssh_failures() {
        let mismatch = "@@@@@@@\n@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @\n\
            The fingerprint for the ED25519 key sent by the remote host is\n\
            SHA256:4aM8cV1nZ7qW2eR9tY5uI0oP3sD6fG8h.\nHost key verification failed.\n";
        let d = SshDiagnosis::from_stderr(mismatch);
        assert_eq!(d.kind, "host_key_mismatch");
        assert_eq!(
            d.received_fingerprint.as_deref(),
            Some("SHA256:4aM8cV1nZ7qW2eR9tY5uI0oP3sD6fG8h")
        );
        assert_eq!(
            SshDiagnosis::from_stderr("ci@x: Permission denied (publickey).\n").kind,
            "auth_failed"
        );
        assert_eq!(
            SshDiagnosis::from_stderr(
                "ssh: Could not resolve hostname nope: Name or service not known\n"
            )
            .kind,
            "unreachable"
        );
        assert_eq!(
            SshDiagnosis::from_stderr(
                "No ED25519 host key is known for nas.lan and you have requested strict checking.\nHost key verification failed.\n"
            )
            .kind,
            "host_key_unknown"
        );
    }

    #[test]
    fn parses_ssh_config_hosts() {
        let cfg = "Host *\n  ServerAliveInterval 30\n\nHost gpu-box gpu\n  HostName 10.24.8.14\n  User ubuntu\n  Port 2222\n  ProxyJump bastion.corp\n  IdentityFile ~/.ssh/id_gpu\n\nHost *.internal !bad\nMatch host foo\n  User nobody\nHost=nas\n  Hostname=nas.lan\n";
        let hosts = parse_ssh_config(cfg);
        let names: Vec<&str> = hosts.iter().map(|h| h.alias.as_str()).collect();
        assert_eq!(names, ["gpu-box", "gpu", "nas"]);
        assert_eq!(hosts[0].hostname.as_deref(), Some("10.24.8.14"));
        assert_eq!(hosts[0].port, Some(2222));
        assert_eq!(hosts[0].proxy_jump.as_deref(), Some("bastion.corp"));
        assert_eq!(hosts[1].user.as_deref(), Some("ubuntu"));
        assert_eq!(hosts[2].hostname.as_deref(), Some("nas.lan"));
    }

    #[test]
    fn converts_search_output() {
        let m = r#"{"type":"match","data":{"path":{"text":"./src/a.rs"},"lines":{"text":"fn main() {\n"},"line_number":3}}"#;
        assert_eq!(
            rg_json_line(m, Some("gpu")),
            Some((true, "gpu/src/a.rs:3: fn main() {\n".into()))
        );
        let c = r#"{"type":"context","data":{"path":{"text":"b.rs"},"lines":{"text":"x\n"},"line_number":2}}"#;
        assert_eq!(rg_json_line(c, None), Some((false, "b.rs-2- x\n".into())));
        assert_eq!(
            grep_line("./src/my-file.rs:12:let a = 1;", None),
            Some((true, "src/my-file.rs:12: let a = 1;\n".into()))
        );
        assert_eq!(
            grep_line("src/x.rs-11-ctx", None),
            Some((false, "src/x.rs-11- ctx\n".into()))
        );
    }

    #[test]
    fn remote_paths() {
        assert_eq!(remote_parent("/srv/train"), Some("/srv".into()));
        assert_eq!(remote_parent("/srv"), Some("/".into()));
        assert_eq!(remote_parent("/"), None);
        assert_eq!(remote_join("/", "srv"), "/srv");
    }

    /// Runs a remote script through a local `sh`, as the remote login shell would.
    fn run_local(body: &str, args: &[&str], stdin: Option<&str>) -> std::process::Output {
        use std::io::Write;
        let mut child = std::process::Command::new("sh")
            .arg("-c")
            .arg(remote_sh(body, args))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut pipe = child.stdin.take().unwrap();
        if let Some(s) = stdin {
            pipe.write_all(s.as_bytes()).unwrap();
        }
        drop(pipe);
        child.wait_with_output().unwrap()
    }

    fn die_msg(out: &std::process::Output) -> String {
        assert_eq!(out.status.code(), Some(DIE), "{out:?}");
        String::from_utf8_lossy(&out.stderr).trim().to_string()
    }

    #[cfg(unix)]
    #[test]
    fn remote_scripts_confine_and_roundtrip_locally() {
        let dir = std::env::temp_dir().join(format!("oort-ssh-sh-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub/.git")).unwrap();
        std::fs::write(dir.join("sub/a.txt"), "hello\nit's\n").unwrap();
        std::os::unix::fs::symlink("/etc", dir.join("escape")).unwrap();
        let root = dir.display().to_string();
        let max = MAX_FILE_INDEX_BYTES.to_string();

        let out = run_local(&script(READ), &[&root, "sub/a.txt", &max], None);
        assert!(out.status.success(), "{out:?}");
        assert_eq!(String::from_utf8_lossy(&out.stdout), "11\nhello\nit's\n");

        for bad in ["escape/passwd", "escape", "../x"] {
            let out = run_local(&script(READ), &[&root, bad, &max], None);
            assert!(die_msg(&out).contains("outside the workspace"), "{bad}");
        }
        let out = run_local(&script(READ), &[&root, "missing.txt", &max], None);
        assert!(die_msg(&out).contains("No such file"));

        // Writes create parents atomically; writes through a symlinked dir are refused.
        let out = run_local(&script(WRITE), &[&root, "new/deep/b.txt"], Some("x'y\n"));
        assert!(out.status.success(), "{out:?}");
        assert_eq!(
            std::fs::read_to_string(dir.join("new/deep/b.txt")).unwrap(),
            "x'y\n"
        );
        let out = run_local(&script(WRITE), &[&root, "escape/oort-x"], Some("x"));
        assert!(die_msg(&out).contains("outside the workspace"));
        let out = run_local(&script(WRITE), &[&root, "escape"], Some("x"));
        assert!(die_msg(&out).contains("outside the workspace"));

        let out = run_local(&script(READ_FOR_WRITE), &[&root, "nope.txt", &max], None);
        assert_eq!(String::from_utf8_lossy(&out.stdout), "N\n");
        let out = run_local(&script(READ_FOR_WRITE), &[&root, "sub/a.txt", &max], None);
        assert_eq!(String::from_utf8_lossy(&out.stdout), "E\nhello\nit's\n");

        let out = run_local(&script(FILES), &[&root, ".", "100"], None);
        assert!(out.status.success(), "{out:?}");
        let mut files: Vec<String> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(|l| l.strip_prefix("./").unwrap_or(l).to_string())
            .collect();
        files.sort();
        assert_eq!(files, ["new/deep/b.txt", "sub/a.txt"]);

        let out = run_local(LIST_DIRS, &[&root], None);
        let text = String::from_utf8_lossy(&out.stdout);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[1], "ok");
        assert!(lines.contains(&"0 new"));
        assert!(lines.contains(&"1 sub"));
        let out = run_local(LIST_DIRS, &[&format!("{root}/nope")], None);
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).lines().nth(1),
            Some("missing")
        );

        // Commands run in the confined cwd with their exit status.
        let out = run_local(
            &script(RUN),
            &[&root, "sub", "tok1", "pwd; echo err >&2; exit 3"],
            None,
        );
        assert_eq!(out.status.code(), Some(3));
        assert!(
            String::from_utf8_lossy(&out.stdout)
                .trim_end()
                .ends_with("/sub")
        );
        let out = run_local(&script(RUN), &[&root, "escape", "tok2", "true"], None);
        assert!(die_msg(&out).contains("outside the workspace"));

        let out = run_local(GIT, &[&root, "--version"], None);
        assert!(out.status.success());

        // Search via grep (always present) and rg (when installed).
        let out = run_local(
            &script(GREP),
            &[
                &root,
                ".",
                "grep",
                "-rnHI",
                "--exclude-dir=.git",
                "-C",
                "0",
                "-E",
                "-e",
                "it.s",
                "--",
                ".",
            ],
            None,
        );
        let hits: Vec<_> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|l| grep_line(l, None))
            .collect();
        assert_eq!(hits, [(true, "sub/a.txt:2: it's\n".to_string())]);
        if std::process::Command::new("rg")
            .arg("--version")
            .output()
            .is_ok()
        {
            let out = run_local(
                &script(GREP),
                &[
                    &root, ".", "rg", "--json", "--hidden", "-s", "-e", "hel+o", "--", ".",
                ],
                None,
            );
            let hits: Vec<_> = String::from_utf8_lossy(&out.stdout)
                .lines()
                .filter_map(|l| rg_json_line(l, Some("gpu")))
                .collect();
            assert_eq!(hits, [(true, "gpu/sub/a.txt:1: hello\n".to_string())]);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn remote_kill_stops_the_whole_process_group() {
        let dir = std::env::temp_dir().join(format!("oort-ssh-kill-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let root = dir.display().to_string();
        let token = format!("t{}", std::process::id());
        let marker = dir.join("survived");
        let cmd = format!("(sleep 3; touch {}) & sleep 30", marker.display());
        let mut child = std::process::Command::new("sh")
            .arg("-c")
            .arg(remote_sh(&script(RUN), &[&root, ".", &token, &cmd]))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_millis(500));
        let out = run_local(KILL, &[&token], None);
        assert!(out.status.success());
        let status = child.wait().unwrap();
        assert!(!status.success());
        std::thread::sleep(Duration::from_secs(4));
        assert!(!marker.exists(), "a grandchild outlived the kill");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// End-to-end against `ssh localhost` when `OORT_SSH_TEST_HOST` is set (skipped otherwise).
    #[tokio::test]
    async fn live_roundtrip_when_configured() {
        let Ok(host) = std::env::var("OORT_SSH_TEST_HOST") else {
            return;
        };
        let dir = std::env::temp_dir().join(format!("oort-ssh-live-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("sub/a.txt"), "hello\nworld\n").unwrap();
        let target = Arc::new(SshTarget {
            id: "t".into(),
            name: "live".into(),
            host,
            port: None,
            username: None,
            identity_file: None,
            proxy_jump: None,
            strict_host_key: StrictHostKey::AcceptNew,
        });
        let b = SshWorkspaceBackend::new(target.clone(), dir.display().to_string(), false);
        let read = b.read_file("sub/a.txt", 1, 10, 10_000).await.unwrap();
        assert!(read.contains("world"), "{read}");
        assert!(b.read_file("../etc/passwd", 1, 1, 100).await.is_err());
        b.write_file("new/b.txt", Some("x\n"), None, None, false)
            .await
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("new/b.txt")).unwrap(),
            "x\n"
        );
        b.edit_file("new/b.txt", "x", "y", false).await.unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("new/b.txt")).unwrap(),
            "y\n"
        );
        let files = b
            .glob("**/*.txt", None, None, CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(files, ["new/b.txt", "sub/a.txt"]);
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/etc", dir.join("escape")).unwrap();
            assert!(b.read_file("escape/passwd", 1, 1, 100).await.is_err());
            assert!(
                b.write_file("escape/x", Some("x"), None, None, false)
                    .await
                    .is_err()
            );
        }
        let ro = SshWorkspaceBackend::new(target.clone(), dir.display().to_string(), true);
        assert!(
            ro.write_file("c.txt", Some("x"), None, None, false)
                .await
                .is_err()
        );
        let listing = list_dirs(&target, &dir.display().to_string(), false, "", 200)
            .await
            .unwrap();
        assert!(listing.entries.iter().any(|e| e.name == "sub"));
        let report = probe(&target, Some(&dir.display().to_string())).await;
        assert!(report.ok, "{report:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
