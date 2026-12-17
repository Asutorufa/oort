//! Remote SSH workspaces (#100) over the system OpenSSH client.
//!
//! Every call runs `ssh` with a shared `ControlMaster` socket per host (`ControlPersist`), so
//! `~/.ssh/config` (`ProxyJump`, `Match`, agents, FIDO2 keys, …) works unchanged, keys never
//! touch oort, and repeated tool calls reuse one authenticated connection. Nothing has to be
//! installed on the remote host: operations are small POSIX `sh` scripts confined to the root
//! (`..` and symlink escapes are rejected on the remote side, after `realpath`).

use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use oort_agent::ToolError;
use serde::Serialize;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

/// Timeout of one short remote operation (file read/write, listing, git).
pub(super) const OP_TIMEOUT: Duration = Duration::from_secs(60);
/// Upper bound of files listed for `glob` and `@` mentions.
pub(super) const MAX_LISTED_FILES: usize = 50_000;
/// Exit code of the confinement prelude (`die`).
pub(super) const DIE: i32 = 97;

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

pub(super) fn bad_token(field: &str, v: &str) -> Option<String> {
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

pub(super) fn remote_failure(out: &std::process::Output) -> ToolError {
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
pub(super) fn control_dir() -> PathBuf {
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

pub(super) fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

pub(super) fn expand_home(p: &str) -> String {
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
pub(super) fn remote_sh(script: &str, args: &[&str]) -> String {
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
pub(super) const PRELUDE: &str = r#"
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

pub(super) fn script(body: &str) -> String {
    format!("{PRELUDE}{body}")
}

pub(super) const READ: &str = r#"
confine "$1" existing
[ -f "$P" ] || die "$1: not a regular file"
wc -c < "$P" | tr -d ' '
head -c "$2" -- "$P"
"#;

/// Prints `N` for a new file, or `E` followed by its (indexed) bytes.
pub(super) const READ_FOR_WRITE: &str = r#"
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
pub(super) const WRITE: &str = r#"
confine "$1" write
mkdir -p -- "$(dirname -- "$P")" || die "$1: cannot create parent directory"
confine "$1" write
t="$P.oort-tmp.$$"
cat > "$t" || { rm -f -- "$t"; die "$1: write failed"; }
[ -f "$P" ] && chmod "$(stat -c %a -- "$P" 2>/dev/null || stat -f %Lp -- "$P" 2>/dev/null)" "$t" 2>/dev/null
mv -f -- "$t" "$P" || { rm -f -- "$t"; die "$1: rename failed"; }
"#;

/// Lists files below `$1` (relative to it): `rg --files`, else `find`.
pub(super) const FILES: &str = r#"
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
pub(super) const GREP: &str = r#"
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
pub(super) const RUN: &str = r#"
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

pub(super) const KILL: &str = r#"
pf="${TMPDIR:-/tmp}/oort-cmd-$1.pid"
[ -f "$pf" ] || exit 0
c=$(cat "$pf"); rm -f -- "$pf"
[ -n "$c" ] || exit 0
kill -s TERM -- "-$c" 2>/dev/null || kill -s TERM "$c" 2>/dev/null
sleep 1
kill -s KILL -- "-$c" 2>/dev/null || kill -s KILL "$c" 2>/dev/null
exit 0
"#;

pub(super) const GIT: &str = r#"
r0=$(case "$1" in "~") printf '%s' "$HOME";; "~/"*) printf '%s/%s' "$HOME" "${1#??}";; *) printf '%s' "$1";; esac)
shift
cd -- "$r0" 2>/dev/null || { printf 'oort: workspace root missing\n' >&2; exit 97; }
GIT_OPTIONAL_LOCKS=0 exec git "$@"
"#;

/// Lists direct children of `$1` (`$2` = `1` includes dotfiles). Prints `<d|f>\t<size>\t<name>`.
pub(super) const LIST_TREE: &str = r#"
confine "$1" existing
[ -d "$P" ] || die "$1 is not a directory"
cd -- "$P" || die "$1: cannot enter directory"
inc="$2"
for e in * .*; do
  case "$e" in .|..|'*'|'.*') [ -e "$e" ] || [ -L "$e" ] || continue;; esac
  case "$e" in .|..) continue;; esac
  if [ "$inc" != "1" ]; then
    case "$e" in .*) continue;; esac
  fi
  [ -L "$e" ] && continue
  if [ -d "$e" ]; then
    printf 'd\t0\t%s\n' "$e"
  elif [ -f "$e" ]; then
    sz=$(wc -c < "$e" 2>/dev/null | tr -d ' ')
    printf 'f\t%s\t%s\n' "${sz:-0}" "$e"
  fi
done
"#;

pub(super) const MKDIR: &str = r#"
confine "$1" write
mkdir -p -- "$P" || die "$1: cannot create directory"
"#;

pub(super) const RENAME: &str = r#"
confine "$1" existing
src="$P"
[ "$src" != "$R" ] || die "cannot rename workspace root"
confine "$2" write
dst="$P"
mkdir -p -- "$(dirname -- "$dst")" || die "$2: cannot create parent directory"
mv -f -- "$src" "$dst" || die "rename failed"
"#;

pub(super) const DELETE: &str = r#"
confine "$1" existing
[ "$P" != "$R" ] || die "cannot delete workspace root"
if [ "$2" = "1" ]; then
  rm -rf -- "$P" || die "$1: delete failed"
elif [ -d "$P" ]; then
  rmdir -- "$P" || die "$1: directory not empty"
else
  rm -f -- "$P" || die "$1: delete failed"
fi
"#;

/// Directory browser: `$HOME`, then a status line, the path, and `<is_git> <name>` lines.
pub(super) const LIST_DIRS: &str = r#"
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

pub(super) const PROBE: &str = r#"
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

mod backend;
mod probe;
#[cfg(test)]
mod tests;
mod transfer;

pub use backend::*;
pub use probe::*;
pub use transfer::*;
