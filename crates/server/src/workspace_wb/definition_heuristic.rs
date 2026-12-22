//! Import/module path resolution and heuristic symbol definition search (#240).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use regex::Regex;

use crate::mentions::NamedLocalRoot;

use super::definition::MAX_LOCATIONS;
use super::lsp_target::{DefinitionLocation, extension};
use super::{git_for, rel_to_unix};

const MAX_WALK_FILES: usize = 1_500;
const MAX_SCAN_FILE_BYTES: u64 = 512 * 1024;
const SKIP_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "dist",
    "build",
    ".next",
    ".nuxt",
    ".svelte-kit",
    "vendor",
    "__pycache__",
    ".venv",
    "venv",
    ".cache",
];

pub(super) fn trim_preview(line: &str) -> String {
    let trimmed = line.trim();
    if trimmed.len() <= 140 {
        trimmed.to_string()
    } else {
        let mut end = 140;
        while !trimmed.is_char_boundary(end) {
            end -= 1;
        }
        format!("{}…", &trimmed[..end])
    }
}

pub(super) fn is_searchable_symbol(s: &str) -> bool {
    if s.len() < 2 || s.len() > 128 {
        return false;
    }
    if !s
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
    {
        return false;
    }
    if s.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        return false;
    }
    !matches!(
        s,
        "if" | "else"
            | "for"
            | "while"
            | "loop"
            | "match"
            | "switch"
            | "case"
            | "return"
            | "break"
            | "continue"
            | "const"
            | "let"
            | "var"
            | "fn"
            | "pub"
            | "mod"
            | "use"
            | "struct"
            | "enum"
            | "trait"
            | "impl"
            | "type"
            | "class"
            | "interface"
            | "function"
            | "async"
            | "await"
            | "import"
            | "export"
            | "from"
            | "default"
            | "true"
            | "false"
            | "null"
            | "undefined"
            | "None"
            | "Some"
            | "Ok"
            | "Err"
            | "self"
            | "Self"
            | "this"
            | "super"
            | "crate"
            | "new"
            | "void"
    )
}

fn definition_pattern_str(symbol: &str, ext: &str) -> String {
    let escaped = regex::escape(symbol);
    match ext {
        "rs" => format!(
            r"(?m)^\s*(?:pub(?:\([^)]*\))?\s+)?(?:(?:async|const|unsafe)\s+)*(?:fn|struct|enum|trait|type|const|static|mod|macro_rules!)\s+{escaped}\b"
        ),
        "ts" | "tsx" | "js" | "jsx" | "mts" | "mjs" | "cts" | "cjs" => format!(
            r"(?m)^\s*(?:export\s+(?:default\s+)?)?(?:declare\s+)?(?:abstract\s+)?(?:async\s+)?(?:function\*?|class|interface|type|enum|const|let|var)\s+{escaped}\b"
        ),
        "py" | "pyi" => format!(r"(?m)^\s*(?:async\s+)?(?:def|class)\s+{escaped}\b"),
        "go" => format!(r"(?m)^\s*(?:func\s+(?:\([^)]*\)\s+)?|type\s+|const\s+|var\s+){escaped}\b"),
        _ => format!(
            r"(?m)^\s*(?:pub\s+|export\s+|public\s+|private\s+|protected\s+)?(?:async\s+)?(?:fn|func|def|function|class|struct|enum|interface|trait|type|const)\s+{escaped}\b"
        ),
    }
}

pub(super) fn build_definition_regex(symbol: &str, ext: &str) -> Regex {
    Regex::new(&definition_pattern_str(symbol, ext))
        .unwrap_or_else(|_| Regex::new(&format!(r"\b{}\b", regex::escape(symbol))).unwrap())
}

