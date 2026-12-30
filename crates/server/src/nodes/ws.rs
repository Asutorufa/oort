//! `GET /api/nodes/ws`: the socket a node dials and keeps open.

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::response::Response;
use futures_util::{SinkExt, StreamExt};
use oort_agent::StoreError;
use oort_node_proto::client::{Event, Mux, NodeConn, NodeHandle, Outbox, Role, WireFrame};
use oort_node_proto::{
    Auth, ControlMessage, GoodbyeReason, Hello, HelloAck, HelloReject, Incoming, MAX_MESSAGE_BYTES,
    PROTOCOL_VERSION, RejectCode,
};
use tokio_util::sync::CancellationToken;

use super::{NodeHub, about, goodbye, hash};
use crate::manager::SessionManager;

const HELLO_TIMEOUT: Duration = Duration::from_secs(10);
const HEARTBEAT: Duration = Duration::from_secs(20);
/// How long a sent message may wait for the network.
const SEND_TIMEOUT: Duration = Duration::from_secs(60);
/// Beats between two updates of `last_seen_at`.
const TOUCH_EVERY: u64 = 3;

pub async fn connect(State(m): State<Arc<SessionManager>>, upgrade: WebSocketUpgrade) -> Response {
    let hub = m.registry().nodes.clone();
    let closing = m.closing();
    upgrade
        .max_message_size(MAX_MESSAGE_BYTES)
        .max_frame_size(MAX_MESSAGE_BYTES)
        .on_upgrade(move |socket| serve(socket, hub, closing))
}

async fn serve(mut socket: WebSocket, hub: Arc<NodeHub>, closing: CancellationToken) {
    let hello = tokio::select! {
        () = closing.cancelled() => return,
        h = tokio::time::timeout(HELLO_TIMEOUT, hello(&mut socket)) => match h {
            Ok(Some(h)) => h,
            _ => return,
        },
    };
    let admitted = match hub.admit(hello).await {
        Ok(a) => a,
        Err(r) => {
            tracing::info!(reason = %r.message, "refused a remote node");
            let _ = send(&mut socket, &ControlMessage::HelloReject(r)).await;
            let _ = socket.close().await;
            return;
        }
    };
    let Admitted {
        ack,
        node,
        conn,
        outbox,
    } = admitted;
    // First, so that it precedes whatever was queued since the node is attached.
    if send(&mut socket, &ControlMessage::HelloAck(ack)).await {
        tracing::info!(node = %node.name(), id = %node.id, "remote node connected");
        let why = run(socket, &hub, &node, &conn, outbox, closing).await;
        tracing::info!(node = %node.name(), id = %node.id, why, "remote node disconnected");
    }
    conn.mux.close();
    if node.detach(&conn) {
        let _ = hub.store.touch_remote_node(&node.id).await;
    }
}

async fn send(socket: &mut WebSocket, m: &ControlMessage) -> bool {
    socket.send(Message::Text(m.encode().into())).await.is_ok()
}

async fn hello(socket: &mut WebSocket) -> Option<Hello> {
    loop {
        match socket.recv().await? {
            Ok(Message::Text(t)) => {
                return match ControlMessage::decode(&t) {
                    Incoming::Known(m) => match *m {
                        ControlMessage::Hello(h) => Some(h),
                        _ => None,
                    },
                    _ => None,
                };
            }
            Ok(Message::Ping(_) | Message::Pong(_)) => {}
            _ => return None,
        }
    }
}

struct Admitted {
    ack: HelloAck,
    node: Arc<NodeHandle>,
    conn: Arc<NodeConn>,
    outbox: Outbox,
}

