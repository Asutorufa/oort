//! How Oort talks to IM channels (#98, #282), without knowing about sessions: the messages and
//! events of the protocol, the adapter contract and its two implementations, and the rules a
//! channel is stored with. What to say, and what a chat may do, is `oort-server`'s part.
//!
//! - [`adapter`]: messages out, the [`adapter::ChannelAdapter`] contract, capabilities and kinds,
//!   and the built-in `loopback`; [`process`] is the adapter of plugin channels.
//! - [`event`]: what channels report. [`files`]: attachments and the staging folder.
//! - [`rules`] and [`scope`]: which notices a channel gets, and who may talk to it.
//! - [`chunk`] splits long texts; [`recent`] remembers which session a message belonged to.

pub mod adapter;
pub mod chunk;
pub mod event;
pub mod files;
pub mod process;
pub mod recent;
pub mod rules;
pub mod scope;

#[cfg(test)]
mod tests;

fn new_id() -> String {
    uuid::Uuid::now_v7().to_string()
}

/// Unix milliseconds.
fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default()
}

/// The first `max` characters, trimmed, with `…` when there was more.
pub fn clip(s: &str, max: usize) -> String {
    let s = s.trim();
    match s.char_indices().nth(max) {
        Some((i, _)) => format!("{}…", s[..i].trim_end()),
        None => s.to_string(),
    }
}
