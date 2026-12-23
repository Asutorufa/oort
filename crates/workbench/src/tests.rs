use std::path::Path;

use super::git_parse::{parse_diff_hunks, parse_porcelain_v2};
use super::{etag_hex, resolve_local_existing, resolve_local_writable, validate_rel_path};

#[test]
fn validate_rel_path_rejects_traversal_and_absolute() {
    assert!(validate_rel_path("../secret", false).is_err());
    assert!(validate_rel_path("a/../../b", false).is_err());
    assert!(validate_rel_path("/etc/passwd", false).is_err());
    assert!(validate_rel_path("a\0b", false).is_err());
    assert!(validate_rel_path("", false).is_err());
    assert_eq!(validate_rel_path("", true).unwrap(), Path::new(""));
    assert_eq!(
        validate_rel_path("./src/main.rs", false).unwrap(),
        Path::new("src/main.rs")
    );
}

#[test]
fn etag_hex_is_deterministic_sha256() {
    let a = etag_hex(b"hello world");
    let b = etag_hex(b"hello world");
    let c = etag_hex(b"hello world!");
    assert_eq!(a.len(), 64);
    assert_eq!(a, b);
    assert_ne!(a, c);
}

#[cfg(unix)]
#[test]
fn local_resolution_blocks_symlink_escape() {
    use std::os::unix::fs::symlink;

    let tmp = std::env::temp_dir().join(format!("oort-wb-test-{}", uuid::Uuid::now_v7()));
    let root = tmp.join("ws");
    let outside = tmp.join("outside");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("secret.txt"), "top-secret").unwrap();
    symlink(outside.join("secret.txt"), root.join("link.txt")).unwrap();

    let rel = validate_rel_path("link.txt", false).unwrap();
    assert!(resolve_local_existing(&root, &rel).is_err());
    assert!(resolve_local_writable(&root, &rel).is_err());

    let ok_rel = validate_rel_path("nested/new.txt", false).unwrap();
    assert!(resolve_local_writable(&root, &ok_rel).is_ok());

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn parse_porcelain_v2_extracts_branch_ab_and_groups() {
    let sample = "\
# branch.oid 8f2c1a9deadbeef
# branch.head wt/auth-fix
# branch.upstream origin/wt/auth-fix
# branch.ab +2 -1
1 M. N... 100644 100644 100644 aaa bbb crates/server/src/auth.rs
1 .M N... 100644 100644 100644 aaa bbb web/src/views/ChatSidePanes.tsx
1 MM N... 100644 100644 100644 aaa bbb crates/server/src/fs_api.rs
? crates/tools/src/new_file.rs
";
    let parsed = parse_porcelain_v2(sample);
    assert_eq!(parsed.branch.as_deref(), Some("wt/auth-fix"));
    assert_eq!(parsed.head_sha.as_deref(), Some("8f2c1a9"));
    assert_eq!(parsed.upstream.as_deref(), Some("origin/wt/auth-fix"));
    assert_eq!(parsed.ahead, 2);
    assert_eq!(parsed.behind, 1);
    assert_eq!(parsed.staged.len(), 2);
    assert_eq!(parsed.unstaged.len(), 2);
    assert_eq!(parsed.untracked.len(), 1);
    assert_eq!(parsed.untracked[0].path, "crates/tools/src/new_file.rs");
}

#[test]
fn parse_diff_hunks_builds_applicable_per_hunk_patches() {
    let diff = "\
diff --git a/src/lib.rs b/src/lib.rs
index 1111111..2222222 100644
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1,3 +1,4 @@
 fn a() {}
-fn b() {}
+fn b_new() {}
+fn c() {}
 fn d() {}
@@ -10,2 +11,2 @@
-let x = 1;
+let x = 2;
 let y = 3;
";
    let hunks = parse_diff_hunks(diff);
    assert_eq!(hunks.len(), 2);
    assert_eq!(hunks[0].old_start, 1);
    assert_eq!(hunks[0].new_count, 4);
    assert!(hunks[0].patch.contains("--- a/src/lib.rs"));
    assert!(hunks[0].patch.contains("+fn b_new() {}"));
    assert!(!hunks[0].patch.contains("let x = 2;"));
    assert_eq!(hunks[1].old_start, 10);
    assert!(hunks[1].patch.contains("+let x = 2;"));
    assert!(!hunks[1].patch.contains("+fn b_new() {}"));
}

#[test]
fn parses_log_records_with_shortstat() {
    use super::git_history::parse_log_records;
    let raw = "\x1eabc123\x1fabc\x1ffix: thing\x1fAsu\x1f2 hours ago\n\n 3 files changed, 28 insertions(+), 9 deletions(-)\n\x1edef456\x1fdef\x1finit\x1fAsu\x1f3 days ago\n\n 1 file changed, 1 insertion(+)\n";
    let commits = parse_log_records(raw);
    assert_eq!(commits.len(), 2);
    assert_eq!(commits[0].subject, "fix: thing");
    assert_eq!(
        (
            commits[0].files_changed,
            commits[0].insertions,
            commits[0].deletions
        ),
        (3, 28, 9)
    );
    assert_eq!(
        (
            commits[1].files_changed,
            commits[1].insertions,
            commits[1].deletions
        ),
        (1, 1, 0)
    );
}

