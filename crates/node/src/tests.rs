//! The node as the server sees it, over an in-memory connection.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use oort_node_proto::client::{Mux, Role, StreamHandle, WireFrame};
use oort_node_proto::*;
use tokio::io::AsyncReadExt;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::{Message, protocol};

use crate::roots::Policy;
use crate::serve::{self, End};

/// A fresh, canonical directory.
pub fn temp_dir(name: &str) -> PathBuf {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("oort-node-{name}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

struct Node {
    dir: PathBuf,
    root: String,
    mux: Mux,
    served: tokio::task::JoinHandle<End>,
}

impl Drop for Node {
    fn drop(&mut self) {
        self.mux.close();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

async fn node(read_only: bool, no_exec: bool) -> Node {
    let dir = temp_dir("serve");
    std::fs::write(dir.join("a.txt"), "one\ntwo\n").unwrap();
    std::fs::create_dir_all(dir.join("sub/deep")).unwrap();
    std::fs::write(dir.join("sub/b.rs"), "fn two() {}\n").unwrap();
    let policy = Policy::new(std::slice::from_ref(&dir), read_only, no_exec).unwrap();
    let (a, b) = tokio::io::duplex(256 * 1024);
    let ours = WebSocketStream::from_raw_socket(a, protocol::Role::Server, None).await;
    let theirs = WebSocketStream::from_raw_socket(b, protocol::Role::Client, None).await;
    let served = tokio::spawn(serve::run(
        theirs,
        Arc::new(policy),
        Duration::from_secs(60),
        || {},
    ));
    let (mux, mut outbox) = Mux::new(Role::Server);
    let (mut sink, mut source) = ours.split();
    tokio::spawn(async move {
        while let Some(f) = outbox.next().await {
            let m = match f {
                WireFrame::Text(t) => Message::text(t),
                WireFrame::Binary(b) => Message::binary(b),
            };
            if sink.send(m).await.is_err() {
                break;
            }
        }
        let _ = sink.close().await;
    });
    let m = mux.clone();
    tokio::spawn(async move {
        while let Some(Ok(f)) = source.next().await {
            let f = match f {
                Message::Text(t) => WireFrame::Text(t.to_string()),
                Message::Binary(b) => WireFrame::Binary(b),
                _ => continue,
            };
            m.receive(f).unwrap();
        }
        m.close();
    });
    Node {
        root: dir.display().to_string(),
        dir,
        mux,
        served,
    }
}

impl Node {
    async fn read(&self, path: &str) -> Result<String, ErrorCode> {
        let open = StreamOpen::ReadFile {
            root: self.root.clone(),
            path: path.into(),
            max_bytes: None,
            for_write: false,
        };
        let mut s = self.mux.open(open).await.map_err(|e| e.code)?;
        let mut out = String::new();
        s.take_stdout().read_to_string(&mut out).await.unwrap();
        s.wait().await.unwrap();
        Ok(out)
    }

    async fn write(&self, path: &str, text: &str, overwrite: bool) -> std::io::Result<()> {
        let open = StreamOpen::WriteFile {
            root: self.root.clone(),
            path: path.into(),
            size: text.len() as u64,
            overwrite,
        };
        let s = self.mux.open(open).await?;
        s.upload(&mut text.as_bytes()).await.map(|_| ())
    }

    async fn start(&self, program: Program, pty: bool) -> Result<StreamHandle, RemoteError> {
        let spec = ProcessSpec {
            root: self.root.clone(),
            cwd: String::new(),
            program,
            env: [("GREETING".to_string(), "hi".to_string())].into(),
            stdin: true,
            pty: pty.then_some(PtySize { cols: 80, rows: 24 }),
        };
        self.mux.open(StreamOpen::Process(spec)).await
    }

    async fn sh(&self, command: &str) -> StreamHandle {
        let command = command.into();
        self.start(Program::Shell { command }, false).await.unwrap()
    }

    async fn code<T: serde::de::DeserializeOwned>(&self, call: RpcCall) -> Result<T, ErrorCode> {
        self.mux.call(call).await.map_err(|e| e.code)
    }
}

async fn output(s: &mut StreamHandle) -> (String, String, StreamExit) {
    let (mut out, mut err) = (String::new(), String::new());
    let (mut o, mut e) = (s.take_stdout(), s.take_stderr());
    let (a, b) = tokio::join!(o.read_to_string(&mut out), e.read_to_string(&mut err));
    a.unwrap();
    b.unwrap();
    (out, err, s.wait().await.unwrap())
}

fn gone(p: &Path) -> bool {
    p.symlink_metadata().is_err()
}

#[tokio::test]
async fn files_are_read_and_replaced() {
    let n = node(false, false).await;
    assert_eq!(n.read("a.txt").await.unwrap(), "one\ntwo\n");
    assert_eq!(n.read("nope").await, Err(ErrorCode::NotFound));
    assert_eq!(n.read("sub").await, Err(ErrorCode::Failed));
    n.write("new/dir/c.txt", "c", false).await.unwrap();
    assert_eq!(n.read("new/dir/c.txt").await.unwrap(), "c");
    let e = n.write("a.txt", "x", false).await.unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::AlreadyExists);
    n.write("a.txt", "x", true).await.unwrap();
    assert_eq!(n.read("a.txt").await.unwrap(), "x");
    let big = "0123456789".repeat(400_000);
    n.write("big", &big, false).await.unwrap();
    assert!(n.read("big").await.unwrap() == big);
}

#[tokio::test]
async fn an_unfinished_upload_leaves_nothing() {
    let n = node(false, false).await;
    let open = StreamOpen::WriteFile {
        root: n.root.clone(),
        path: "up.bin".into(),
        size: 100,
        overwrite: true,
    };
    let mut s = n.mux.open(open).await.unwrap();
    s.take_stdin().write_all(b"part").await.unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    drop(s);
    tokio::time::timeout(Duration::from_secs(5), async {
        while std::fs::read_dir(&n.dir).unwrap().count() != 2 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the temporary file is removed");
}

#[cfg(unix)]
#[tokio::test]
async fn nothing_outside_the_roots_is_reachable() {
    let n = node(false, false).await;
    let secret = temp_dir("secret");
    std::fs::write(secret.join("key"), "k").unwrap();
    std::os::unix::fs::symlink(&secret, n.dir.join("link")).unwrap();
    for path in ["../x", "link/key", "/etc/passwd", "sub/../../x"] {
        assert!(n.read(path).await.is_err(), "{path}");
        assert!(n.write(path, "x", true).await.is_err(), "{path}");
    }
    let outside = [secret.display().to_string(), "/".into(), "~".into()];
    for root in outside.iter().chain([&format!("{}/link", n.root)]) {
        let r = n.code::<ResolvedRoot>(RpcCall::ResolveRoot { path: root.clone() });
        assert_eq!(r.await, Err(ErrorCode::Denied), "{root}");
    }
    let r = n.code::<ResolvedRoot>(RpcCall::ResolveRoot { path: "a".into() });
    assert_eq!(r.await, Err(ErrorCode::InvalidArguments));
    // Deleting the link does not touch what it points to.
    let del = |path: &str| RpcCall::Delete {
        root: n.root.clone(),
        path: path.into(),
        recursive: true,
    };
    assert!(n.code::<()>(del("link/key")).await.is_err());
    n.code::<()>(del("link")).await.unwrap();
    assert!(gone(&n.dir.join("link")) && secret.join("key").exists());
    for root in ["", ".", "sub/.."] {
        assert!(n.code::<()>(del(root)).await.is_err(), "{root:?}");
    }
    let _ = std::fs::remove_dir_all(secret);
}

#[tokio::test]
async fn directories_are_listed_searched_and_changed() {
    let n = node(false, false).await;
    let root = n.root.clone();
    let dirs: DirListing = n
        .code(RpcCall::BrowseDirs {
            path: String::new(),
            include_hidden: false,
            prefix: "s".into(),
            limit: 10,
        })
        .await
        .unwrap();
    assert_eq!(
        (dirs.current_path.as_str(), dirs.parent_path),
        (&*root, None)
    );
    assert_eq!(dirs.entries[0].name, "sub");
    let sub: DirListing = n
        .code(RpcCall::BrowseDirs {
            path: dirs.entries[0].path.clone(),
            include_hidden: false,
            prefix: String::new(),
            limit: 10,
        })
        .await
        .unwrap();
    assert_eq!(sub.parent_path.as_deref(), Some(&*root));

    let found: Vec<String> = n
        .code(RpcCall::Glob {
            root: root.clone(),
            path: ".".into(),
            pattern: "**/*.rs".into(),
            prefix: Some("web".into()),
        })
        .await
        .unwrap();
    assert_eq!(found, ["web/sub/b.rs"]);
    let hits: GrepOutput = n
        .code(RpcCall::Grep {
            root: root.clone(),
            path: String::new(),
            pattern: "two".into(),
            include: None,
            literal: true,
            case_sensitive: true,
            context_lines: 0,
            max_matches: 10,
            prefix: None,
        })
        .await
        .unwrap();
    assert_eq!(hits.output, "a.txt:2: two\nsub/b.rs:1: fn two() {}\n");

    let (from, to) = ("sub".to_string(), "copy".to_string());
    n.code::<()>(RpcCall::Copy {
        root: root.clone(),
        from: from.clone(),
        to: to.clone(),
    })
    .await
    .unwrap();
    assert!(n.dir.join("copy/b.rs").exists());
    let again = RpcCall::Copy {
        root: root.clone(),
        from: from.clone(),
        to: to.clone(),
    };
    assert_eq!(n.code::<()>(again).await, Err(ErrorCode::AlreadyExists));
    let into = RpcCall::Copy {
        root: root.clone(),
        from,
        to: "sub/x/y".into(),
    };
    assert_eq!(n.code::<()>(into).await, Err(ErrorCode::InvalidArguments));
    n.code::<()>(RpcCall::Rename {
        root: root.clone(),
        from: to,
        to: "m/n".into(),
    })
    .await
    .unwrap();
    assert!(n.dir.join("m/n/b.rs").exists() && !n.dir.join("copy").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn commands_have_separate_outputs_and_an_exit_code() {
    let n = node(false, false).await;
    let mut s = n
        .sh("read x; echo $GREETING $x; echo warn >&2; exit 3")
        .await;
    let mut stdin = s.take_stdin();
    stdin.write_all(b"there\n").await.unwrap();
    let (out, err, exit) = output(&mut s).await;
    assert_eq!((&*out, &*err), ("hi there\n", "warn\n"));
    assert_eq!(exit.exit_code, Some(3));
    let missing = Program::Exec {
        command: "no-such-program".into(),
        args: vec![],
    };
    let e = n.start(missing, false).await.unwrap_err();
    assert!(e.message.contains("no-such-program"), "{e}");
}

#[cfg(unix)]
#[tokio::test]
async fn output_that_is_read_late_is_not_cut_off() {
    let n = node(false, false).await;
    let mut s = n.sh("head -c 3000000 /dev/zero").await;
    let mut out = s.take_stdout();
    // Longer than an orphaned pipe is waited for.
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let mut v = Vec::new();
    out.read_to_end(&mut v).await.unwrap();
    assert_eq!(v.len(), 3_000_000);
    assert_eq!(s.wait().await.unwrap().exit_code, Some(0));
}

#[cfg(unix)]
#[tokio::test]
async fn a_background_child_does_not_hold_the_result_back() {
    let n = node(false, false).await;
    let started = std::time::Instant::now();
    let mut s = n.sh("sleep 30 & echo ok").await;
    let (out, _, exit) = output(&mut s).await;
    assert_eq!((&*out, exit.exit_code), ("ok\n", Some(0)));
    assert!(started.elapsed() < Duration::from_secs(10));
}

/// A command whose grandchild would write `file` unless it is killed in time.
#[cfg(unix)]
fn survivor(file: &Path) -> String {
    format!("(sleep 2; touch {}) & echo up; sleep 30", file.display())
}

#[cfg(unix)]
#[tokio::test]
async fn abandoned_processes_die_with_their_children() {
    let n = node(false, false).await;
    let first_line = async |s: &mut StreamHandle| {
        let mut b = [0; 2];
        s.take_stdout().read_exact(&mut b).await.unwrap();
        assert_eq!(&b, b"up");
    };
    let (a, b, c) = (n.dir.join("A"), n.dir.join("B"), n.dir.join("C"));
    let mut dropped = n.sh(&survivor(&a)).await;
    first_line(&mut dropped).await;
    drop(dropped);
    let mut stopped = n.sh(&survivor(&b)).await;
    first_line(&mut stopped).await;
    stopped.controls().send(StreamControl::Terminate);
    assert_eq!(stopped.wait().await.unwrap().signal.as_deref(), Some("15"));
    // Losing the connection counts as well.
    let mut on_tty = n
        .start(
            Program::Shell {
                command: survivor(&c),
            },
            true,
        )
        .await
        .unwrap();
    first_line(&mut on_tty).await;
    n.mux.close();
    tokio::time::sleep(Duration::from_millis(3000)).await;
    assert!(gone(&a) && gone(&b) && gone(&c));
}

#[cfg(unix)]
#[tokio::test]
async fn terminals_resize_and_take_input() {
    let n = node(false, false).await;
    let command = "stty size; read x; stty size; echo got $x".into();
    let mut s = n.start(Program::Shell { command }, true).await.unwrap();
    let (mut stdin, mut out) = (s.take_stdin(), s.take_stdout());
    let mut seen = [0; 5];
    out.read_exact(&mut seen).await.unwrap();
    assert_eq!(&seen, b"24 80");
    s.controls().send(StreamControl::Resize {
        cols: 100,
        rows: 30,
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    stdin.write_all(b"it\n").await.unwrap();
    let mut rest = String::new();
    out.read_to_string(&mut rest).await.unwrap();
    assert!(rest.contains("30 100") && rest.contains("got it"), "{rest}");
    assert_eq!(s.wait().await.unwrap().exit_code, Some(0));
}

#[tokio::test]
async fn a_read_only_node_changes_nothing() {
    let n = node(true, false).await;
    assert_eq!(n.read("a.txt").await.unwrap(), "one\ntwo\n");
    let e = n.write("a.txt", "x", true).await.unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::PermissionDenied);
    let root = n.root.clone();
    let path = "sub".to_string();
    for call in [
        RpcCall::Mkdir {
            root: root.clone(),
            path: "d".into(),
        },
        RpcCall::Rename {
            root: root.clone(),
            from: path.clone(),
            to: "d".into(),
        },
        RpcCall::Copy {
            root: root.clone(),
            from: path.clone(),
            to: "d".into(),
        },
        RpcCall::Delete {
            root,
            path,
            recursive: true,
        },
    ] {
        assert_eq!(
            n.code::<()>(call.clone()).await,
            Err(ErrorCode::Denied),
            "{call:?}"
        );
    }
    let echo = Program::Shell {
        command: "touch d".into(),
    };
    for program in [echo, Program::LoginShell] {
        let e = n.start(program, false).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Denied);
    }
    assert!(gone(&n.dir.join("d")));
}

#[cfg(unix)]
#[tokio::test]
async fn without_commands_git_reads_but_cannot_be_made_to_run_something() {
    let n = node(false, true).await;
    let sh = |c: &str| {
        let ok = std::process::Command::new("sh")
            .args(["-ec", c])
            .current_dir(&n.dir)
            .status()
            .unwrap();
        assert!(ok.success());
    };
    sh("git init -q . && echo change >> a.txt");
    for path in [".git/config", ".GIT/hooks/pre-commit", "sub/.git"] {
        let e = n.write(path, "x", true).await.unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::PermissionDenied, "{path}");
    }
    n.write("b.txt", "b", false).await.unwrap();
    let marker = n.dir.join("ran");
    sh(&format!(
        "printf '#!/bin/sh\\ntouch {0}\\n' > fsm; chmod +x fsm; git config core.fsmonitor {1}/fsm",
        marker.display(),
        n.dir.display()
    ));
    let git = async |args: &[&str]| {
        let spec = ProcessSpec {
            root: n.root.clone(),
            cwd: String::new(),
            program: Program::Git {
                args: args.iter().map(|a| a.to_string()).collect(),
            },
            env: Default::default(),
            stdin: false,
            pty: None,
        };
        let mut s = n.mux.open(StreamOpen::Process(spec)).await?;
        Ok::<_, RemoteError>(output(&mut s).await)
    };
    let (out, _, exit) = git(&["status", "--porcelain"]).await.unwrap();
    assert_eq!(exit.exit_code, Some(0));
    assert!(out.contains("?? b.txt"), "{out}");
    assert!(gone(&marker), "a configured program ran");
    assert_eq!(
        git(&["commit", "-m", "x"]).await.unwrap_err().code,
        ErrorCode::Denied
    );
}

#[tokio::test]
async fn the_server_can_say_goodbye() {
    let mut n = node(false, false).await;
    n.mux.send(&ControlMessage::Goodbye {
        reason: GoodbyeReason::Revoked,
    });
    let end = tokio::time::timeout(Duration::from_secs(5), &mut n.served)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(end, End::Goodbye(GoodbyeReason::Revoked));
}
