//! On-demand change detection for `workspace/didChangeWatchedFiles` (#268).
//!
//! Files also change outside the editor (agent tools, shells, `git checkout`). Instead of a
//! resident file watcher, a cheap `(mtime, size)` snapshot of the project is re-taken right before
//! a language server is queried, at most once per interval, and the difference is reported.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Files remembered per project. A larger project is only checked for modified files.
const MAX_FILES: usize = 20_000;
/// Changes reported at once.
const MAX_CHANGES: usize = 2_000;

/// Dependency and build output directories (hidden ones are skipped too).
const SKIP_DIRS: &[&str] = &[
    "node_modules",
    "target",
    "dist",
    "build",
    "vendor",
    "__pycache__",
    "venv",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FileChange {
    Created,
    Changed,
    Deleted,
}

type Stamp = (Option<SystemTime>, u64);

#[derive(Debug, Default)]
pub(crate) struct Snapshot {
    files: HashMap<PathBuf, Stamp>,
    truncated: bool,
}

fn stamp(meta: &std::fs::Metadata) -> Stamp {
    (meta.modified().ok(), meta.len())
}

impl Snapshot {
    /// Walks `root` (blocking).
    pub(crate) fn take(root: &Path) -> Self {
        Self::take_up_to(root, MAX_FILES)
    }

    fn take_up_to(root: &Path, max: usize) -> Self {
        let mut snap = Self::default();
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let Ok(ft) = entry.file_type() else { continue };
                if ft.is_dir() {
                    let name = entry.file_name();
                    let name = name.to_string_lossy();
                    if !name.starts_with('.') && !SKIP_DIRS.contains(&name.as_ref()) {
                        stack.push(entry.path());
                    }
                } else if ft.is_file() {
                    if snap.files.len() >= max {
                        snap.truncated = true;
                        return snap;
                    }
                    if let Ok(meta) = entry.metadata() {
                        snap.files.insert(entry.path(), stamp(&meta));
                    }
                }
            }
        }
        snap
    }

    /// Records the current state of one file that was already reported.
    pub(crate) fn record(&mut self, path: &Path) {
        match std::fs::metadata(path) {
            Ok(meta) => {
                self.files.insert(path.to_path_buf(), stamp(&meta));
            }
            Err(_) => {
                self.files.remove(path);
            }
        }
    }

    /// What changed from `self` to `newer`.
    pub(crate) fn changes_to(&self, newer: &Snapshot) -> Vec<(PathBuf, FileChange)> {
        // A capped walk may have stopped at a different place: absence then proves nothing.
        let complete = !self.truncated && !newer.truncated;
        let mut out = Vec::new();
        for (path, new) in &newer.files {
            match self.files.get(path) {
                Some(old) if old != new => out.push((path.clone(), FileChange::Changed)),
                None if complete => out.push((path.clone(), FileChange::Created)),
                _ => {}
            }
        }
        if complete {
            out.extend(
                self.files
                    .keys()
                    .filter(|p| !newer.files.contains_key(*p))
                    .map(|p| (p.clone(), FileChange::Deleted)),
            );
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out.truncate(MAX_CHANGES);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_created_changed_and_deleted_files() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join("node_modules")).unwrap();
        for f in ["a.rs", "b.rs", "c.rs", "node_modules/x.js"] {
            std::fs::write(root.join(f), "1").unwrap();
        }
        let before = Snapshot::take(root);
        assert!(before.changes_to(&Snapshot::take(root)).is_empty());

        std::fs::write(root.join("b.rs"), "longer").unwrap();
        std::fs::remove_file(root.join("c.rs")).unwrap();
        std::fs::write(root.join("d.rs"), "new").unwrap();
        std::fs::write(root.join("node_modules/x.js"), "ignored").unwrap();
        assert_eq!(
            before.changes_to(&Snapshot::take(root)),
            [
                (root.join("b.rs"), FileChange::Changed),
                (root.join("c.rs"), FileChange::Deleted),
                (root.join("d.rs"), FileChange::Created),
            ]
        );
    }

    #[test]
    fn a_capped_snapshot_never_reports_missing_files() {
        let tmp = tempfile::tempdir().unwrap();
        for i in 0..5 {
            std::fs::write(tmp.path().join(format!("{i}.rs")), "1").unwrap();
        }
        let full = Snapshot::take(tmp.path());
        let capped = Snapshot::take_up_to(tmp.path(), 2);
        assert!(full.changes_to(&capped).is_empty());
        assert!(capped.changes_to(&full).is_empty());
    }
}
