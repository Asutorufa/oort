//! The workspace folders of a preset / Named Bot (`workspace_roots`): checked when saved, and
//! mounted as named roots in a standalone session (the same `WorkspaceSet` a Project uses).

use std::collections::BTreeSet;

use oort_agent::{PresetRecord, WorkspaceRootSpec};

use crate::api::ApiError;
use crate::mentions::NamedLocalRoot;

/// What `PresetInput` says about folders: the list, the legacy single root, or neither.
pub fn apply(
    roots: Option<Vec<WorkspaceRootSpec>>,
    root: Option<&String>,
    cur: &PresetRecord,
) -> Result<(Vec<WorkspaceRootSpec>, Option<String>), ApiError> {
    match (roots, root) {
        (Some(list), legacy) => {
            let list = normalize(list)?;
            let primary = primary_path(&list).or_else(|| {
                legacy
                    .map(|r| r.trim().to_string())
                    .filter(|r| !r.is_empty())
            });
            Ok((list, primary))
        }
        // An editor that only knows the single root: unchanged keeps every folder, another
        // path takes the preset back to one folder.
        (None, Some(r)) => {
            let r = Some(r.trim().to_string()).filter(|r| !r.is_empty());
            if r == cur.workspace_root {
                Ok((cur.workspace_roots.clone(), r))
            } else {
                Ok((Vec::new(), r))
            }
        }
        (None, None) => Ok((cur.workspace_roots.clone(), cur.workspace_root.clone())),
    }
}

fn primary_path(list: &[WorkspaceRootSpec]) -> Option<String> {
    list.iter().find(|r| r.is_primary).map(|r| r.path.clone())
}

/// Trims paths and aliases, refuses empty, relative or repeated paths and repeated aliases,
/// and leaves exactly one primary root (the first one marked, else the first).
pub fn normalize(list: Vec<WorkspaceRootSpec>) -> Result<Vec<WorkspaceRootSpec>, ApiError> {
    let bad = |why: String| ApiError::BadRequest(why);
    let mut paths = BTreeSet::new();
    let mut aliases = BTreeSet::new();
    let mut out = Vec::with_capacity(list.len());
    for mut r in list {
        r.path = r.path.trim().to_string();
        if r.path.len() > 1 {
            r.path = r.path.trim_end_matches(['/', '\\']).to_string();
        }
        if r.path.is_empty() {
            return Err(bad("a workspace folder has an empty path".into()));
        }
        let expanded = crate::fs_api::expand_path(&r.path);
        if !(std::path::Path::new(&r.path).is_absolute() || r.path.starts_with('~')) {
            return Err(bad(format!(
                "workspace folder `{}` must be an absolute path",
                r.path
            )));
        }
        if !paths.insert(expanded) {
            return Err(bad(format!(
                "workspace folder `{}` is listed twice",
                r.path
            )));
        }
        r.alias = r
            .alias
            .map(|a| a.trim().to_string())
            .filter(|a| !a.is_empty());
        if let Some(a) = &r.alias {
            if !valid_alias(a) {
                return Err(bad(format!(
                    "folder alias `{a}` may only use letters, digits, `-`, `_` and `.`"
                )));
            }
            if !aliases.insert(a.clone()) {
                return Err(bad(format!("folder alias `{a}` is used twice")));
            }
        }
        out.push(r);
    }
    let primary = out.iter().position(|r| r.is_primary).unwrap_or(0);
    for (i, r) in out.iter_mut().enumerate() {
        r.is_primary = i == primary;
    }
    Ok(out)
}

