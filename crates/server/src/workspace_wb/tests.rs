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

    let tmp = std::env::temp_dir().join(format!("oort-wb-test-{}", crate::new_id()));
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