pub(super) fn resolve_import_target(
    canon_root: &Path,
    cur_rel: &Path,
    ext: &str,
    line_text: &str,
) -> Option<PathBuf> {
    let cur_dir = cur_rel.parent().unwrap_or(Path::new(""));

    // JS/TS: import/export ... from "..." or require("...")
    if matches!(
        ext,
        "ts" | "tsx" | "js" | "jsx" | "mts" | "mjs" | "cts" | "cjs"
    ) && let Some(spec) = extract_quoted_import(line_text)
        && (spec.starts_with("./") || spec.starts_with("../"))
    {
        return probe_js_ts_import(canon_root, cur_dir, &spec);
    }

    // Rust: `mod foo;`
    if ext == "rs" {
        let mod_re =
            Regex::new(r"^\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+([A-Za-z_][A-Za-z0-9_]*)\s*;").ok()?;
        if let Some(caps) = mod_re.captures(line_text) {
            let name = &caps[1];
            let stem = cur_rel.file_stem().and_then(|s| s.to_str()).unwrap_or("");
            let base = if matches!(stem, "mod" | "lib" | "main") {
                cur_dir.to_path_buf()
            } else {
                cur_dir.join(stem)
            };
            for cand in [
                base.join(format!("{name}.rs")),
                base.join(name).join("mod.rs"),
            ] {
                if let Some(ok) = check_existing_rel(canon_root, &cand) {
                    return Some(ok);
                }
            }
        }
        let use_re = Regex::new(r"\buse\s+crate::([A-Za-z0-9_:]+)").ok()?;
        if let Some(caps) = use_re.captures(line_text) {
            let segs: Vec<&str> = caps[1].split("::").collect();
            if let Some(src_dir) = find_ancestor_src_dir(cur_rel) {
                for take in (1..=segs.len()).rev() {
                    let prefix = &segs[..take];
                    let mut p = src_dir.clone();
                    for s in &prefix[..prefix.len() - 1] {
                        p.push(s);
                    }
                    let last = prefix[prefix.len() - 1];
                    for cand in [p.join(format!("{last}.rs")), p.join(last).join("mod.rs")] {
                        if let Some(ok) = check_existing_rel(canon_root, &cand) {
                            return Some(ok);
                        }
                    }
                }
            }
        }
    }

    // Python: `from .foo import bar`
    if matches!(ext, "py" | "pyi") {
        let py_re = Regex::new(r"^\s*from\s+(\.+)([A-Za-z0-9_.]*)\s+import\b").ok()?;
        if let Some(caps) = py_re.captures(line_text) {
            let dots = caps[1].len();
            let mut base = cur_dir.to_path_buf();
            for _ in 1..dots {
                base.pop();
            }
            for seg in caps[2].split('.').filter(|s| !s.is_empty()) {
                base.push(seg);
            }
            for cand in [base.with_extension("py"), base.join("__init__.py")] {
                if let Some(ok) = check_existing_rel(canon_root, &cand) {
                    return Some(ok);
                }
            }
        }
    }

    // C/C++: `#include "foo.h"`
    if matches!(ext, "c" | "h" | "cc" | "cpp" | "cxx" | "hpp") {
        let inc_re = Regex::new(r#"^\s*#\s*include\s*"([^"]+)""#).ok()?;
        if let Some(caps) = inc_re.captures(line_text) {
            let cand = normalize_rel(&cur_dir.join(&caps[1]))?;
            if let Some(ok) = check_existing_rel(canon_root, &cand) {
                return Some(ok);
            }
        }
    }

    None
}

fn extract_quoted_import(line: &str) -> Option<String> {
    let re = Regex::new(r#"(?:from\s+|require\(|import\()\s*['"]([^'"]+)['"]"#).ok()?;
    re.captures(line).map(|c| c[1].to_string())
}

fn probe_js_ts_import(canon_root: &Path, cur_dir: &Path, spec: &str) -> Option<PathBuf> {
    let raw = normalize_rel(&cur_dir.join(spec))?;
    if let Some(ok) = check_existing_rel(canon_root, &raw) {
        return Some(ok);
    }
    let exts = ["ts", "tsx", "js", "jsx", "mts", "mjs", "css", "json"];
    // Handle `.js` -> `.ts`/`.tsx` (ESM TypeScript imports).
    let stem_path = if raw
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e, "js" | "jsx" | "mjs"))
    {
        raw.with_extension("")
    } else {
        raw.clone()
    };
    for e in exts {
        let cand = stem_path.with_extension(e);
        if let Some(ok) = check_existing_rel(canon_root, &cand) {
            return Some(ok);
        }
    }
    for idx in ["index.ts", "index.tsx", "index.js", "index.jsx"] {
        let cand = raw.join(idx);
        if let Some(ok) = check_existing_rel(canon_root, &cand) {
            return Some(ok);
        }
    }
    None
}

fn find_ancestor_src_dir(cur_rel: &Path) -> Option<PathBuf> {
    let mut acc = PathBuf::new();
    let mut found = None;
    for comp in cur_rel.components() {
        acc.push(comp);
        if comp.as_os_str() == "src" {
            found = Some(acc.clone());
        }
    }
    found
}

