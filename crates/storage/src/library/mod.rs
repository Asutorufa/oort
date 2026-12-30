//! Persistent Notes & Artifacts Library storage (#318).

mod items;
mod notebooks;
mod patch;
mod types;

#[cfg(test)]
mod tests;

use std::time::{SystemTime, UNIX_EPOCH};

pub use items::LibraryItemStore;
pub use notebooks::LibraryNotebookStore;
pub use patch::{PatchError, apply_patches_atomic};
pub use types::*;

/// Everything the Library persists (#318).
pub trait LibraryStore: LibraryNotebookStore + LibraryItemStore {}

impl<T: LibraryNotebookStore + LibraryItemStore> LibraryStore for T {}

#[derive(Debug, thiserror::Error)]
pub enum LibraryError {
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Conflict(String),
    #[error(transparent)]
    Patch(#[from] PatchError),
    #[error("library storage error: {0}")]
    Storage(String),
}

pub(crate) fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub(crate) fn new_id(prefix: &str) -> String {
    format!("{prefix}_{}", uuid::Uuid::now_v7().simple())
}

pub(crate) fn db_err(e: sqlx::Error) -> LibraryError {
    LibraryError::Storage(e.to_string())
}
