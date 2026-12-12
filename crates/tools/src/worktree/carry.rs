//! Copying uncommitted work from one working tree to another at the same commit (#200).

use std::path::{Component, Path, PathBuf};
use std::process::Stdio;

use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use super::{GIT_TIMEOUT, Result, WorktreeError, git_raw};

fn io(path: &Path, e: std::io::Error) -> WorktreeError {
    WorktreeError::Git(format!("{}: {e}", path.display()))
}

/// Brings the uncommitted changes of `from` (tracked edits and untracked files that are not
/// ignored) into the clean working tree `to`, leaving `from` as it is. They arrive unstaged.
pub async fn copy_changes(from: &Path, to: &Path) -> Result<()> {
    let patch = git_raw(
        from,
        &[
            "diff",
            "--binary",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "HEAD",
        ],
    )
    .await?;
    if !patch.status.success() {
        return Err(WorktreeError::Git(
            String::from_utf8_lossy(&patch.stderr).trim().to_string(),
        ));
    }
    if !patch.stdout.is_empty() {
        apply(to, &patch.stdout).await?;
    }
    let untracked = git_raw(from, &["ls-files", "-z", "--others", "--exclude-standard"]).await?;
    for name in untracked
        .stdout
        .split(|b| *b == 0)
        .filter(|n| !n.is_empty())
    {
        copy_file(from, to, &rel_path(name)).await?;
    }
    Ok(())
}

async fn apply(dir: &Path, patch: &[u8]) -> Result<()> {
    let run = async {
        let mut child = Command::new("git")
            .args(["apply", "--whitespace=nowarn", "-"])
            .current_dir(dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| io(dir, e))?;
        let mut stdin = child.stdin.take().expect("piped");
        // A failed write means git gave up early: its message says why.
        let _ = stdin.write_all(patch).await;
        drop(stdin);
        child.wait_with_output().await.map_err(|e| io(dir, e))
    };
    let out = tokio::time::timeout(GIT_TIMEOUT, run)
        .await
        .map_err(|_| WorktreeError::Git("`git apply` timed out".into()))??;
    if out.status.success() {
        Ok(())
    } else {
        Err(WorktreeError::Git(
            String::from_utf8_lossy(&out.stderr).trim().to_string(),
        ))
    }
}

#[cfg(unix)]
fn rel_path(name: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    PathBuf::from(std::ffi::OsStr::from_bytes(name))
}

#[cfg(not(unix))]
fn rel_path(name: &[u8]) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(name).into_owned())
}

async fn copy_file(from: &Path, to: &Path, rel: &Path) -> Result<()> {
    // A nested repository is listed as a directory (`sub/`): it is not part of this one.
    if !rel.components().all(|c| matches!(c, Component::Normal(_))) {
        return Ok(());
    }
    let (src, dest) = (from.join(rel), to.join(rel));
    let meta = match tokio::fs::symlink_metadata(&src).await {
        Ok(m) => m,
        // Gone since it was listed.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(io(&src, e)),
    };
    if meta.is_dir() {
        return Ok(());
    }
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| io(parent, e))?;
    }
    if meta.is_symlink() {
        #[cfg(unix)]
        {
            let target = tokio::fs::read_link(&src).await.map_err(|e| io(&src, e))?;
            tokio::fs::symlink(target, &dest)
                .await
                .map_err(|e| io(&dest, e))?;
        }
        return Ok(());
    }
    if meta.is_file() {
        tokio::fs::copy(&src, &dest)
            .await
            .map_err(|e| io(&dest, e))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn git(dir: &Path, args: &[&str]) {
        let o = git_raw(dir, args).await.unwrap();
        assert!(o.status.success(), "git {args:?}: {o:?}");
    }

    #[tokio::test]
    async fn edits_deletions_and_untracked_files_arrive() {
        let root = std::env::temp_dir().join(format!("oort-carry-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let repo = root.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]).await;
        git(&repo, &["config", "user.email", "test@example.com"]).await;
        git(&repo, &["config", "user.name", "Test User"]).await;
        std::fs::write(repo.join("a.txt"), "one\n").unwrap();
        std::fs::write(repo.join("gone.txt"), "x\n").unwrap();
        std::fs::write(repo.join("bin"), [0u8, 1, 2]).unwrap();
        std::fs::write(repo.join(".gitignore"), "ignored\n").unwrap();
        git(&repo, &["add", "."]).await;
        git(&repo, &["commit", "-q", "-m", "init"]).await;
        let dest = root.join("wt");
        super::super::create(&repo, &dest, "oort/x", "main")
            .await
            .unwrap();

        std::fs::write(repo.join("a.txt"), "two\n").unwrap();
        std::fs::write(repo.join("staged.txt"), "s\n").unwrap();
        git(&repo, &["add", "staged.txt"]).await;
        std::fs::write(repo.join("bin"), [0u8, 9, 9, 9]).unwrap();
        std::fs::remove_file(repo.join("gone.txt")).unwrap();
        std::fs::create_dir_all(repo.join("new dir")).unwrap();
        std::fs::write(repo.join("new dir/é.txt"), "n\n").unwrap();
        std::fs::write(repo.join("ignored"), "secret\n").unwrap();

        copy_changes(&repo, &dest).await.unwrap();
        let read = |p: &str| std::fs::read(dest.join(p)).ok();
        assert_eq!(read("a.txt").unwrap(), b"two\n");
        assert_eq!(read("staged.txt").unwrap(), b"s\n");
        assert_eq!(read("bin").unwrap(), [0, 9, 9, 9]);
        assert_eq!(read("gone.txt"), None);
        assert_eq!(read("new dir/é.txt").unwrap(), b"n\n");
        assert_eq!(read("ignored"), None);
        let _ = std::fs::remove_dir_all(&root);
    }
}
