use super::*;

#[test]
fn absolute_paths_of_any_system() {
    for p in ["/", "/srv", r"C:\x", "c:/x", r"\\server\share"] {
        assert!(is_absolute(p), "{p}");
    }
    for p in ["", "srv", "~/x", "C:x", "1:/x"] {
        assert!(!is_absolute(p), "{p}");
    }
}
