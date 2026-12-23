//! Tool approval reviewers: optional fallbacks that judge one tool call when the deterministic
//! approval rules say nothing about it.
//!
//! [`ToolApprovalReviewer`] is the interface, with a chat model ([`ChatModelReviewer`]) and a
//! judgement API behind it; [`local`] is the classifier that runs on this machine. Which one is
//! used, and what its verdict does, is up to the server.

pub mod local;
mod review;

pub use review::*;