fn normalize_rel(path: &Path) -> Option<PathBuf> {
    use std::path::Component;
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::Normal(s) => out.push(s),
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    return None;
                }
            }
            _ => return None,
        }
    }
    Some(out)
}

fn check_existing_rel(canon_root: &Path, rel: &Path) -> Option<PathBuf> {
    let norm = normalize_rel(rel)?;
    let full = canon_root.join(&norm);
    let canon = full.canonicalize().ok()?;
    if canon.is_file() && canon.starts_with(canon_root) {
        canon.strip_prefix(canon_root).ok().map(Path::to_path_buf)
    } else {
        None
    }
}

/// Reads the workspace's source files (bounded) and hands `visit` the relative path, extension and
/// text of each, until it returns `false`.
pub(super) fn walk_code_files(canon_root: &Path, mut visit: impl FnMut(&str, &str, &str) -> bool) {
    let mut stack = vec![canon_root.to_path_buf()];
    let mut visited = 0usize;
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_dir() {
                let name = entry.file_name();
                if !SKIP_DIRS.contains(&name.to_string_lossy().as_ref()) {
                    stack.push(path);
                }
                continue;
            }
            // Symlinks are not followed.
            if !ft.is_file() {
                continue;
            }
            let file_ext = extension(&path);
            if !is_code_extension(&file_ext)
                || entry
                    .metadata()
                    .is_ok_and(|m| m.len() > MAX_SCAN_FILE_BYTES)
            {
                continue;
            }
            if visited >= MAX_WALK_FILES {
                return;
            }
            visited += 1;
            let (Ok(text), Ok(rel)) = (
                std::fs::read_to_string(&path),
                path.strip_prefix(canon_root),
            ) else {
                continue;
            };
            if !visit(&rel_to_unix(rel), &file_ext, &text) {
                return;
            }
        }
    }
}

/// 1-based UTF-16 column of the first `symbol` in `line`.
pub(super) fn symbol_col(line: &str, symbol: &str) -> u32 {
    line.find(symbol)
        .map_or(1, |i| line[..i].encode_utf16().count() as u32 + 1)
}

pub(super) fn search_local_definitions(
    canon_root: &Path,
    root_alias: &str,
    symbol: &str,
    ext: &str,
    cur_rel_unix: &str,
    cur_text: Option<&str>,
) -> Vec<DefinitionLocation> {
    let def_re = build_definition_regex(symbol, ext);
    let cur_dir = Path::new(cur_rel_unix)
        .parent()
        .map(rel_to_unix)
        .unwrap_or_default();
    let import_hints = extract_import_hints(cur_text.unwrap_or(""));

    let mut scored: Vec<(u8, usize, DefinitionLocation)> = Vec::new();
    walk_code_files(canon_root, |rel_str, file_ext, text| {
        if !text.contains(symbol) {
            return true;
        }
        let same_ext = !ext.is_empty() && file_ext == ext;
        let same_dir = !cur_dir.is_empty() && rel_str.starts_with(&cur_dir);
        let imported = import_hints.iter().any(|h| rel_str.contains(h));
        let rank = if imported {
            0
        } else if same_dir && same_ext {
            1
        } else if same_ext {
            2
        } else {
            3
        };

        for (idx, line) in text.lines().enumerate() {
            if def_re.is_match(line) {
                scored.push((
                    rank,
                    rel_str.len(),
                    DefinitionLocation {
                        root: root_alias.to_string(),
                        path: rel_str.to_string(),
                        line: (idx + 1) as u32,
                        col: symbol_col(line, symbol),
                        preview: Some(trim_preview(line)),
                        label: None,
                    },
                ));
            }
        }
        scored.len() < MAX_LOCATIONS * 2
    });

    scored.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then(a.1.cmp(&b.1))
            .then(a.2.path.cmp(&b.2.path))
    });
    scored.into_iter().map(|(_, _, loc)| loc).collect()
}