fn valid_alias(a: &str) -> bool {
    a.len() <= 64
        && a.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// A folder name made into an alias (`My Notes` → `my-notes`).
fn alias_of(path: &str) -> String {
    let name = std::path::Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '_' | '.') {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_matches('-').to_string();
    if out.is_empty() { "root".into() } else { out }
}

/// Whether a preset's folders need named roots (several, or a read-only one); a single plain
/// folder keeps the classic one-root session.
pub fn needs_named_roots(roots: &[WorkspaceRootSpec]) -> bool {
    roots.len() > 1 || roots.iter().any(|r| r.read_only)
}

/// Resolves a preset's folders for a new session: canonical paths, unique aliases (given ones
/// first, then each folder's name), the primary first. Returns the roots as stored in the
/// session's lineage.
pub fn resolve(roots: &[WorkspaceRootSpec]) -> Result<Vec<WorkspaceRootSpec>, ApiError> {
    let roots = normalize(roots.to_vec())?;
    let mut taken: BTreeSet<String> = roots.iter().filter_map(|r| r.alias.clone()).collect();
    let mut out = Vec::with_capacity(roots.len());
    for r in roots {
        let path = crate::manager::canonical_workspace(&r.path)?;
        let alias = match r.alias {
            Some(a) => a,
            None => {
                let base = alias_of(&path);
                let mut alias = base.clone();
                let mut n = 2;
                while taken.contains(&alias) {
                    alias = format!("{base}-{n}");
                    n += 1;
                }
                taken.insert(alias.clone());
                alias
            }
        };
        out.push(WorkspaceRootSpec {
            path,
            alias: Some(alias),
            ..r
        });
    }
    out.sort_by_key(|r| !r.is_primary);
    Ok(out)
}

/// The named roots of resolved folders.
pub fn named(roots: &[WorkspaceRootSpec]) -> Vec<NamedLocalRoot> {
    roots
        .iter()
        .map(|r| {
            NamedLocalRoot::local(
                r.alias.clone().unwrap_or_default(),
                r.path.clone().into(),
                r.is_primary,
                r.read_only,
            )
        })
        .collect()
}

/// The frozen prompt note naming a standalone session's folders.
pub fn prompt_note(roots: &[WorkspaceRootSpec]) -> String {
    let mut out = String::from("<workspace>\nThis session has several workspace folders:\n");
    for r in roots {
        let mut flags = Vec::new();
        if r.is_primary {
            flags.push("primary, default for run_command");
        }
        if r.read_only {
            flags.push("read-only");
        }
        let flags = if flags.is_empty() {
            String::new()
        } else {
            format!(" ({})", flags.join(", "))
        };
        out.push_str(&format!(
            "- `{}`: {}{flags}\n",
            r.alias.as_deref().unwrap_or_default(),
            r.path
        ));
    }
    out.push_str(
        "Use `<alias>/<path>` or pass `root: \"<alias>\"` to work in a folder other than the \
         primary one. Never modify a read-only folder.\n</workspace>",
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(path: &str, primary: bool) -> WorkspaceRootSpec {
        WorkspaceRootSpec {
            path: path.into(),
            alias: None,
            is_primary: primary,
            read_only: false,
        }
    }

    #[test]
    fn normalize_keeps_one_primary_and_refuses_bad_folders() {
        let out = normalize(vec![spec("/a/", false), spec("/b", true), spec("/c", true)]).unwrap();
        assert_eq!(out[0].path, "/a");
        assert_eq!(
            out.iter().map(|r| r.is_primary).collect::<Vec<_>>(),
            [false, true, false]
        );
        let first = normalize(vec![spec("/a", false), spec("/b", false)]).unwrap();
        assert!(first[0].is_primary && !first[1].is_primary);
        for bad in [
            vec![spec(" ", true)],
            vec![spec("rel/dir", true)],
            vec![spec("/a", true), spec("/a/", false)],
            vec![WorkspaceRootSpec {
                alias: Some("x y".into()),
                ..spec("/a", true)
            }],
        ] {
            assert!(normalize(bad).is_err());
        }
    }

    #[test]
    fn aliases_come_from_folder_names() {
        assert_eq!(alias_of("/home/me/My Notes"), "my-notes");
        assert_eq!(alias_of("/"), "root");
    }
}