impl NodeHub {
    /// Checks who connects and makes it the node's only connection.
    async fn admit(&self, hello: Hello) -> Result<Admitted, HelloReject> {
        let reject = |code, message: &str| HelloReject {
            code,
            message: message.into(),
        };
        if hello.protocol != PROTOCOL_VERSION {
            return Err(reject(
                RejectCode::Incompatible,
                &format!(
                    "this server speaks node protocol {PROTOCOL_VERSION}, the node {}; use the \
                     oort-node of the same release",
                    hello.protocol
                ),
            ));
        }
        let info = hello.info;
        let _pairing = self.pairing.lock().await;
        let (found, node_token) = match hello.auth {
            Auth::Enroll { token } => {
                let own = format!("oort_node_{}", oort_mcp::oauth::random_token(32));
                let suggested = super::api::clean_name(&info.name).unwrap_or("node".into());
                let found = self
                    .store
                    .redeem_node_enrollment(&hash(&token), &hash(&own), &suggested, about(&info))
                    .await;
                (found, Some(own))
            }
            Auth::Node { node_id, token } => {
                let found = self
                    .store
                    .authenticate_remote_node(&node_id, &hash(&token), about(&info))
                    .await;
                (found, None)
            }
        };
        let saved = found.map_err(|e| match e {
            StoreError::NotFound(_) if node_token.is_some() => reject(
                RejectCode::Unauthorized,
                "the enrollment token is unknown, expired or already used",
            ),
            StoreError::NotFound(_) => reject(
                RejectCode::Unauthorized,
                "this node was revoked or deleted; pair it again with a new token",
            ),
            e => {
                tracing::error!(error = %e, "checking a remote node failed");
                reject(RejectCode::Unavailable, "internal error, try again later")
            }
        })?;
        let node = self.handle(&saved);
        let (mux, outbox) = Mux::new(Role::Server);
        let conn = Arc::new(NodeConn::new(mux, info));
        if let Some(old) = node.attach(conn.clone()) {
            goodbye(&old, GoodbyeReason::Replaced);
        }
        Ok(Admitted {
            ack: HelloAck {
                node_id: saved.id,
                name: saved.name,
                node_token,
                heartbeat_secs: HEARTBEAT.as_secs(),
            },
            node,
            conn,
            outbox,
        })
    }
}

/// Moves messages until the connection ends; why it did.
async fn run(
    socket: WebSocket,
    hub: &NodeHub,
    node: &NodeHandle,
    conn: &Arc<NodeConn>,
    mut outbox: Outbox,
    closing: CancellationToken,
) -> &'static str {
    let (mut sink, mut source) = socket.split();
    // On its own, so that a slow network never keeps the server from reading.
    let writer = async {
        while let Some(f) = outbox.next().await {
            let m = match f {
                WireFrame::Text(t) => Message::Text(t.into()),
                WireFrame::Binary(b) => Message::Binary(b),
            };
            match tokio::time::timeout(SEND_TIMEOUT, sink.send(m)).await {
                Ok(Ok(())) => {}
                _ => return "sending failed",
            }
        }
        let _ = tokio::time::timeout(Duration::from_secs(2), sink.close()).await;
        "closed by the server"
    };
    let reader = async {
        let mut beat = tokio::time::interval(HEARTBEAT);
        let (mut nonce, mut sent, mut heard) = (0u64, Instant::now(), Instant::now());
        let mut stopping = false;
        loop {
            let frame = tokio::select! {
                () = closing.cancelled(), if !stopping => {
                    stopping = true;
                    goodbye(conn, GoodbyeReason::Shutdown);
                    continue;
                }
                _ = beat.tick() => {
                    if heard.elapsed() > HEARTBEAT * 3 {
                        return "the node went silent";
                    }
                    nonce += 1;
                    sent = Instant::now();
                    conn.mux.send(&ControlMessage::Ping { nonce });
                    if nonce.is_multiple_of(TOUCH_EVERY) {
                        let _ = hub.store.touch_remote_node(&node.id).await;
                    }
                    continue;
                }
                m = source.next() => match m {
                    Some(Ok(Message::Text(t))) => WireFrame::Text(t.to_string()),
                    Some(Ok(Message::Binary(b))) => WireFrame::Binary(b),
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                    Some(Ok(Message::Close(_))) | None => return "the node closed the connection",
                    Some(Err(_)) => return "the connection was lost",
                },
            };
            heard = Instant::now();
            match conn.mux.receive(frame) {
                Ok(Some(Event::Pong(n))) if n == nonce => conn.set_latency(sent.elapsed()),
                Ok(_) => {}
                Err(e) => {
                    tracing::warn!(node = %node.name(), error = %e, "protocol error");
                    return "protocol error";
                }
            }
        }
    };
    tokio::select! {
        why = writer => why,
        why = reader => why,
    }
}
