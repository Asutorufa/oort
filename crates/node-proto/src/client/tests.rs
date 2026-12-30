use std::io;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use tokio::io::AsyncReadExt;
use tokio::sync::mpsc;

use super::*;
use crate::*;

/// Two connected ends; the node's events come out of the receiver.
struct Pair {
    server: Mux,
    node: Mux,
    events: mpsc::UnboundedReceiver<Event>,
}

fn pump(mut from: Outbox, to: Mux, events: mpsc::UnboundedSender<Event>) {
    tokio::spawn(async move {
        while let Some(f) = from.next().await {
            match to.receive(f) {
                Ok(Some(e)) => {
                    let _ = events.send(e);
                }
                Ok(None) => {}
                Err(_) => break,
            }
        }
        to.close();
    });
}

fn pair() -> Pair {
    let (server, server_out) = Mux::new(Role::Server);
    let (node, node_out) = Mux::new(Role::Node);
    let (tx, events) = mpsc::unbounded_channel();
    pump(server_out, node.clone(), tx.clone());
    pump(node_out, server.clone(), tx);
    Pair {
        server,
        node,
        events,
    }
}

impl Pair {
    async fn stream(&mut self) -> IncomingStream {
        loop {
            if let Event::Stream(s) = self.events.recv().await.expect("an event") {
                return s;
            }
        }
    }

    async fn rpc(&mut self) -> IncomingRpc {
        loop {
            if let Event::Rpc(r) = self.events.recv().await.expect("an event") {
                return r;
            }
        }
    }
}

fn shell() -> StreamOpen {
    StreamOpen::Process(ProcessSpec {
        root: "/".into(),
        cwd: String::new(),
        program: Program::Shell {
            command: "x".into(),
        },
        env: Default::default(),
        stdin: true,
        pty: None,
    })
}

fn mkdir() -> RpcCall {
    RpcCall::Mkdir {
        root: "/".into(),
        path: "a".into(),
    }
}

#[tokio::test]
async fn calls_are_answered_out_of_order_and_errors_keep_their_code() {
    let mut p = pair();
    let (a, b) = (p.server.clone(), p.server.clone());
    let first = tokio::spawn(async move { a.call::<u32>(mkdir()).await });
    let r1 = p.rpc().await;
    let second = tokio::spawn(async move { b.call::<u32>(mkdir()).await });
    let r2 = p.rpc().await;
    r2.respond(Ok(2));
    assert_eq!(second.await.unwrap(), Ok(2));
    r1.respond::<u32>(Err(RemoteError::new(ErrorCode::Denied, "no")));
    assert_eq!(first.await.unwrap().unwrap_err().code, ErrorCode::Denied);
}

#[tokio::test]
async fn a_dropped_call_is_cancelled_on_the_node() {
    let mut p = pair();
    let s = p.server.clone();
    let call = tokio::spawn(async move { s.call::<()>(mkdir()).await });
    let r = p.rpc().await;
    assert!(!r.cancelled.is_cancelled());
    call.abort();
    tokio::time::timeout(Duration::from_secs(5), r.cancelled.cancelled())
        .await
        .unwrap();
}

