use std::path::{Component, Path, PathBuf};

use crate::FsError;

fn outside(rel: &str) -> FsError {
    FsError::Invalid(format!("{rel} is outside the workspace"))
}

/// `root` with symlinks resolved, as paths are before they are compared with it: a root reached
/// through a link (`~/code/app` → `/mnt/disk/app`) must still contain its own files.
fn real_root(root: &Path) -> std::borrow::Cow<'_, Path> {
    root.canonicalize()
        .map_or(std::borrow::Cow::Borrowed(root), std::borrow::Cow::Owned)
}

/// An existing path inside `root` (symlinks resolved, then checked).
pub fn resolve_existing(root: &Path, rel: &str) -> Result<PathBuf, FsError> {
    let root = &*real_root(root);
    let canon = root.join(rel).canonicalize().map_err(|e| {
        let m = format!("{rel}: {e}");
        match e.kind() {
            std::io::ErrorKind::NotFound => FsError::NotFound(m),
            _ => FsError::Failed(m),
        }
    })?;
    if !canon.starts_with(root) {
        return Err(outside(rel));
    }
    Ok(canon)
}

/// A path to write inside `root`: the nearest existing ancestor must resolve inside the root,
/// the remainder may not contain `..`, and an existing target may not be a symlink.
pub fn resolve_for_write(root: &Path, rel: &str) -> Result<PathBuf, FsError> {
    let root = &*real_root(root);
    let joined = root.join(rel);
    if joined.file_name().is_none() {
        return Err(FsError::Invalid(format!("{rel} is not a file path")));
    }
    let mut existing = joined.as_path();
    let mut rest: Vec<Component> = Vec::new();
    while std::fs::symlink_metadata(existing).is_err() {
        let Some(parent) = existing.parent() else {
            return Err(outside(rel));
        };
        rest.push(
            existing
                .components()
                .next_back()
                .ok_or_else(|| outside(rel))?,
        );
        existing = parent;
    }
    if rest.iter().any(|c| !matches!(c, Component::Normal(_))) {
        return Err(outside(rel));
    }
    let meta = std::fs::symlink_metadata(existing).map_err(|e| FsError::Failed(e.to_string()))?;
    if rest.is_empty() && meta.file_type().is_symlink() {
        return Err(FsError::Invalid(format!(
            "{rel} is a symbolic link; refusing to write through it"
        )));
    }
    let base = existing
        .canonicalize()
        .map_err(|e| FsError::Failed(e.to_string()))?;
    if !base.starts_with(root) {
        return Err(outside(rel));
    }
    let mut out = base;
    for c in rest.iter().rev() {
        out.push(c.as_os_str());
    }
    Ok(out)
}
