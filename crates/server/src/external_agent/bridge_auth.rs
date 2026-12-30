//! Capability-scoped credentials and in-flight cancellation tracking for Oort's internal
//! MCP bridge (#230).
//!
//! Raw bearer tokens are never stored in memory: [`BridgeAuthStore`] indexes [`BridgeGrant`]
//! records by `SHA-256(token)`.

use std::collections::BTreeMap;
use std::sync::Mutex;

use oort_storage::acp::{ExternalSessionControl, SessionControlTargetScope};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

/// Session spawn depth from which `create_session` and `stop_session` are withheld (#230).
/// Only top-level sessions (`spawn_depth == 0`) may create child sessions, which prevents
/// recursive fork bombs; child sessions (`spawn_depth >= 1`) keep `send_message` to answer
/// whoever wrote to them (#320).
pub const MAX_SESSION_SPAWN_DEPTH: u32 = 1;

/// Opt-in session-control capabilities carried by a [`BridgeGrant`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BridgeScopes {
    /// Read-only cross-session inspection (`list_sessions`, `read_session_messages`, `wait_session`).
    pub session_read: bool,
    /// Cross-session orchestration (`create_session`, `send_message`, `stop_session`).
    pub session_control: bool,
}

/// Target session isolation boundary for session-control tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TargetScope {
    /// Only sessions in the same `project_id` as the caller (default).
    #[default]
    SameProject,
    /// Any Oort session regardless of project.
    All,
}

impl From<SessionControlTargetScope> for TargetScope {
    fn from(value: SessionControlTargetScope) -> Self {
        match value {
            SessionControlTargetScope::SameProject => Self::SameProject,
            SessionControlTargetScope::All => Self::All,
        }
    }
}

/// Session metadata needed to construct a [`BridgeGrant`] when connecting an external agent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BridgeSessionContext {
    pub project_id: Option<String>,
    pub spawn_depth: u32,
}

/// Capability-scoped authorization grant attached to an internal MCP bridge token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BridgeGrant {
    pub session_id: String,
    pub project_id: Option<String>,
    pub scopes: BridgeScopes,
    pub target_scope: TargetScope,
    pub spawn_depth: u32,
}

impl BridgeGrant {
    /// Default grant with no session-control scopes (only baseline bridge tools).
    pub fn for_session(session_id: impl Into<String>) -> Self {
        Self {
            session_id: session_id.into(),
            project_id: None,
            scopes: BridgeScopes::default(),
            target_scope: TargetScope::SameProject,
            spawn_depth: 0,
        }
    }

    /// Builds a grant from an external agent's configured session-control options.
    /// [`MAX_SESSION_SPAWN_DEPTH`] is enforced by [`Self::can_manage_lifecycle`].
    pub fn from_options(
        session_id: impl Into<String>,
        project_id: Option<String>,
        spawn_depth: u32,
        policy: ExternalSessionControl,
        target_scope: SessionControlTargetScope,
    ) -> Self {
        let scopes = match policy {
            ExternalSessionControl::Off => BridgeScopes::default(),
            ExternalSessionControl::ReadOnly => BridgeScopes {
                session_read: true,
                session_control: false,
            },
            ExternalSessionControl::Control => BridgeScopes {
                session_read: true,
                session_control: true,
            },
        };
        Self {
            session_id: session_id.into(),
            project_id,
            scopes,
            target_scope: target_scope.into(),
            spawn_depth,
        }
    }

    /// Returns a copy with `session_read` and `session_control` stripped (used for legacy
    /// URL-token endpoints and remote `npx mcp-remote` transports).
    pub fn without_session_scopes(&self) -> Self {
        Self {
            scopes: BridgeScopes::default(),
            ..self.clone()
        }
    }

    /// Whether read-only session inspection tools are authorized.
    pub fn can_read_sessions(&self) -> bool {
        self.scopes.session_read || self.can_send_messages()
    }

    /// Whether `send_message` is authorized (at any spawn depth).
    pub fn can_send_messages(&self) -> bool {
        self.scopes.session_control
    }

    /// Whether `create_session` and `stop_session` are authorized: top-level sessions only.
    pub fn can_manage_lifecycle(&self) -> bool {
        self.scopes.session_control && self.spawn_depth < MAX_SESSION_SPAWN_DEPTH
    }
}