#[tokio::test]
async fn large_streams_arrive_whole_in_both_directions() {
    let mut p = pair();
    let s = p.server.clone();
    let data: Vec<u8> = (0..5_000_000u32).map(|i| (i % 251) as u8).collect();
    let expect = data.clone();
    let client = tokio::spawn(async move {
        let mut h = s.open(shell()).await.unwrap();
        let mut stdin = h.take_stdin();
        let mut stdout = h.take_stdout();
        let mut stderr = h.take_stderr();
        let send = async {
            stdin.copy_from(&mut &data[..]).await.unwrap();
            stdin.finish().await.unwrap();
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let (_, a, b) = tokio::join!(
            send,
            stdout.read_to_end(&mut out),
            stderr.read_to_end(&mut err)
        );
        a.unwrap();
        b.unwrap();
        (out, err, h.wait().await.unwrap())
    });
    let mut s = p.stream().await;
    s.opened(StreamInfo::default()).await;
    let mut out = s.take_writer();
    let mut err = s.take_stderr();
    // Echoes stdin.
    out.copy_from(&mut s.take_reader()).await.unwrap();
    err.write_all(b"warn").await.unwrap();
    s.finish(Ok(StreamExit {
        exit_code: Some(3),
        signal: None,
    }))
    .await;
    let (out, err, exit) = client.await.unwrap();
    assert!(out == expect);
    assert_eq!(err, b"warn");
    assert_eq!(exit.exit_code, Some(3));
}

#[tokio::test]
async fn a_slow_reader_stalls_its_sender_but_not_other_streams() {
    let mut p = pair();
    let (a, b) = (p.server.clone(), p.server.clone());
    let slow = tokio::spawn(async move { a.open(shell()).await.unwrap() });
    let mut s1 = p.stream().await;
    s1.opened(StreamInfo::default()).await;
    let _slow = slow.await.unwrap();
    let mut out1 = s1.take_writer();
    let flood = vec![0u8; STREAM_WINDOW as usize * 2];
    let stalled = tokio::time::timeout(Duration::from_millis(300), out1.write_all(&flood)).await;
    assert!(stalled.is_err(), "the window must stop the sender");

    let fast = tokio::spawn(async move {
        let mut h = b.open(shell()).await.unwrap();
        let mut v = String::new();
        h.take_stdout().read_to_string(&mut v).await.unwrap();
        v
    });
    let mut s2 = p.stream().await;
    s2.opened(StreamInfo::default()).await;
    s2.take_writer().write_all(b"quick").await.unwrap();
    s2.finish(Ok(StreamExit::default())).await;
    assert_eq!(fast.await.unwrap(), "quick");
}

#[tokio::test]
async fn an_ignored_channel_does_not_block_the_sender() {
    let mut p = pair();
    let s = p.server.clone();
    let open = tokio::spawn(async move { s.open(shell()).await.unwrap() });
    let mut s1 = p.stream().await;
    s1.opened(StreamInfo::default()).await;
    let mut h = open.await.unwrap();
    drop(h.take_stdout());
    let mut out = s1.take_writer();
    let flood = vec![0u8; STREAM_WINDOW as usize * 3];
    tokio::time::timeout(Duration::from_secs(10), out.write_all(&flood))
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn dropping_the_handle_cancels_the_work() {
    let mut p = pair();
    let s = p.server.clone();
    let open = tokio::spawn(async move { s.open(shell()).await.unwrap() });
    let mut s1 = p.stream().await;
    s1.opened(StreamInfo::default()).await;
    let h = open.await.unwrap();
    h.controls().send(StreamControl::Terminate);
    assert_eq!(s1.controls.recv().await, Some(StreamControl::Terminate));
    drop(h);
    tokio::time::timeout(Duration::from_secs(5), s1.cancelled.cancelled())
        .await
        .unwrap();
    assert!(s1.take_writer().write_all(b"x").await.is_err());
}

#[tokio::test]
async fn a_lost_connection_is_an_error_not_an_end_of_file() {
    let mut p = pair();
    let (s, c) = (p.server.clone(), p.server.clone());
    let open = tokio::spawn(async move { s.open(shell()).await.unwrap() });
    let mut s1 = p.stream().await;
    s1.opened(StreamInfo::default()).await;
    let mut h = open.await.unwrap();
    s1.take_writer().write_all(b"half").await.unwrap();
    let mut out = h.take_stdout();
    let mut buf = [0; 4];
    out.read_exact(&mut buf).await.unwrap();
    let call = tokio::spawn(async move { c.call::<()>(mkdir()).await });
    let _rpc = p.rpc().await;
    p.server.close();
    p.node.close();
    let e = out.read(&mut buf).await.unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::ConnectionReset);
    assert_eq!(h.wait().await.unwrap_err().code, ErrorCode::Offline);
    assert_eq!(call.await.unwrap().unwrap_err().code, ErrorCode::Offline);
    s1.cancelled.cancelled().await;
    assert_eq!(
        p.server.call::<()>(mkdir()).await.unwrap_err().code,
        ErrorCode::Offline
    );
}

#[tokio::test]
async fn an_upload_reports_why_the_node_refused_it() {
    let mut p = pair();
    let s = p.server.clone();
    let up = tokio::spawn(async move {
        let h = s.open(shell()).await.unwrap();
        let data = vec![0u8; STREAM_WINDOW as usize * 2];
        h.upload(&mut &data[..]).await
    });
    let s1 = p.stream().await;
    s1.opened(StreamInfo::default()).await;
    s1.finish(Err(RemoteError::new(ErrorCode::AlreadyExists, "it exists")))
        .await;
    let e = up.await.unwrap().unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(e.to_string(), "it exists");
}

#[tokio::test]
async fn a_failed_open_and_unknown_requests() {
    let mut p = pair();
    let s = p.server.clone();
    let open = tokio::spawn(async move { s.open(shell()).await });
    drop(p.stream().await);
    assert_eq!(open.await.unwrap().unwrap_err().code, ErrorCode::Failed);
    // A node may not ask the server for anything.
    assert_eq!(
        p.node.call::<()>(mkdir()).await.unwrap_err().code,
        ErrorCode::Unsupported
    );
    let open = ControlMessage::StreamOpen {
        stream_id: 77,
        open: shell(),
    };
    let event = p.server.receive(WireFrame::Text(open.encode())).unwrap();
    assert!(event.is_none());
}

#[tokio::test]
async fn overrunning_the_window_is_a_protocol_error() {
    let mut p = pair();
    let s = p.server.clone();
    let open = tokio::spawn(async move { s.open(shell()).await.unwrap() });
    let s1 = p.stream().await;
    s1.opened(StreamInfo::default()).await;
    let _h = open.await.unwrap();
    // The first stream of a connection has id 1.
    let frame = |n: usize| {
        WireFrame::Binary(
            DataFrame {
                stream_id: 1,
                channel: CHANNEL_DATA,
                fin: false,
                payload: Bytes::from(vec![0; n]),
            }
            .encode(),
        )
    };
    assert!(p.server.receive(frame(STREAM_WINDOW as usize)).is_ok());
    assert_eq!(
        p.server.receive(frame(1)).unwrap_err(),
        ProtocolError::WindowExceeded(1)
    );
}

#[test]
fn handles_survive_reconnects() {
    let h = NodeHandle::new("n1", "box");
    assert!(h.conn().unwrap_err().message.contains("`box` is offline"));
    let conn = |caps: &[Capability]| {
        let (mux, _) = Mux::new(Role::Server);
        Arc::new(NodeConn::new(
            mux,
            NodeInfo {
                capabilities: caps.iter().copied().collect(),
                ..Default::default()
            },
        ))
    };
    let (a, b) = (conn(&[Capability::Files]), conn(&[]));
    assert!(h.attach(a.clone()).is_none());
    assert!(h.can(Capability::Files) && !h.can(Capability::Pty));
    assert!(Arc::ptr_eq(&h.attach(b.clone()).unwrap(), &a));
    assert!(
        !h.detach(&a),
        "a replaced connection does not unset the new one"
    );
    assert!(h.online().is_some());
    b.mux.close();
    assert!(h.online().is_none());
    assert!(h.detach(&b));
}
