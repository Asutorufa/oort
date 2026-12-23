//! Proactive outreach (#293): bots that write to a chat first.
//!
//! - [`gate`] says from stored facts whether a bot may write to a chat now, and sends under the
//!   same check;
//! - [`api`] serves a bot's settings and what it did.
//!
//! The limits themselves are the `oort-proactive` crate; the way into the chat and its session is
//! [`crate::channels::proactive`].

pub mod api;
pub mod gate;

pub use api::routes;
