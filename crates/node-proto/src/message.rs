use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Capabilities, RpcCall, StreamControl, StreamExit, StreamInfo, StreamOpen};

/// One text WebSocket message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ControlMessage {
    /// Node → server, first message.
    Hello(Hello),
    /// Server → node: accepted.
    HelloAck(HelloAck),
    /// Server → node: refused; the connection is closed.
    HelloReject(HelloReject),
    /// Server → node: this connection is over, and reconnecting by itself would be wrong.
    Goodbye {
        reason: GoodbyeReason,
    },
    RpcRequest {
        id: u64,
        call: RpcCall,
    },
    RpcResponse {
        id: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<RemoteError>,
    },
    /// Nobody waits for the answer to this request any more.
    RpcCancel {
        id: u64,
    },
    StreamOpen {
        stream_id: u32,
        open: StreamOpen,
    },
    /// Node → server: the file is open or the process runs.
    StreamOpened {
        stream_id: u32,
        info: StreamInfo,
    },
    StreamControl {
        stream_id: u32,
        control: StreamControl,
    },
    /// The receiver of `channel` consumed `bytes` more bytes.
    StreamWindow {
        stream_id: u32,
        channel: u8,
        bytes: u32,
    },
    /// From the node: the stream ended. From the server: abandon it (a process is killed, a
    /// partial upload removed).
    StreamClose {
        stream_id: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exit: Option<StreamExit>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<RemoteError>,
    },
    Ping {
        nonce: u64,
    },
    Pong {
        nonce: u64,
    },
}

/// A received text message, which may be from a newer peer.
#[derive(Debug, Clone, PartialEq)]
pub enum Incoming {
    Known(Box<ControlMessage>),
    /// An RPC method this version does not have: answer [`ErrorCode::Unsupported`].
    UnknownRpc(u64),
    /// A stream kind this version does not have: close it with [`ErrorCode::Unsupported`].
    UnknownStream(u32),
    /// Anything else: ignore it.
    Unknown,
}

impl ControlMessage {
    pub fn encode(&self) -> String {
        serde_json::to_string(self).expect("control messages have string keys")
    }

    pub fn decode(text: &str) -> Incoming {
        if let Ok(m) = serde_json::from_str(text) {
            return Incoming::Known(Box::new(m));
        }
        let Ok(v) = serde_json::from_str::<Value>(text) else {
            return Incoming::Unknown;
        };
        match v.get("type").and_then(Value::as_str) {
            Some("rpc_request") => v
                .get("id")
                .and_then(Value::as_u64)
                .map_or(Incoming::Unknown, Incoming::UnknownRpc),
            Some("stream_open") => v
                .get("stream_id")
                .and_then(Value::as_u64)
                .and_then(|id| u32::try_from(id).ok())
                .map_or(Incoming::Unknown, Incoming::UnknownStream),
            _ => Incoming::Unknown,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    pub protocol: u32,
    pub auth: Auth,
    pub info: NodeInfo,
}

/// How a node proves who it is. Sent inside the (TLS-protected) socket, never in the URL, where
/// proxies would log it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Auth {
    /// A one-time enrollment token; the answer carries the node's own token.
    Enroll {
        token: String,
    },
    Node {
        node_id: String,
        token: String,
    },
}

impl std::fmt::Debug for Auth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Enroll { .. } => f.write_str("Enroll"),
            Self::Node { node_id, .. } => write!(f, "Node({node_id})"),
        }
    }
}

/// What a node says about itself.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeInfo {
    /// Suggested display name (the host name).
    pub name: String,
    /// `linux`, `macos`, `windows`, …
    pub os: String,
    pub arch: String,
    /// Version of the agent.
    pub version: String,
    pub capabilities: Capabilities,
    /// Canonical directories the node exposes; everything else is refused by the node.
    pub declared_roots: Vec<String>,
    /// Where browsing starts and what a new session suggests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_path: Option<String>,
    #[serde(default)]
    pub read_only: bool,
    /// The server as the node reaches it (`https://oort.example`), for programs on the node that
    /// call back.
    #[serde(default)]
    pub server_url: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelloAck {
    pub node_id: String,
    pub name: String,
    /// The persistent token, after an enrollment only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_token: Option<String>,
    /// The server pings this often; a node that hears nothing for three intervals reconnects.
    pub heartbeat_secs: u64,
}

