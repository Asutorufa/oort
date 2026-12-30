//! Processes on a pseudo terminal (ConPTY on Windows). Its handles block, so each direction has
//! a thread.

use std::io::{Read, Write};
use std::time::Duration;

use oort_node_proto::client::IncomingStream;
use oort_node_proto::{PtySize, RemoteError, StreamControl, StreamExit, StreamInfo};
use portable_pty::{CommandBuilder, MasterPty, native_pty_system};
use tokio::io::AsyncWriteExt;
use tokio::sync::{mpsc, oneshot};

use crate::cli::TOKEN_ENV;
use crate::process::{Launch, Pump, Tree, drain};

/// How long output may still come after the process ended (a background child has the terminal).
const ORPHAN_WAIT: Duration = Duration::from_millis(300);

fn size(s: PtySize) -> portable_pty::PtySize {
    portable_pty::PtySize {
        rows: s.rows.max(1),
        cols: s.cols.max(1),
        pixel_width: 0,
        pixel_height: 0,
    }
}

struct Started {
    master: Box<dyn MasterPty + Send>,
    reader: Box<dyn Read + Send>,
    writer: Box<dyn Write + Send>,
    child: Box<dyn portable_pty::Child + Send + Sync>,
}

fn start(launch: &Launch, at: PtySize) -> Result<Started, String> {
    let pty = native_pty_system()
        .openpty(size(at))
        .map_err(|e| format!("cannot open a terminal: {e}"))?;
    let mut cmd = CommandBuilder::new(&launch.program);
    cmd.args(&launch.args);
    cmd.cwd(&launch.cwd);
    cmd.env_remove(TOKEN_ENV);
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    for (k, v) in &launch.env {
        cmd.env(k, v);
    }
    let reader = pty.master.try_clone_reader();
    let writer = pty.master.take_writer();
    let child = pty
        .slave
        .spawn_command(cmd)
        .map_err(|e| format!("cannot start `{}`: {e}", launch.program.to_string_lossy()))?;
    // The child has its own copy; keeping this one would keep the end of file from arriving.
    drop(pty.slave);
    Ok(Started {
        master: pty.master,
        reader: reader.map_err(|e| e.to_string())?,
        writer: writer.map_err(|e| e.to_string())?,
        child,
    })
}

pub async fn run(launch: Launch, at: PtySize, mut stream: IncomingStream) {
    let Started {
        master,
        mut reader,
        mut writer,
        mut child,
    } = match start(&launch, at) {
        Ok(s) => s,
        Err(e) => return stream.finish(Err(RemoteError::failed(e))).await,
    };
    // The child is a session leader, so its group is its own.
    let tree = Tree::new(child.process_id());
    stream
        .opened(StreamInfo {
            size: None,
            program: Some(launch.name()),
        })
        .await;

    let (pipe, mut from_thread) = tokio::io::duplex(64 * 1024);
    let (tx, mut rx) = mpsc::channel::<Vec<u8>>(4);
    std::thread::spawn(move || {
        let mut buf = [0u8; 8192];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 || tx.blocking_send(buf[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    tokio::spawn(async move {
        while let Some(b) = rx.recv().await {
            if from_thread.write_all(&b).await.is_err() {
                break;
            }
        }
    });
    let out = Pump::start(pipe, stream.take_writer());

    let mut input = stream.take_reader();
    let (keys, keys_rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(16);
    std::thread::spawn(move || {
        for b in keys_rx {
            if writer.write_all(&b).is_err() || writer.flush().is_err() {
                break;
            }
        }
    });
    let feed = tokio::spawn(async move {
        while let Ok(Some(b)) = input.chunk().await {
            let mut next = Some(b.to_vec());
            while let Some(b) = next.take() {
                match keys.try_send(b) {
                    Ok(()) => {}
                    // The process does not read: keep the bytes, and the window closed.
                    Err(std::sync::mpsc::TrySendError::Full(b)) => {
                        next = Some(b);
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                    Err(std::sync::mpsc::TrySendError::Disconnected(_)) => return,
                }
            }
        }
    });

    let (done, mut ended) = oneshot::channel();
    std::thread::spawn(move || {
        let _ = done.send(child.wait());
    });

    let status = loop {
        tokio::select! {
            s = &mut ended => break s.ok().and_then(Result::ok),
            () = stream.cancelled.cancelled() => {
                hang_up(&tree);
                break None;
            }
            Some(c) = stream.controls.recv() => match c {
                StreamControl::Resize { cols, rows } => {
                    let _ = master.resize(size(PtySize { cols, rows }));
                }
                StreamControl::Terminate => tree.terminate(),
                StreamControl::Kill => hang_up(&tree),
            },
        }
    };
    tree.ended();
    feed.abort();
    if !stream.cancelled.is_cancelled() {
        if cfg!(windows) {
            // ConPTY only ends its output once it is closed; what is in it is flushed first.
            drain(&[&out], ORPHAN_WAIT, &stream).await;
            drop(master);
            drain(&[&out], ORPHAN_WAIT, &stream).await;
        } else {
            drain(&[&out], ORPHAN_WAIT, &stream).await;
            drop(master);
        }
    }
    drop(out);
    let exit = status.map_or_else(StreamExit::default, |s| {
        let signal = s.signal().map(str::to_string);
        StreamExit {
            exit_code: signal.is_none().then(|| s.exit_code() as i32),
            signal,
        }
    });
    stream.finish(Ok(exit)).await;
}

/// What closing a terminal window does, then the certain way.
fn hang_up(tree: &Tree) {
    #[cfg(unix)]
    tree.signal(libc::SIGHUP);
    tree.kill();
}
