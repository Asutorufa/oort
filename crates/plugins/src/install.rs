//! Putting plugins into the plugin directory: Git, and files written in a chat.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::Serialize;

use crate::bundle::{MANIFEST, Plugin, load};
use crate::{PluginError, valid_id};

const GIT_TIMEOUT: Duration = Duration::from_secs(180);
/// Most text `save_plugin` may write in one call.
const MAX_SAVED_BYTES: usize = 2 * 1024 * 1024;

async fn git(args: &[&str], cwd: Option<&Path>) -> Result<String, PluginError> {
    let mut cmd = tokio::process::Command::new("git");
    cmd.args(args)
        // Never wait for a password nobody is asked for, and never run `ext::` commands.
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ALLOW_PROTOCOL", "https:http:ssh:git:file")
        .stdin(Stdio::null())
        .kill_on_drop(true);
    if let Some(cwd) = cwd {
        cmd.current_dir(cwd);
    }
    let out = tokio::time::timeout(GIT_TIMEOUT, cmd.output())
        .await
        .map_err(|_| PluginError::Git("timed out".into()))?
        .map_err(|e| PluginError::Git(e.to_string()))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(PluginError::Git(err.trim().to_string()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// A directory next to the plugins that is removed again unless it is moved into place.
struct Staging(PathBuf);

impl Staging {
    fn new(root: &Path) -> Result<Self, PluginError> {
        std::fs::create_dir_all(root).map_err(|e| PluginError::io(root, e))?;
        Ok(Self(
            root.join(format!(".staging-{}", uuid::Uuid::now_v7())),
        ))
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Clones a plugin repository into `<root>/<id>`.
pub async fn clone(root: &Path, url: &str) -> Result<Plugin, PluginError> {
    let url = url.trim();
    if url.is_empty() || url.starts_with('-') {
        return Err(PluginError::Invalid("not a repository URL".into()));
    }
    let staging = Staging::new(root)?;
    let target = staging.0.to_string_lossy().into_owned();
    git(&["clone", "--depth", "1", "--", url, &target], None).await?;
    let plugin = load(&staging.0)?;
    let dir = root.join(plugin.id());
    if dir.symlink_metadata().is_ok() {
        return Err(PluginError::Invalid(format!(
            "plugin `{}` is already installed",
            plugin.id()
        )));
    }
    std::fs::rename(&staging.0, &dir).map_err(|e| PluginError::io(&dir, e))?;
    load(&dir)
}

/// Updates a cloned plugin.
pub async fn pull(dir: &Path) -> Result<Plugin, PluginError> {
    git(&["pull", "--ff-only"], Some(dir)).await?;
    load(dir)
}

/// Removes `<root>/<id>` (a symlink itself, not what it points to).
pub fn remove(root: &Path, id: &str) -> Result<(), PluginError> {
    if !valid_id(id) {
        return Err(PluginError::Invalid(format!("invalid plugin id `{id}`")));
    }
    let dir = root.join(id);
    let done = match dir.symlink_metadata() {
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(&dir),
        Ok(_) => std::fs::remove_file(&dir),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    };
    done.map_err(|e| PluginError::io(&dir, e))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FileStatus {
    Added,
    Modified,
    Unchanged,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileChange {
    pub path: String,
    pub status: FileStatus,
    pub old: Option<String>,
    pub new: String,
}

fn check_path(path: &str) -> Result<(), PluginError> {
    let ok = !path.is_empty()
        && !path.contains(['\\', '\0'])
        && Path::new(path).components().all(|c| match c {
            // `.git` holds hooks that Git runs.
            Component::Normal(n) => n != ".git",
            _ => false,
        });
    if ok {
        Ok(())
    } else {
        Err(PluginError::Invalid(format!(
            "`{path}` is not a path inside the plugin"
        )))
    }
}

fn check_files(root: &Path, id: &str, files: &BTreeMap<String, String>) -> Result<(), PluginError> {
    if !valid_id(id) {
        return Err(PluginError::Invalid(format!("invalid plugin id `{id}`")));
    }
    if files.values().map(String::len).sum::<usize>() > MAX_SAVED_BYTES {
        return Err(PluginError::Invalid("the files are too large".into()));
    }
    let dir = root.join(id);
    if dir.symlink_metadata().is_ok_and(|m| !m.is_dir()) {
        return Err(PluginError::Invalid(format!(
            "`{id}` is a link to a directory outside the plugin folder; edit it there"
        )));
    }
    for path in files.keys() {
        check_path(path)?;
        // No existing component may be a symlink: the write would land somewhere else.
        let mut at = dir.clone();
        for c in Path::new(path).components() {
            at.push(c);
            if at
                .symlink_metadata()
                .is_ok_and(|m| m.file_type().is_symlink())
            {
                return Err(PluginError::Invalid(format!(
                    "`{path}` goes through a link"
                )));
            }
        }
    }
    Ok(())
}

/// What [`write_files`] would change.
pub fn diff_files(
    root: &Path,
    id: &str,
    files: &BTreeMap<String, String>,
) -> Result<Vec<FileChange>, PluginError> {
    check_files(root, id, files)?;
    Ok(files
        .iter()
        .map(|(path, new)| {
            let old = std::fs::read(root.join(id).join(path))
                .ok()
                .map(|b| String::from_utf8_lossy(&b).into_owned());
            FileChange {
                path: path.clone(),
                status: match &old {
                    None => FileStatus::Added,
                    Some(old) if old == new => FileStatus::Unchanged,
                    Some(_) => FileStatus::Modified,
                },
                old,
                new: new.clone(),
            }
        })
        .collect())
}

/// The plugin as it would be after [`write_files`], without changing it.
fn stage(
    root: &Path,
    id: &str,
    files: &BTreeMap<String, String>,
) -> Result<(Staging, Plugin), PluginError> {
    check_files(root, id, files)?;
    let staging = Staging::new(root)?;
    let dir = root.join(id);
    if dir.is_dir() {
        copy_tree(&dir, &staging.0)?;
    }
    for (path, text) in files {
        let to = staging.0.join(path);
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(|e| PluginError::io(parent, e))?;
        }
        std::fs::write(&to, text).map_err(|e| PluginError::io(&to, e))?;
        #[cfg(unix)]
        if text.starts_with("#!") {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&to, std::fs::Permissions::from_mode(0o755))
                .map_err(|e| PluginError::io(&to, e))?;
        }
    }
    if !staging.0.join(MANIFEST).is_file() {
        return Err(PluginError::Invalid(format!(
            "a new plugin needs an `{MANIFEST}`"
        )));
    }
    let plugin = load(&staging.0)?;
    if plugin.id() != id {
        return Err(PluginError::Invalid(format!(
            "the manifest's id is `{}`, not `{id}`",
            plugin.id()
        )));
    }
    Ok((staging, plugin))
}

/// Writes `files` into `<root>/<id>/`, creating the plugin if needed. Everything is checked on a
/// copy first: an invalid result changes nothing. With `dry_run`, only checks.
pub fn write_files(
    root: &Path,
    id: &str,
    files: &BTreeMap<String, String>,
    dry_run: bool,
) -> Result<Plugin, PluginError> {
    let (staging, plugin) = stage(root, id, files)?;
    if dry_run {
        return Ok(plugin);
    }
    let dir = root.join(id);
    let old = Staging::new(root)?;
    if dir.is_dir() {
        std::fs::rename(&dir, &old.0).map_err(|e| PluginError::io(&dir, e))?;
    }
    if let Err(e) = std::fs::rename(&staging.0, &dir) {
        // Put the plugin back as it was.
        let _ = std::fs::rename(&old.0, &dir);
        return Err(PluginError::io(&dir, e));
    }
    load(&dir)
}

fn copy_tree(from: &Path, to: &Path) -> Result<(), PluginError> {
    std::fs::create_dir_all(to).map_err(|e| PluginError::io(to, e))?;
    for entry in std::fs::read_dir(from).map_err(|e| PluginError::io(from, e))? {
        let entry = entry.map_err(|e| PluginError::io(from, e))?;
        let (src, dst) = (entry.path(), to.join(entry.file_name()));
        let kind = entry.file_type().map_err(|e| PluginError::io(&src, e))?;
        if kind.is_dir() {
            copy_tree(&src, &dst)?;
        } else if kind.is_symlink() {
            #[cfg(unix)]
            std::fs::read_link(&src)
                .and_then(|t| std::os::unix::fs::symlink(t, &dst))
                .map_err(|e| PluginError::io(&src, e))?;
        } else {
            std::fs::copy(&src, &dst).map_err(|e| PluginError::io(&src, e))?;
        }
    }
    Ok(())
}