pub(super) async fn search_ssh_definitions(
    root: &NamedLocalRoot,
    symbol: &str,
    ext: &str,
    cur_rel_unix: &str,
) -> Vec<DefinitionLocation> {
    // Use `git grep -n -E` over the existing SSH transport (fast, respects .gitignore).
    let pattern = definition_pattern_str(symbol, ext)
        .replace("(?m)", "")
        .replace(r"\b", "");
    let Some(out) = git_for(
        root,
        &["grep", "-n", "-E", &pattern],
        None,
        Duration::from_secs(6),
    )
    .await
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut locs = Vec::new();
    for line in stdout.lines().take(MAX_LOCATIONS) {
        let mut parts = line.splitn(3, ':');
        let (Some(path), Some(ln_str), Some(code)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let Ok(ln) = ln_str.parse::<u32>() else {
            continue;
        };
        if path == cur_rel_unix {
            continue;
        }
        locs.push(DefinitionLocation {
            root: root.alias.clone(),
            path: path.to_string(),
            line: ln,
            col: symbol_col(code, symbol),
            preview: Some(trim_preview(code)),
            label: None,
        });
    }
    locs
}

fn extract_import_hints(text: &str) -> Vec<String> {
    let mut hints = Vec::new();
    for line in text.lines().take(120) {
        if let Some(spec) = extract_quoted_import(line)
            && let Some(stem) = Path::new(&spec).file_stem().and_then(|s| s.to_str())
            && stem.len() >= 2
            && stem != "index"
        {
            hints.push(stem.to_string());
        }
    }
    hints
}

fn is_code_extension(ext: &str) -> bool {
    matches!(
        ext,
        "rs" | "ts"
            | "tsx"
            | "js"
            | "jsx"
            | "mts"
            | "mjs"
            | "cts"
            | "cjs"
            | "py"
            | "pyi"
            | "go"
            | "c"
            | "h"
            | "cc"
            | "cpp"
            | "cxx"
            | "hpp"
            | "java"
            | "kt"
            | "kts"
            | "swift"
            | "rb"
            | "php"
            | "cs"
            | "zig"
            | "lua"
            | "vue"
            | "svelte"
    )
}

pub(super) fn dedup_locations(locs: &mut Vec<DefinitionLocation>) {
    let mut seen = HashSet::new();
    locs.retain(|l| seen.insert((l.root.clone(), l.path.clone(), l.line)));
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);
    impl TempDir {
        fn new() -> Self {
            let p = std::env::temp_dir().join(format!("oort-def-test-{}", uuid::Uuid::now_v7()));
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn resolves_ts_and_rust_imports() {
        let tmp = TempDir::new();
        let root = tmp.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("src/utils")).unwrap();
        std::fs::write(root.join("src/utils/math.ts"), "export function add() {}").unwrap();
        std::fs::write(
            root.join("src/app.ts"),
            "import { add } from './utils/math';",
        )
        .unwrap();

        let hit = resolve_import_target(
            &root,
            Path::new("src/app.ts"),
            "ts",
            "import { add } from './utils/math';",
        );
        assert_eq!(hit, Some(PathBuf::from("src/utils/math.ts")));

        std::fs::write(root.join("src/lib.rs"), "mod helper;").unwrap();
        std::fs::write(root.join("src/helper.rs"), "pub fn run() {}").unwrap();
        let rs_hit = resolve_import_target(&root, Path::new("src/lib.rs"), "rs", "mod helper;");
        assert_eq!(rs_hit, Some(PathBuf::from("src/helper.rs")));
    }

    #[test]
    fn searches_local_definitions_with_import_priority() {
        let tmp = TempDir::new();
        let root = tmp.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("src/a")).unwrap();
        std::fs::create_dir_all(root.join("src/b")).unwrap();
        std::fs::write(
            root.join("src/a/target.ts"),
            "export function computeScore(x: number) { return x; }\n",
        )
        .unwrap();
        std::fs::write(
            root.join("src/b/other.ts"),
            "export function computeScore(x: number) { return x * 2; }\n",
        )
        .unwrap();

        let locs = search_local_definitions(
            &root,
            "",
            "computeScore",
            "ts",
            "src/index.ts",
            Some("import { computeScore } from './a/target';"),
        );
        assert_eq!(locs.len(), 2);
        assert_eq!(locs[0].path, "src/a/target.ts");
        assert_eq!(locs[0].line, 1);
    }

    #[test]
    fn rejects_keywords_from_heuristic_search() {
        assert!(!is_searchable_symbol("return"));
        assert!(!is_searchable_symbol("const"));
        assert!(!is_searchable_symbol("a"));
        assert!(is_searchable_symbol("SessionManager"));
    }
}
