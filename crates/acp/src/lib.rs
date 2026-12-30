//! `oort-acp`: an [Agent Client Protocol](https://agentclientprotocol.com) v1 client.
//!
//! Oort acts as a standard ACP client (like an editor): it starts or connects to an external
//! coding agent (Codex `codex-acp`, Claude Code `claude-agent-acp`, `agy acp`, …), opens
//! sessions in a workspace, sends prompts, and receives streamed `session/update`s and
//! permission requests. Authentication stays with each agent's own CLI; this crate never sees
//! third-party credentials beyond the environment variables the user configures.
//!
//! The protocol types and the JSON-RPC connection come from the official
//! [`agent_client_protocol`] crate ([`protocol`] re-exports its v1 schema); this crate adds
//! Oort's transports (a sandboxed local process, SSH, WebSocket, Streamable HTTP) and a small
//! client API over them.

pub mod client;
pub mod protocol;
pub mod requests;
pub mod transport;

pub use client::{
    AcpClient, AcpEvent, ClientOffer, Connected, ElicitationRequest, PermissionRequest,
    SteerOutcome, connect, connect_with, is_auth_required, steering_supported,
};
pub use oort_node_proto::client::StdioSpec;
pub use transport::{ProcessSpec, RemoteSpec, StderrLog, TransportSpec};

/// A JSON-RPC error the agent answered with.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize, thiserror::Error)]
#[error("JSON-RPC error {code}: {message}")]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
}

#[derive(Debug, thiserror::Error)]
pub enum AcpError {
    #[error("transport: {0}")]
    Transport(String),
    #[error("timed out: {0}")]
    Timeout(String),
    #[error("agent connection closed")]
    Closed,
    #[error("protocol: {0}")]
    Protocol(String),
    #[error(transparent)]
    Rpc(#[from] RpcError),
    /// An error together with the agent's last stderr lines.
    #[error("{message}\n--- agent stderr ---\n{stderr}")]
    Agent { message: String, stderr: String },
}

/// Expands `${NAME}` references, and a whole value of the form `env:NAME`, from `lookup`.
/// Unknown variables expand to an empty string; `$${` escapes a literal `${`.
pub fn interpolate(value: &str, lookup: impl Fn(&str) -> Option<String>) -> String {
    if let Some(name) = value.strip_prefix("env:")
        && !name.is_empty()
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return lookup(name).unwrap_or_default();
    }
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(pos) = rest.find("${") {
        if rest[..pos].ends_with('$') {
            out.push_str(&rest[..pos - 1]);
            out.push_str("${");
            rest = &rest[pos + 2..];
            continue;
        }
        out.push_str(&rest[..pos]);
        let after = &rest[pos + 2..];
        match after.find('}') {
            Some(end) => {
                out.push_str(&lookup(&after[..end]).unwrap_or_default());
                rest = &after[end + 1..];
            }
            None => {
                out.push_str(&rest[pos..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

/// Whether a value only references the host environment (and so is safe to show unmasked).
pub fn is_reference(value: &str) -> bool {
    let v = value.trim();
    (v.starts_with("${") && v.ends_with('}') && v.matches("${").count() == 1)
        || (v.starts_with("env:") && v.len() > 4)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(name: &str) -> Option<String> {
        match name {
            "KEY" => Some("secret".into()),
            "HOME" => Some("/home/u".into()),
            _ => None,
        }
    }

    #[test]
    fn interpolates_references() {
        assert_eq!(interpolate("${KEY}", env), "secret");
        assert_eq!(interpolate("env:KEY", env), "secret");
        assert_eq!(interpolate("Bearer ${KEY}!", env), "Bearer secret!");
        assert_eq!(interpolate("${HOME}/x:${NOPE}", env), "/home/u/x:");
        assert_eq!(interpolate("plain", env), "plain");
        assert_eq!(interpolate("$${KEY}", env), "${KEY}");
        assert_eq!(interpolate("${KEY", env), "${KEY");
    }

    #[test]
    fn recognizes_references() {
        assert!(is_reference("${OPENAI_API_KEY}"));
        assert!(is_reference("env:OPENAI_API_KEY"));
        assert!(!is_reference("sk-123"));
        assert!(!is_reference("Bearer ${X}"));
    }
}
