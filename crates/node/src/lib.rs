//! `oort-node` connects this machine to an Oort server, so that chats there can work in its
//! directories: through NAT, without SSH, over one outgoing WebSocket.
//!
//! The node decides what it exposes. Only the directories given with `--root` (or the current
//! one) can be used, `--read-only` allows no change at all, and `--no-exec` no programs.

pub mod cli;
mod config;
mod connection;
mod files;
mod git;
mod process;
mod pty;
mod roots;
mod rpc;
mod serve;
mod service;
mod status;
#[cfg(test)]
mod tests;
mod tls;

/// One line of progress on stderr.
fn log(m: impl std::fmt::Display) {
    eprintln!("oort-node: {m}");
}
