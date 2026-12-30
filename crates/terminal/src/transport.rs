//! How the process behind a terminal is reached: a PTY of this machine or of a remote node.

use std::io::{self, Read, Write};
use std::sync::{Mutex, MutexGuard};

use bytes::Bytes;
use oort_node_proto::client::{StreamControls, StreamWriter};
use oort_node_proto::{PtySize, StreamControl};
use portable_pty::{Child, ChildKiller, CommandBuilder, MasterPty, native_pty_system};
use tokio::sync::mpsc;

/// The side of a PTY that Oort drives. Output and the exit status arrive separately.
pub(crate) trait PtyTransport: Send + Sync {
    fn write(&self, bytes: &[u8]) -> io::Result<()>;
    fn resize(&self, cols: u16, rows: u16);
    /// Asks the process group to stop. False when that is not possible here: kill it instead.
    fn terminate(&self) -> bool;
    /// Ends the process group at once.
    fn kill(&self);
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn pty_size(s: PtySize) -> portable_pty::PtySize {
    portable_pty::PtySize {
        rows: s.rows,
        cols: s.cols,
        pixel_width: 0,
        pixel_height: 0,
    }
}

pub(crate) struct LocalPty {
    #[cfg_attr(windows, allow(dead_code))]
    pid: Option<u32>,
    master: Mutex<Box<dyn MasterPty + Send>>,
    writer: Mutex<Box<dyn Write + Send>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
}

type Spawned = (LocalPty, Box<dyn Read + Send>, Box<dyn Child + Send + Sync>);

impl LocalPty {
    pub(crate) fn spawn(cmd: CommandBuilder, size: PtySize) -> Result<Spawned, String> {
        let pty = native_pty_system()
            .openpty(pty_size(size))
            .map_err(|e| format!("openpty: {e}"))?;
        let child = pty
            .slave
            .spawn_command(cmd)
            .map_err(|e| format!("spawn: {e}"))?;
        // The slave end belongs to the child now; holding it would keep EOF from arriving.
        drop(pty.slave);
        let reader = pty
            .master
            .try_clone_reader()
            .map_err(|e| format!("pty reader: {e}"))?;
        let writer = pty
            .master
            .take_writer()
            .map_err(|e| format!("pty writer: {e}"))?;
        let me = Self {
            pid: child.process_id(),
            killer: Mutex::new(child.clone_killer()),
            master: Mutex::new(pty.master),
            writer: Mutex::new(writer),
        };
        Ok((me, reader, child))
    }
}

impl PtyTransport for LocalPty {
    fn write(&self, bytes: &[u8]) -> io::Result<()> {
        let mut w = lock(&self.writer);
        w.write_all(bytes)?;
        w.flush()
    }

    fn resize(&self, cols: u16, rows: u16) {
        let _ = lock(&self.master).resize(pty_size(PtySize { cols, rows }));
    }

    fn terminate(&self) -> bool {
        #[cfg(unix)]
        if let Some(pid) = self.pid {
            // SAFETY: plain syscall to the child's process group.
            unsafe {
                libc::killpg(pid as libc::pid_t, libc::SIGTERM);
            }
            return true;
        }
        false
    }

    /// `SIGHUP` + `SIGKILL`.
    fn kill(&self) {
        #[cfg(unix)]
        if let Some(pid) = self.pid {
            // SAFETY: plain syscalls; the child leads its own session/process group (setsid).
            unsafe {
                libc::killpg(pid as libc::pid_t, libc::SIGHUP);
                libc::killpg(pid as libc::pid_t, libc::SIGKILL);
            }
        }
        let _ = lock(&self.killer).kill();
    }
}

/// A PTY stream of a remote node.
pub(crate) struct NodePty {
    /// Keystrokes on their way to the task that sends them.
    keys: mpsc::Sender<Bytes>,
    controls: StreamControls,
}

impl NodePty {
    pub(crate) fn new(mut stdin: StreamWriter, controls: StreamControls) -> Self {
        let (keys, mut rx) = mpsc::channel::<Bytes>(256);
        tokio::spawn(async move {
            while let Some(b) = rx.recv().await {
                if stdin.write_all(&b).await.is_err() {
                    break;
                }
            }
        });
        Self { keys, controls }
    }
}

impl PtyTransport for NodePty {
    fn write(&self, bytes: &[u8]) -> io::Result<()> {
        self.keys
            .try_send(Bytes::copy_from_slice(bytes))
            .map_err(|_| io::Error::new(io::ErrorKind::WouldBlock, "the node does not keep up"))
    }

    fn resize(&self, cols: u16, rows: u16) {
        self.controls.send(StreamControl::Resize { cols, rows });
    }

    fn terminate(&self) -> bool {
        self.controls.send(StreamControl::Terminate);
        true
    }

    fn kill(&self) {
        self.controls.send(StreamControl::Kill);
    }
}