/// Computes `SHA-256(token)` for indexing bridge grants without storing raw bearer secrets.
pub fn hash_bridge_token(token: &str) -> [u8; 32] {
    let digest = Sha256::digest(token.as_bytes());
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

/// Canonical string key for a JSON-RPC request `id` (string or number).
pub fn rpc_id_key(id: &Value) -> String {
    serde_json::to_string(id).unwrap_or_else(|_| "null".into())
}

/// Thread-safe registry of hashed bridge tokens and in-flight JSON-RPC cancellation tokens.
#[derive(Default)]
pub struct BridgeAuthStore {
    tokens: Mutex<BTreeMap<[u8; 32], BridgeGrant>>,
    inflight: Mutex<BTreeMap<(String, String), CancellationToken>>,
}

impl BridgeAuthStore {
    /// Mints a fresh 148-bit random token for `grant`, revoking any previous token issued for
    /// the same session.
    pub fn mint(&self, grant: BridgeGrant) -> String {
        // Two v7 UUIDs: 148 random bits.
        let token = format!(
            "{}{}",
            uuid::Uuid::now_v7().simple(),
            uuid::Uuid::now_v7().simple()
        );
        let hash = hash_bridge_token(&token);
        let mut tokens = self.tokens.lock().unwrap_or_else(|e| e.into_inner());
        tokens.retain(|_, existing| existing.session_id != grant.session_id);
        tokens.insert(hash, grant);
        token
    }

    /// Resolves a raw bearer token to its [`BridgeGrant`].
    pub fn lookup(&self, token: &str) -> Option<BridgeGrant> {
        let hash = hash_bridge_token(token);
        self.tokens
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&hash)
            .cloned()
    }

    /// Revokes all bridge tokens and cancels all in-flight calls belonging to `session_id`.
    pub fn revoke_session(&self, session_id: &str) {
        self.tokens
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|_, g| g.session_id != session_id);
        let mut inflight = self.inflight.lock().unwrap_or_else(|e| e.into_inner());
        let keys: Vec<(String, String)> = inflight
            .keys()
            .filter(|(sid, _)| sid == session_id)
            .cloned()
            .collect();
        for key in keys {
            if let Some(cancel) = inflight.remove(&key) {
                cancel.cancel();
            }
        }
    }

    /// Registers an in-flight JSON-RPC call and returns its [`CancellationToken`] + RAII guard.
    pub fn register_call(&self, session_id: &str, rpc_id: &Value) -> (String, CancellationToken) {
        let key = rpc_id_key(rpc_id);
        let token = CancellationToken::new();
        let mut inflight = self.inflight.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(prev) = inflight.insert((session_id.to_string(), key.clone()), token.clone()) {
            prev.cancel();
        }
        (key, token)
    }

    /// Removes a completed JSON-RPC call from the in-flight map.
    pub fn finish_call(&self, session_id: &str, rpc_key: &str) {
        self.inflight
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&(session_id.to_string(), rpc_key.to_string()));
    }

    /// Cancels an in-flight JSON-RPC call matching `(session_id, rpc_id)`.
    pub fn cancel_call(&self, session_id: &str, rpc_id: &Value) -> bool {
        let key = rpc_id_key(rpc_id);
        let inflight = self.inflight.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(cancel) = inflight.get(&(session_id.to_string(), key)) {
            cancel.cancel();
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn mint_hashes_token_and_enforces_max_spawn_depth() {
        let store = BridgeAuthStore::default();
        let grant = BridgeGrant::from_options(
            "child-1",
            Some("proj-a".into()),
            MAX_SESSION_SPAWN_DEPTH,
            ExternalSessionControl::Control,
            SessionControlTargetScope::SameProject,
        );
        assert!(grant.can_read_sessions());
        assert!(grant.can_send_messages());
        assert!(!grant.can_manage_lifecycle());

        let token = store.mint(grant);
        let resolved = store.lookup(&token).expect("valid token");
        assert_eq!(resolved.session_id, "child-1");
        assert!(resolved.can_send_messages());
        assert!(!resolved.can_manage_lifecycle());
        assert!(store.lookup("wrong-token").is_none());

        // Minting again for the same session replaces the old token.
        let token2 = store.mint(BridgeGrant::for_session("child-1"));
        assert!(store.lookup(&token).is_none());
        assert!(store.lookup(&token2).is_some());
    }

    #[test]
    fn grant_capabilities_follow_policy_and_spawn_depth() {
        use ExternalSessionControl::{Control, Off, ReadOnly};
        // (policy, spawn depth) → (read, send, lifecycle)
        for (policy, depth, want) in [
            (Off, 0, (false, false, false)),
            (ReadOnly, 0, (true, false, false)),
            (ReadOnly, 1, (true, false, false)),
            (Control, 0, (true, true, true)),
            (Control, 1, (true, true, false)),
            (Control, 5, (true, true, false)),
        ] {
            let grant = BridgeGrant::from_options(
                "s",
                None,
                depth,
                policy,
                SessionControlTargetScope::SameProject,
            );
            let caps = |g: &BridgeGrant| {
                (
                    g.can_read_sessions(),
                    g.can_send_messages(),
                    g.can_manage_lifecycle(),
                )
            };
            assert_eq!(caps(&grant), want, "{policy:?} at depth {depth}");
            // The legacy URL-token endpoint never gets any of them.
            assert_eq!(caps(&grant.without_session_scopes()), (false, false, false));
        }
    }

    #[test]
    fn inflight_cancellation_cancels_matching_rpc_id() {
        let store = BridgeAuthStore::default();
        let (key, cancel) = store.register_call("s1", &json!(42));
        assert!(!cancel.is_cancelled());
        assert!(!store.cancel_call("s1", &json!(99)));
        assert!(!store.cancel_call("s2", &json!(42)));
        assert!(store.cancel_call("s1", &json!(42)));
        assert!(cancel.is_cancelled());
        store.finish_call("s1", &key);
        assert!(!store.cancel_call("s1", &json!(42)));
    }
}
