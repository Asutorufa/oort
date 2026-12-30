//! One established connection: moves messages and starts the work they ask for.

use std::sync::Arc;
use std::time::Duration;

use futures_util::{Sink, SinkExt, Stream, StreamExt};
use oort_node_proto::client::{Event, IncomingRpc, IncomingStream, Mux, Role, WireFrame};
use oort_node_proto::{GoodbyeReason, RemoteError, StreamOpen};
use tokio_tungstenite::tungstenite::{self, Message};

use crate::roots::Policy;
use crate::{files, process, rpc};

/// How a connection ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum End {
    Goodbye(GoodbyeReason),
    Lost(String),
}

/// Serves `socket` until it ends. `alive` is called for every sign of life of the server.
pub async fn run<S>(
    socket: S,
    policy: Arc<Policy>,
    heartbeat: Duration,
    mut alive: impl FnMut(),
) -> End
where
    S: Stream<Item = Result<Message, tungstenite::Error>> + Sink<Message> + Unpin + Send + 'static,
{
    let (mux, mut outbox) = Mux::new(Role::Node);
    let (mut sink, mut source) = socket.split();
    let writer = tokio::spawn(async move {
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
    let end = loop {
        let frame = match tokio::time::timeout(heartbeat * 3, source.next()).await {
            Err(_) => break End::Lost("the server went silent".into()),
            Ok(None) => break End::Lost("the server closed the connection".into()),
            Ok(Some(Err(e))) => break End::Lost(e.to_string()),
            Ok(Some(Ok(m))) => match m {
                Message::Text(t) => WireFrame::Text(t.to_string()),
                Message::Binary(b) => WireFrame::Binary(b),
                Message::Close(_) => break End::Lost("the server closed the connection".into()),
                _ => continue,
            },
        };
        alive();
        match mux.receive(frame) {
            Ok(None) => {}
            Ok(Some(Event::Rpc(r))) => {
                tokio::spawn(serve_rpc(policy.clone(), r));
            }
            Ok(Some(Event::Stream(s))) => {
                tokio::spawn(serve_stream(policy.clone(), s));
            }
            Ok(Some(Event::Goodbye(reason))) => break End::Goodbye(reason),
            Ok(Some(Event::Pong(_))) => {}
            Err(e) => break End::Lost(e.to_string()),
        }
    };
    // Cancels everything that still runs for this connection.
    mux.close();
    // A dead peer does not take the last bytes.
    if tokio::time::timeout(Duration::from_secs(2), writer)
        .await
        .is_err()
    {
        crate::log("gave up on sending the last messages");
    }
    end
}

async fn serve_rpc(policy: Arc<Policy>, mut request: IncomingRpc) {
    let (call, cancel) = (request.take_call(), request.cancelled.clone());
    let result = tokio::task::spawn_blocking(move || rpc::answer(&policy, call, &cancel))
        .await
        .unwrap_or_else(|e| Err(RemoteError::failed(e.to_string())));
    request.respond(result);
}

async fn serve_stream(policy: Arc<Policy>, stream: IncomingStream) {
    match stream.open.clone() {
        StreamOpen::ReadFile {
            root,
            path,
            max_bytes,
            for_write,
        } => files::read(&policy, &root, &path, max_bytes, for_write, stream).await,
        StreamOpen::WriteFile {
            root,
            path,
            size,
            overwrite,
        } => files::write(&policy, &root, &path, size, overwrite, stream).await,
        StreamOpen::Process(spec) => process::run(policy, spec, stream).await,
    }
}
