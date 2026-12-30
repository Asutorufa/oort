//! What a workspace backend does on the disk it runs on: resolving paths without leaving the
//! root, `glob`, `grep`, atomic writes, copies and killing process groups.
//!
//! The server uses it for local roots and `oort-node` for its declared roots, so both behave
//! the same. It knows nothing about tools, sessions or the network.

mod copy;
mod process;
mod resolve;
mod search;
mod write;

pub use copy::copy_recursive;
pub use process::kill_group;
pub use resolve::{resolve_existing, resolve_for_write};
pub use search::{GrepQuery, GrepResult, display_rel, glob, glob_matcher, grep, list_files};
pub use write::write_atomic;

/// Bytes of one file that are searched or indexed.
pub const MAX_FILE_INDEX_BYTES: u64 = 4 * 1024 * 1024;

/// Bytes of text one search returns.
pub const MAX_OUTPUT_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FsError {
    /// The request itself is wrong: it leaves the root, or a pattern does not parse.
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Failed(String),
    #[error("cancelled")]
    Cancelled,
}
