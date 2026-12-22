//! Private chats (#278): sessions whose history is only ever kept in memory.
//!
//! What a session is follows from its id alone, so every layer (stores, usage ledger, hubs)
//! can tell without a lookup, even about a private session that is already gone.

/// Every private session's id starts with this, subagents and branches included.
pub const PRIVATE_SESSION_PREFIX: &str = "private_";

/// Whether `id` names a private (ephemeral) session.
pub fn is_private_session(id: &str) -> bool {
    id.starts_with(PRIVATE_SESSION_PREFIX)
}