impl std::fmt::Debug for HelloAck {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HelloAck")
            .field("node_id", &self.node_id)
            .field("name", &self.name)
            .field("enrolled", &self.node_token.is_some())
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelloReject {
    pub code: RejectCode,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RejectCode {
    /// Unknown, expired, used or revoked token: trying again cannot help.
    Unauthorized,
    /// The protocol versions do not match.
    Incompatible,
    /// Something went wrong on the server; try again later.
    #[serde(other)]
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoodbyeReason {
    /// The same identity connected again.
    Replaced,
    /// The token was revoked or the node deleted.
    Revoked,
    /// The server is going away; reconnect.
    #[serde(other)]
    Shutdown,
}

/// Why the node did not do something.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[error("{message}")]
pub struct RemoteError {
    pub code: ErrorCode,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    InvalidArguments,
    /// Outside the declared roots or the workspace root, or refused by `--read-only`.
    Denied,
    NotFound,
    AlreadyExists,
    /// The node lacks the capability, or is too old to know the request.
    Unsupported,
    Cancelled,
    /// The node is not connected, or the connection was lost midway.
    Offline,
    #[serde(other)]
    Failed,
}

impl RemoteError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub fn failed(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Failed, message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_messages_round_trip() {
        let messages = [
            ControlMessage::Hello(Hello {
                protocol: 1,
                auth: Auth::Node {
                    node_id: "n1".into(),
                    token: "t".into(),
                },
                info: NodeInfo {
                    name: "box".into(),
                    declared_roots: vec!["/srv".into()],
                    ..Default::default()
                },
            }),
            ControlMessage::RpcRequest {
                id: 1 << 40,
                call: RpcCall::ListFiles {
                    root: "/srv".into(),
                    path: ".".into(),
                    limit: 10,
                },
            },
            ControlMessage::RpcResponse {
                id: 1,
                result: None,
                error: Some(RemoteError::new(ErrorCode::Denied, "no")),
            },
            ControlMessage::StreamOpen {
                stream_id: 3,
                open: StreamOpen::ReadFile {
                    root: "/srv".into(),
                    path: "a".into(),
                    max_bytes: None,
                    for_write: false,
                },
            },
            ControlMessage::Goodbye {
                reason: GoodbyeReason::Replaced,
            },
        ];
        for m in messages {
            assert_eq!(
                ControlMessage::decode(&m.encode()),
                Incoming::Known(Box::new(m.clone())),
                "{}",
                m.encode()
            );
        }
    }

    #[test]
    fn requests_of_a_newer_server_can_be_refused() {
        assert_eq!(
            ControlMessage::decode(
                r#"{"type":"rpc_request","id":9,"call":{"method":"teleport","params":{}}}"#
            ),
            Incoming::UnknownRpc(9)
        );
        assert_eq!(
            ControlMessage::decode(
                r#"{"type":"stream_open","stream_id":4,"open":{"kind":"camera"}}"#
            ),
            Incoming::UnknownStream(4)
        );
        assert_eq!(
            ControlMessage::decode(r#"{"type":"news"}"#),
            Incoming::Unknown
        );
        assert_eq!(ControlMessage::decode("{"), Incoming::Unknown);
        let e: RemoteError = serde_json::from_str(r#"{"code":"melted","message":"m"}"#).unwrap();
        assert_eq!(e.code, ErrorCode::Failed);
    }

    #[test]
    fn debug_output_has_no_tokens() {
        let auth = Auth::Enroll {
            token: "s3cret".into(),
        };
        let ack = HelloAck {
            node_id: "n".into(),
            name: "n".into(),
            node_token: Some("s3cret".into()),
            heartbeat_secs: 1,
        };
        assert!(!format!("{auth:?} {ack:?}").contains("s3cret"));
    }
}
