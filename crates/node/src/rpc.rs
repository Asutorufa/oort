//! Requests with a small answer. They use the disk, so they run on blocking threads.

use std::path::Path;

use oort_node_proto::{
    DirEntry, DirListing, ErrorCode, GrepOutput, ListedDir, RemoteError, ResolvedRoot, RpcCall,
};
use oort_workspace_fs::{self as fs, GrepQuery};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::roots::{Policy, display, fs_error, io_error, or_dot};

fn value<T: serde::Serialize>(v: T) -> Result<Value, RemoteError> {
    serde_json::to_value(v).map_err(|e| RemoteError::failed(e.to_string()))
}

/// Answers `call`; blocks.
pub fn answer(
    policy: &Policy,
    call: RpcCall,
    cancel: &CancellationToken,
) -> Result<Value, RemoteError> {
    match call {
        RpcCall::ResolveRoot { path } => value(ResolvedRoot {
            path: display(&policy.root(&path)?),
        }),
        RpcCall::BrowseDirs {
            path,
            include_hidden,
            prefix,
            limit,
        } => value(browse(policy, &path, include_hidden, &prefix, limit)?),
        RpcCall::ListDir {
            root,
            path,
            include_hidden,
        } => {
            let root = policy.root(&root)?;
            value(list_dir(
                &policy.existing(&root, &path)?,
                &path,
                include_hidden,
            )?)
        }
        RpcCall::ListFiles { root, path, limit } => {
            let root = policy.root(&root)?;
            value(fs::list_files(&root, Some(&path), limit, cancel).map_err(fs_error)?)
        }
        RpcCall::Glob {
            root,
            path,
            pattern,
            prefix,
        } => {
            let root = policy.root(&root)?;
            let found = fs::glob(&root, &pattern, Some(&path), prefix.as_deref(), cancel);
            value(found.map_err(fs_error)?)
        }
        RpcCall::Grep {
            root,
            path,
            pattern,
            include,
            literal,
            case_sensitive,
            context_lines,
            max_matches,
            prefix,
        } => {
            let root = policy.root(&root)?;
            let query = GrepQuery {
                pattern,
                path: Some(path),
                include,
                literal,
                case_sensitive,
                context_lines,
                max_matches,
            };
            let r = fs::grep(&root, &query, prefix.as_deref(), cancel).map_err(fs_error)?;
            value(GrepOutput {
                output: r.output,
                matches: r.matches,
                more: r.more,
                partial: r.partial,
            })
        }
        RpcCall::Mkdir { root, path } => {
            let root = policy.root(&root)?;
            let dir = policy.writable(&root, &path)?;
            std::fs::create_dir_all(dir).map_err(|e| io_error(&path, &e))?;
            value(())
        }
        RpcCall::Rename { root, from, to } => {
            let root = policy.root(&root)?;
            let src = policy.entry(&root, &from)?;
            let dst = policy.writable(&root, &to)?;
            make_parent(&dst, &to)?;
            std::fs::rename(src, dst).map_err(|e| io_error(&from, &e))?;
            value(())
        }
        RpcCall::Copy { root, from, to } => {
            let root = policy.root(&root)?;
            let src = policy.existing(&root, &from)?;
            let dst = policy.writable(&root, &to)?;
            if dst.symlink_metadata().is_ok() {
                return Err(RemoteError::new(
                    ErrorCode::AlreadyExists,
                    format!("`{to}` already exists"),
                ));
            }
            if dst.starts_with(&src) {
                return Err(RemoteError::new(
                    ErrorCode::InvalidArguments,
                    "cannot copy a directory into itself",
                ));
            }
            fs::copy_recursive(&src, &dst).map_err(|e| io_error(&from, &e))?;
            value(())
        }
        RpcCall::Delete {
            root,
            path,
            recursive,
        } => {
            let root = policy.root(&root)?;
            let entry = policy.entry(&root, &path)?;
            let meta = entry.symlink_metadata().map_err(|e| io_error(&path, &e))?;
            if meta.is_dir() && recursive {
                std::fs::remove_dir_all(entry)
            } else if meta.is_dir() {
                std::fs::remove_dir(entry)
            } else {
                std::fs::remove_file(entry)
            }
            .map_err(|e| io_error(&path, &e))?;
            value(())
        }
    }
}

fn make_parent(path: &Path, rel: &str) -> Result<(), RemoteError> {
    match path.parent() {
        Some(p) => std::fs::create_dir_all(p).map_err(|e| io_error(rel, &e)),
        None => Ok(()),
    }
}

/// Files and directories directly in `dir`; links and special files are left out, like in a
/// local tree.
fn list_dir(dir: &Path, rel: &str, include_hidden: bool) -> Result<Vec<DirEntry>, RemoteError> {
    let read = std::fs::read_dir(dir).map_err(|e| io_error(or_dot(rel), &e))?;
    Ok(read
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let kind = e.file_type().ok()?;
            if (!include_hidden && name.starts_with('.')) || !(kind.is_dir() || kind.is_file()) {
                return None;
            }
            Some(DirEntry {
                name,
                is_dir: kind.is_dir(),
                size: if kind.is_dir() {
                    0
                } else {
                    e.metadata().map_or(0, |m| m.len())
                },
            })
        })
        .collect())
}

/// Subdirectories for the folder picker, never above a declared root.
fn browse(
    policy: &Policy,
    path: &str,
    include_hidden: bool,
    prefix: &str,
    limit: usize,
) -> Result<DirListing, RemoteError> {
    let mut listing = DirListing {
        current_path: path.to_string(),
        parent_path: None,
        exists: false,
        is_dir: false,
        readable: false,
        truncated: false,
        entries: Vec::new(),
    };
    let dir = if path.trim().is_empty() {
        policy.default_root().to_path_buf()
    } else {
        match policy.root(path) {
            Ok(d) => d,
            // Half-typed paths are normal here.
            Err(e) if e.code == ErrorCode::NotFound => return Ok(listing),
            Err(e) if e.code == ErrorCode::InvalidArguments => {
                listing.exists = Path::new(path).is_absolute();
                return Ok(listing);
            }
            Err(e) => return Err(e),
        }
    };
    listing.current_path = display(&dir);
    listing.exists = true;
    listing.is_dir = true;
    if !policy.is_top(&dir) {
        listing.parent_path = dir.parent().map(display);
    }
    let Ok(read) = std::fs::read_dir(&dir) else {
        return Ok(listing);
    };
    listing.readable = true;
    let prefix = prefix.to_lowercase();
    let mut names: Vec<(String, String)> = read
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let lower = name.to_lowercase();
            if (!include_hidden && name.starts_with('.')) || !lower.starts_with(&prefix) {
                return None;
            }
            let kind = e.file_type().ok()?;
            // A link counts when it leads to a directory that may be opened.
            let is_dir =
                kind.is_dir() || (kind.is_symlink() && policy.root(&display(&e.path())).is_ok());
            is_dir.then_some((lower, name))
        })
        .collect();
    names.sort();
    listing.truncated = names.len() > limit;
    names.truncate(limit);
    listing.entries = names
        .into_iter()
        .map(|(_, name)| {
            let path = dir.join(&name);
            ListedDir {
                is_git_repo: path.join(".git").exists(),
                is_hidden: name.starts_with('.'),
                path: display(&path),
                name,
            }
        })
        .collect();
    Ok(listing)
}
