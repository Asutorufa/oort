//! When a bot may write to a chat first (#293).
//!
//! Everything here is decided from stored facts, without a model: the server asks before it
//! spends a token on what to say, and again right before it sends.

pub mod clock;
pub mod dream;
mod gate;
pub mod heartbeat;
pub mod prompt;
pub mod when;

pub use gate::{ACTIVE_FOR, Block, Facts, Reason, check, unanswered, validate};
