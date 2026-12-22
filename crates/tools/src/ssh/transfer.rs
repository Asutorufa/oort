//! Streaming whole-file transfers for the workspace workbench (#247).
//!
//! Unlike [`SshWorkspaceBackend::read_bytes`] / [`SshWorkspaceBackend::write_bytes`], which
//! buffer the file (and cap reads at `MAX_FILE_INDEX_BYTES`), these stream file contents
//! through the `ssh` process' stdout / stdin, keeping the same confinement and atomic writes.

use std::pin::Pin;
use std::task::{Context, Poll};

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, BufReader, ReadBuf};
use tokio::process::{Child, ChildStdout};

use super::*;

/// Prints the exact byte size on the first line, then the whole file.
pub(super) const DOWNLOAD: &str = r#"
confine "$1" existing
[ -f "$P" ] || die "$1: not a regular file"
wc -c < "$P" | tr -d ' '
exec cat -- "$P"
"#;

/// Atomic write of stdin (temp file + `mv`), committed only when exactly `$2` bytes arrived:
/// an interrupted upload (EOF early, ssh killed) removes the temp file instead. With `$3` =
/// `new` an existing file is kept and the upload refused.
pub(super) const UPLOAD: &str = r#"
confine "$1" write
mkdir -p -- "$(dirname -- "$P")" || die "$1: cannot create parent directory"
confine "$1" write
[ -d "$P" ] && die "$1 is a directory"
fresh() { [ "$2" = new ] && [ -e "$P" ] && die "$1 already exists; choose another path or set \`overwrite\` to true"; }
fresh "$1" "$3"
t="$P.oort-tmp.$$"
trap 'rm -f -- "$t"; exit 1' HUP INT TERM PIPE
cat > "$t" || { rm -f -- "$t"; die "$1: write failed"; }
n=$(wc -c < "$t" | tr -d ' ')
[ "$n" = "$2" ] || { rm -f -- "$t"; die "$1: upload incomplete ($n of $2 bytes)"; }
[ -f "$P" ] && chmod "$(stat -c %a -- "$P" 2>/dev/null || stat -f %Lp -- "$P" 2>/dev/null)" "$t" 2>/dev/null
[ "$3" = new ] && [ -e "$P" ] && rm -f -- "$t"
fresh "$1" "$3"
mv -f -- "$t" "$P" || { rm -f -- "$t"; die "$1: rename failed"; }
"#;

/// A remote file being streamed; dropping it kills the `ssh` process.
#[derive(Debug)]
pub struct RemoteDownload {
    /// Exact size reported by the remote host (for `Content-Length`).
    pub size: u64,
    reader: BufReader<ChildStdout>,
    _child: Child,
}

impl AsyncRead for RemoteDownload {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.get_mut().reader).poll_read(cx, buf)
    }
}

impl SshTarget {
    /// Maps a failed remote command (ssh itself or the script) to an error.
    fn failure(&self, out: &std::process::Output) -> ToolError {
        if out.status.code() == Some(255) {
            let diag = SshDiagnosis::from_stderr(&String::from_utf8_lossy(&out.stderr));
            return ToolError::Failed(format!("ssh {}: {}", self.name, diag.message));
        }
        remote_failure(out)
    }

    fn timed_out(&self) -> ToolError {
        ToolError::Failed(format!(
            "ssh {}: timed out after {}s",
            self.name,
            OP_TIMEOUT.as_secs()
        ))
    }
}

impl SshWorkspaceBackend {
    /// Opens a regular file inside the root for streaming, without any size cap.
    pub async fn open_download(&self, rel: &str) -> Result<RemoteDownload, ToolError> {
        let rel = Self::check_rel(rel)?;
        let remote = remote_sh(&script(DOWNLOAD), &[&self.root, &rel]);
        let mut child = self
            .target
            .command(&remote)
            .spawn()
            .map_err(|e| ToolError::Failed(format!("ssh: {e} (is OpenSSH installed?)")))?;
        let mut reader = BufReader::new(child.stdout.take().expect("piped"));
        let mut line = Vec::new();
        tokio::time::timeout(OP_TIMEOUT, reader.read_until(b'\n', &mut line))
            .await
            .map_err(|_| self.target.timed_out())?
            .map_err(|e| ToolError::Failed(format!("ssh: {e}")))?;
        if line.ends_with(b"\n")
            && let Ok(size) = String::from_utf8_lossy(&line).trim().parse::<u64>()
        {
            return Ok(RemoteDownload {
                size,
                reader,
                _child: child,
            });
        }
        drop(reader);
        let out = tokio::time::timeout(OP_TIMEOUT, child.wait_with_output())
            .await
            .map_err(|_| self.target.timed_out())?
            .map_err(|e| ToolError::Failed(format!("ssh: {e}")))?;
        if out.status.success() {
            return Err(ToolError::Failed(format!(
                "{rel}: unexpected remote output"
            )));
        }
        Err(self.target.failure(&out))
    }

    /// Streams `src` (exactly `size` bytes) into a file inside the root, atomically. The file
    /// is replaced only once every byte arrived; otherwise the remote temp file is removed.
    /// Without `overwrite` an existing file is an error.
    pub async fn upload_stream<R>(
        &self,
        rel: &str,
        size: u64,
        mut src: R,
        overwrite: bool,
    ) -> Result<(), ToolError>
    where
        R: AsyncRead + Unpin,
    {
        self.ensure_writable()?;
        let rel = Self::check_rel(rel)?;
        let size_arg = size.to_string();
        let remote = remote_sh(
            &script(UPLOAD),
            &[
                &self.root,
                &rel,
                &size_arg,
                if overwrite { "replace" } else { "new" },
            ],
        );
        let mut cmd = self.target.command(&remote);
        cmd.stdin(Stdio::piped());
        let mut child = cmd
            .spawn()
            .map_err(|e| ToolError::Failed(format!("ssh: {e} (is OpenSSH installed?)")))?;
        let mut stdin = child.stdin.take().expect("piped");
        let mut stderr = child.stderr.take().expect("piped");
        let err_task = tokio::spawn(async move {
            let mut v = Vec::new();
            let _ = stderr.read_to_end(&mut v).await;
            v
        });
        let copied = tokio::io::copy(&mut src, &mut stdin).await;
        let _ = stdin.shutdown().await;
        drop(stdin);
        let status = tokio::time::timeout(OP_TIMEOUT, child.wait())
            .await
            .map_err(|_| self.target.timed_out())?
            .map_err(|e| ToolError::Failed(format!("ssh: {e}")))?;
        let out = std::process::Output {
            status,
            stdout: Vec::new(),
            stderr: err_task.await.unwrap_or_default(),
        };
        match copied {
            Err(e) if e.kind() != std::io::ErrorKind::BrokenPipe => {
                Err(ToolError::Failed(format!("{rel}: upload interrupted: {e}")))
            }
            _ if !out.status.success() => Err(self.target.failure(&out)),
            Err(e) => Err(ToolError::Failed(format!("{rel}: upload interrupted: {e}"))),
            Ok(_) => Ok(()),
        }
    }
}
