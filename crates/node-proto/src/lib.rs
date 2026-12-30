//! Wire protocol of reverse-connected remote nodes (#322).
//!
//! An `oort-node` dials `ws(s)://<server>/api/nodes/ws` and keeps that one WebSocket open. Text
//! frames carry JSON [`ControlMessage`]s (handshake, RPC, stream management, heartbeat); binary
//! frames carry raw stream bytes behind an 8-byte header ([`DataFrame`]), so PTY output, command
//! output and file contents are never base64-encoded.
//!
//! Only the server starts work: it sends RPC requests and opens streams, the node answers. Each
//! direction of each stream channel has a credit window ([`STREAM_WINDOW`]), so a slow consumer
//! of one stream neither stalls the others nor makes either side buffer without bound.
//!
//! The types here have no runtime dependency. The `client` feature adds the multiplexer both
//! ends use and the server's [`client::NodeHandle`].

mod capability;
#[cfg(feature = "client")]
pub mod client;
mod frame;
mod message;
mod rpc;
mod stream;

pub use capability::{Capabilities, Capability};
pub use frame::{CHANNEL_DATA, CHANNEL_STDERR, DataFrame, FRAME_HEADER_BYTES, FrameError};
pub use message::{
    Auth, ControlMessage, ErrorCode, GoodbyeReason, Hello, HelloAck, HelloReject, Incoming,
    NodeInfo, RejectCode, RemoteError,
};
pub use rpc::{DirEntry, DirListing, GrepOutput, ListedDir, ResolvedRoot, RpcCall};
pub use stream::{
    ProcessSpec, Program, PtySize, StreamControl, StreamExit, StreamInfo, StreamOpen,
};

/// Bumped when an older peer could not work with a newer one. Additions that a peer may ignore
/// or answer with [`ErrorCode::Unsupported`] do not need it.
pub const PROTOCOL_VERSION: u32 = 1;

/// Largest payload of one binary frame. Small, so that streams interleave.
pub const MAX_PAYLOAD_BYTES: usize = 32 * 1024;

/// Unconsumed bytes a sender may have in flight per stream channel and direction.
pub const STREAM_WINDOW: u32 = 1024 * 1024;

/// Largest WebSocket message either side accepts.
pub const MAX_MESSAGE_BYTES: usize = 16 * 1024 * 1024;

/// Path of the WebSocket endpoint on the server.
pub const WS_PATH: &str = "/api/nodes/ws";
