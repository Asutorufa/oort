//! `git` on a node that runs no other programs: only commands that read, and no way to make git
//! start something.

use std::ffi::OsString;
use std::path::Path;

use crate::roots::{Policy, denied, plain};
use oort_node_proto::RemoteError;

/// Whether `git` is on the `PATH`.
pub fn available() -> bool {
    let name = if cfg!(windows) { "git.exe" } else { "git" };
    std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(name).is_file()))
}

/// Keeps git from finding a repository above the exposed directory.
pub fn ceiling(policy: &Policy, dir: &Path) -> Option<OsString> {
    if policy.exec {
        return None;
    }
    let mut top = dir;
    while !policy.is_top(top) {
        top = top.parent()?;
    }
    Some(plain(top.parent()?).into_os_string())
}

/// The arguments to start git with, or why not.
pub fn arguments(policy: &Policy, args: &[String]) -> Result<Vec<OsString>, RemoteError> {
    let mut out: Vec<OsString> = Vec::new();
    if !policy.exec {
        check_read_only(args)?;
        let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
        for c in [
            "core.fsmonitor=false".to_string(),
            format!("core.hooksPath={null}"),
            "safe.bareRepository=explicit".to_string(),
        ] {
            out.push("-c".into());
            out.push(c.into());
        }
    }
    out.extend(args.iter().map(OsString::from));
    Ok(out)
}

const READING: &[&str] = &[
    "blame",
    "cat-file",
    "diff",
    "for-each-ref",
    "grep",
    "log",
    "ls-files",
    "merge-base",
    "rev-list",
    "rev-parse",
    "show",
    "status",
];

/// Options that write a file, start a program or read files outside the repository. git accepts
/// any unique prefix of a long option.
const REFUSED: &[&str] = &[
    "--contents",
    "--ext-diff",
    "--filters",
    "--no-index",
    "--open-files-in-pager",
    "--output",
    "--textconv",
];

fn check_read_only(args: &[String]) -> Result<(), RemoteError> {
    let refused = |what: &str| {
        Err(denied(format!(
            "git {what} is not allowed on a node that does not run commands"
        )))
    };
    // Options before the command (`-c`, `--exec-path`, `-C`, …) are never needed.
    let Some(command) = args.first() else {
        return refused("without a command");
    };
    let rest = &args[1..];
    let listing = match command.as_str() {
        "branch" => rest.iter().all(|a| {
            matches!(a.as_str(), "--show-current" | "--list" | "-a" | "--all")
                || a.starts_with("--format=")
        }),
        "remote" => rest.is_empty() || rest == ["-v"],
        "worktree" => rest == ["list", "--porcelain"] || rest == ["list"],
        "stash" => rest.first().is_some_and(|a| a == "list") && rest.len() == 1,
        c => READING.contains(&c),
    };
    if !listing {
        return refused(command);
    }
    // Two paths outside the repository make `git diff` compare any files.
    if let Some(a) = rest.iter().find(|a| leaves(a)) {
        return refused(&format!("{command} {a}"));
    }
    for a in rest.iter().take_while(|a| *a != "--") {
        let name = a.split('=').next().unwrap_or(a);
        let long = name.len() > 3
            && name.starts_with("--")
            && REFUSED
                .iter()
                .any(|r| r.starts_with(name) || name.starts_with(r));
        // `git grep -O<pager>` starts it; `git diff -O<file>` only reads an order file.
        let pager =
            command == "grep" && a.starts_with('-') && !a.starts_with("--") && a.contains('O');
        if long || pager {
            return refused(&format!("{command} {name}"));
        }
    }
    Ok(())
}

fn leaves(arg: &str) -> bool {
    arg.starts_with(['/', '\\'])
        || arg
            .as_bytes()
            .get(1..3)
            .is_some_and(|b| b == b":/" || b == b":\\")
        || arg.split(['/', '\\']).any(|c| c == "..")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(line: &str) -> bool {
        let args: Vec<String> = line.split(' ').map(str::to_string).collect();
        check_read_only(&args).is_ok()
    }

    #[test]
    fn only_reading_commands_pass() {
        for ok in [
            "status --porcelain=v1 -uall",
            "diff --no-ext-diff HEAD -- a --output",
            "log --format=%H -n 5",
            "worktree list --porcelain",
            "branch --show-current",
            "show HEAD:a/b",
            "log a..b",
            "log origin/a...b/c",
            "rev-parse --show-toplevel",
        ] {
            assert!(check(ok), "{ok}");
        }
        for bad in [
            "commit -m x",
            "-c core.pager=evil status",
            "--exec-path=/tmp status",
            "-C / status",
            "branch new",
            "branch -D main",
            "worktree add ../x",
            "diff --output=/etc/x",
            "diff --outp=/etc/x",
            "diff --ext-diff",
            "diff --ext",
            "log --textconv",
            "grep -Oevil x",
            "grep -nOevil x",
            "grep --open-files-in-pager=evil x",
            "cat-file --filters HEAD:a",
            "config --list",
            "diff --no-index a b",
            "diff /etc/passwd /dev/null",
            "diff -- ../../a b",
            "diff C:\\a b",
            "stash",
        ] {
            assert!(!check(bad), "{bad}");
        }
    }
}
