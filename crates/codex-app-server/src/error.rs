use serde_json::Value;

/// Errors returned by [`crate::CodexClient`] and its stdio transport.
#[derive(Debug, thiserror::Error)]
pub enum CodexError {
    #[error("failed to spawn codex app-server `{command}`: {source}")]
    Spawn {
        command: String,
        #[source]
        source: std::io::Error,
    },
    #[error("codex app-server I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("codex app-server JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("codex app-server RPC error ({code}): {message}")]
    Rpc {
        code: i64,
        message: String,
        data: Option<Value>,
    },
    #[error("codex app-server connection closed")]
    Closed,
    #[error("codex app-server timed out waiting for `{operation}`")]
    Timeout { operation: String },
    #[error("codex app-server protocol error: {0}")]
    Protocol(String),
    #[error("codex app-server exited during startup: {message}")]
    Agent { message: String, stderr: String },
}

impl CodexError {
    /// `-32001`: server overloaded; retry later with bounded backoff.
    pub fn is_overloaded(&self) -> bool {
        matches!(self, Self::Rpc { code: -32001, .. })
    }

    /// `-32600` with `data.reason == "serverShuttingDown"`.
    pub fn is_shutting_down(&self) -> bool {
        matches!(
            self,
            Self::Rpc {
                code: -32600,
                data: Some(data),
                ..
            } if data.get("reason").and_then(Value::as_str) == Some("serverShuttingDown")
        )
    }

    /// Whether the RPC error indicates missing or expired authentication.
    pub fn is_auth_required(&self) -> bool {
        match self {
            Self::Rpc { code, message, .. } => {
                *code == -32000
                    || message.to_ascii_lowercase().contains("auth")
                    || message.to_ascii_lowercase().contains("login")
                    || message.to_ascii_lowercase().contains("unauthorized")
            }
            _ => false,
        }
    }
}
