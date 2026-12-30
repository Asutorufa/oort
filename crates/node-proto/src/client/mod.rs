//! The connection as both ends use it: RPC calls and byte streams over one ordered,
//! message-based transport, and the server's long-lived [`NodeHandle`].

mod handle;
mod mux;
mod stdio;
mod stream;
#[cfg(test)]
mod tests;

pub use handle::{NodeConn, NodeHandle, RPC_TIMEOUT};
pub use mux::{Event, IncomingRpc, Mux, Outbox, ProtocolError, Role, WireFrame};
pub use stdio::StdioSpec;
pub use stream::{
    HeldReader, IncomingStream, StreamControls, StreamHandle, StreamReader, StreamWriter,
};
