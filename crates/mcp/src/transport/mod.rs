//! Transports: how JSON-RPC messages reach an MCP server.

mod http;
mod stdio;

pub use http::{HttpServerConfig, StaticToken, StreamableHttpTransport, TokenProvider};
pub use stdio::{StdioServerConfig, StdioTransport};

use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use serde_json::{Value, json};
use thiserror::Error;

use crate::protocol::{self, RpcError};

/// Transport-level failures (as opposed to tool or JSON-RPC errors).
#[derive(Debug, Clone, Error)]
pub enum TransportError {
    #[error("request timed out")]
    Timeout,
    /// The connection is gone (process exited, stream closed, session expired).
    #[error("disconnected: {0}")]
    Disconnected(String),
    #[error("unauthorized")]
    Unauthorized,
    #[error("HTTP {status}: {body}")]
    Http { status: u16, body: String },
    /// The peer sent something that is not valid MCP / JSON-RPC.
    #[error("protocol error: {0}")]
    Protocol(String),
    #[error("I/O error: {0}")]
    Io(String),
}

impl TransportError {
    /// Short stable label for logs and metrics.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Timeout => "timeout",
            Self::Disconnected(_) => "disconnected",
            Self::Unauthorized => "unauthorized",
            Self::Http { .. } => "http",
            Self::Protocol(_) => "protocol",
            Self::Io(_) => "io",
        }
    }
}

/// A bidirectional JSON-RPC channel to one MCP server.
///
/// Request ids are allocated by the caller ([`crate::McpClient`]) so it can reference them in
/// `notifications/cancelled`. Dropping a pending `request` future must release its resources.
#[async_trait]
pub trait McpTransport: Send + Sync {
    /// Sends request `id` and waits for its response.
    async fn request(
        &self,
        id: u64,
        method: &str,
        params: Option<Value>,
    ) -> Result<Result<Value, RpcError>, TransportError>;

    /// Sends a notification (no response).
    async fn notify(&self, method: &str, params: Option<Value>) -> Result<(), TransportError>;

    /// Installs what answers server-initiated requests and receives server notifications.
    /// Without one, `ping` is answered and everything else is unsupported.
    fn set_handler(&self, _handler: Arc<dyn ServerHandler>) {}

    /// Private temp directory (`TMPDIR`) created for a local stdio server, if any.
    fn temp_dir(&self) -> Option<&std::path::Path> {
        None
    }

    /// Gracefully shuts the connection down (terminates subprocesses, ends HTTP sessions).
    async fn close(&self);
}

/// The client side of server-initiated traffic.
#[async_trait]
pub trait ServerHandler: Send + Sync {
    /// Answers request `method`. `origin` is the id of this client's request on whose response
    /// stream it arrived, when the transport knows it (Streamable HTTP). It may take long (a
    /// question to the user): transports run it without blocking their reader.
    async fn on_request(
        &self,
        origin: Option<u64>,
        method: &str,
        params: Value,
    ) -> Result<Value, RpcError>;

    /// A server notification (`notifications/...`).
    fn on_notification(&self, method: &str, params: Value);
}

/// A transport's slot for its [`ServerHandler`].
#[derive(Clone, Default)]
pub(crate) struct HandlerSlot(Arc<RwLock<Option<Arc<dyn ServerHandler>>>>);

impl HandlerSlot {
    pub(crate) fn set(&self, h: Arc<dyn ServerHandler>) {
        *self.0.write().unwrap_or_else(|e| e.into_inner()) = Some(h);
    }

    fn get(&self) -> Option<Arc<dyn ServerHandler>> {
        self.0.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// The full JSON-RPC response to server request `id`.
    pub(crate) async fn answer(
        &self,
        origin: Option<u64>,
        id: &Value,
        method: &str,
        params: Value,
    ) -> Value {
        let result = match self.get() {
            Some(h) => h.on_request(origin, method, params).await,
            None if method == "ping" => Ok(json!({})),
            None => Err(RpcError::new(
                RpcError::METHOD_NOT_FOUND,
                format!("unsupported method: {method}"),
            )),
        };
        protocol::response(id, result)
    }

    pub(crate) fn notify(&self, method: &str, params: Value) {
        if let Some(h) = self.get() {
            h.on_notification(method, params);
        }
    }
}
