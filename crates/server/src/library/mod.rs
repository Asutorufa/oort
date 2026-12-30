//! Persistent Notes & Artifacts Library (#318): REST API, built-in agent tools, and `@` mentions.

pub mod api;
pub mod mentions;
pub mod tools;

pub use api::routes;
pub use mentions::{library_mention_entries, render_library_mention};
pub use tools::{
    LIST_LIBRARY_NOTEBOOKS, LibraryScope, READ_LIBRARY_ITEM, SAVE_LIBRARY_ITEM, SEARCH_LIBRARY,
    register_library_tools,
};