#[test]
fn merges_commit_name_status_and_numstat() {
    use super::git_history::merge_commit_files;
    let name_status = "M\0src/a.rs\0R087\0old.rs\0new.rs\0A\0img.png\0";
    let numstat = "4\t1\tsrc/a.rs\x002\t2\t\0old.rs\0new.rs\0-\t-\timg.png\0";
    let files = merge_commit_files(name_status, numstat);
    assert_eq!(files.len(), 3);
    assert_eq!(
        (
            files[0].status.as_str(),
            files[0].additions,
            files[0].deletions
        ),
        ("M", 4, 1)
    );
    assert_eq!(files[1].status, "R");
    assert_eq!(files[1].orig_path.as_deref(), Some("old.rs"));
    assert_eq!(files[1].path, "new.rs");
    assert_eq!((files[1].additions, files[1].deletions), (2, 2));
    assert!(files[2].binary);
}

#[test]
fn parse_worktree_porcelain_handles_branches_detached_locked_prunable() {
    use super::worktrees::{parse_worktree_porcelain, worktree_id_for_path};

    let sample = "\
worktree /repo/main
HEAD 1111111222222233333334444444555555566666
branch refs/heads/main

worktree /repo/wt-feature
HEAD aaaaaaabbbbbbbcccccccdddddddeeeeeeefffff
branch refs/heads/feat/worktree-ui
locked working on PR

worktree /repo/wt-detached
HEAD 9999999888888877777776666666555555544444
detached
prunable gitdir file points to non-existent location
";
    let entries = parse_worktree_porcelain(sample);
    assert_eq!(entries.len(), 3);

    assert_eq!(entries[0].path, "/repo/main");
    assert_eq!(entries[0].branch.as_deref(), Some("main"));
    assert_eq!(entries[0].head_sha.as_deref(), Some("1111111"));
    assert!(!entries[0].detached);
    assert!(!entries[0].locked);

    assert_eq!(entries[1].path, "/repo/wt-feature");
    assert_eq!(entries[1].branch.as_deref(), Some("feat/worktree-ui"));
    assert!(entries[1].locked);
    assert!(!entries[1].prunable);

    assert_eq!(entries[2].path, "/repo/wt-detached");
    assert_eq!(entries[2].branch, None);
    assert!(entries[2].detached);
    assert!(entries[2].prunable);

    let id1 = worktree_id_for_path("/repo/wt-feature");
    let id2 = worktree_id_for_path("/repo/wt-feature");
    let id3 = worktree_id_for_path("/repo/main");
    assert!(id1.starts_with("wt:"));
    assert_eq!(id1.len(), 15);
    assert_eq!(id1, id2);
    assert_ne!(id1, id3);
}

#[tokio::test]
async fn resolve_target_root_validates_opaque_worktree_ids_against_git() {
    use super::worktrees::{normalize_path_for_id, resolve_target_root, worktree_id_for_path};
    use crate::NamedLocalRoot;

    let tmp = std::env::temp_dir().join(format!("oort-wt-resolve-{}", uuid::Uuid::now_v7()));
    let main_dir = tmp.join("main");
    let sib_dir = tmp.join("sibling");
    std::fs::create_dir_all(&main_dir).unwrap();

    let run = |dir: &Path, args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .output()
            .expect("git must be installed");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };

    run(&main_dir, &["init", "-b", "main"]);
    std::fs::write(main_dir.join("README.md"), "hello\n").unwrap();
    run(&main_dir, &["add", "README.md"]);
    run(&main_dir, &["commit", "-m", "init"]);
    run(
        &main_dir,
        &[
            "worktree",
            "add",
            "-b",
            "feat/sib",
            sib_dir.to_str().unwrap(),
        ],
    );

    let roots = vec![NamedLocalRoot::local(
        "repo".into(),
        main_dir.clone(),
        true,
        true,
    )];

    // None returns base root unchanged.
    let base = resolve_target_root(&roots, Some("repo"), None)
        .await
        .unwrap();
    assert_eq!(base.path, main_dir);

    // Valid opaque ID resolves to sibling worktree and inherits alias + read_only.
    let sib_norm = normalize_path_for_id(sib_dir.to_str().unwrap(), false);
    let sib_id = worktree_id_for_path(&sib_norm);
    let resolved = resolve_target_root(&roots, Some("repo"), Some(&sib_id))
        .await
        .unwrap();
    assert_eq!(resolved.alias, "repo");
    assert!(resolved.read_only);
    assert_eq!(resolved.path, sib_dir.canonicalize().unwrap());

    // Raw paths and unknown IDs are rejected.
    assert!(
        resolve_target_root(&roots, Some("repo"), Some(sib_dir.to_str().unwrap()))
            .await
            .is_err()
    );
    assert!(
        resolve_target_root(&roots, Some("repo"), Some("wt:000000000000"))
            .await
            .is_err()
    );

    let _ = std::fs::remove_dir_all(&tmp);
}
