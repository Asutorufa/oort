//! Built-in drivers.

mod bwrap;
mod docker;
mod noop;
mod seatbelt;
mod srt;

pub use bwrap::BwrapDriver;
pub use docker::DockerDriver;
pub use noop::NoopDriver;
pub use seatbelt::SeatbeltDriver;
pub use srt::SrtDriver;

use std::path::{Path, PathBuf};

/// `p` with symlinks resolved when it exists (sandboxes match on real paths).
pub(crate) fn real(p: &Path) -> Option<PathBuf> {
    p.canonicalize().ok()
}

/// Existing paths, canonicalized, deduplicated, in order.
pub(crate) fn existing(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for p in paths {
        if let Some(r) = real(p)
            && !out.contains(&r)
        {
            out.push(r);
        }
    }
    out
}

pub(crate) fn lossy(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}
