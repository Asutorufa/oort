//! Multi-root `AGENTS.md` / `CLAUDE.md` discovery, deduplication, size guardrails, and
//! cache-friendly lazy nested-directory injection (#207).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use oort_agent::breakdown::estimate_tokens;
use oort_llm::{ContentPart, Message};
use serde::{Deserialize, Serialize};

/// Default instruction filenames checked in priority order.
pub const DEFAULT_INSTRUCTION_FILES: [&str; 3] = ["AGENTS.md", "AGENTS.override.md", "CLAUDE.md"];

/// Default per-root byte budget (32 KiB).
pub const DEFAULT_MAX_BYTES_PER_ROOT: usize = 32 * 1024;

/// Default total byte budget across all discovered instruction files (64 KiB).
pub const DEFAULT_MAX_TOTAL_BYTES: usize = 64 * 1024;

/// Returns `~/.oort/AGENTS.md` when the user's home directory is known.
pub fn default_global_agents_path() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .map(|home| home.join(".oort").join("AGENTS.md"))
}

/// One workspace root participating in instruction discovery.
#[derive(Debug, Clone)]
pub struct InstructionRootSpec {
    pub alias: String,
    pub path: PathBuf,
    pub is_primary: bool,
    pub read_only: bool,
    pub sort_order: i64,
    pub is_remote: bool,
    /// Effective per-root inclusion flag (`root.instructions_enabled.unwrap_or(!read_only || load_from_read_only_roots)`).
    pub enabled: bool,
}

/// Configuration for [`discover_project_instructions`].
#[derive(Debug, Clone)]
pub struct DiscoveryOptions {
    pub auto_load: bool,
    pub instruction_files: Vec<String>,
    pub max_bytes_per_root: usize,
    pub max_total_bytes: usize,
    pub global_agents_path: Option<PathBuf>,
    /// Skip primary root files (used for external agents like ACP / Codex that already load the
    /// primary root's `AGENTS.md` natively from `cwd`).
    pub skip_primary_root_files: bool,
}

impl Default for DiscoveryOptions {
    fn default() -> Self {
        Self {
            auto_load: true,
            instruction_files: DEFAULT_INSTRUCTION_FILES
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
            max_bytes_per_root: DEFAULT_MAX_BYTES_PER_ROOT,
            max_total_bytes: DEFAULT_MAX_TOTAL_BYTES,
            global_agents_path: default_global_agents_path(),
            skip_primary_root_files: false,
        }
    }
}

/// Disposition of a discovered instruction file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstructionStatus {
    /// Included in the frozen session prompt (global or primary root).
    Frozen,
    /// Included in the frozen session prompt (secondary root).
    Included,
    /// Skipped because it is a symlink pointing to an already-loaded file.
    DeduplicatedSymlink,
    /// Skipped because its trimmed content matches an already-loaded file.
    DeduplicatedContent,
    /// Skipped because the root is read-only and not opted in.
    ExcludedReadOnly,
    /// Skipped because discovery is disabled for this project or root.
    ExcludedDisabled,
    /// Skipped because the total byte budget was already exhausted.
    SkippedBudget,
}

impl InstructionStatus {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Frozen | Self::Included)
    }
}

/// One discovered instruction file and its disposition.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveredInstructionFile {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root_alias: Option<String>,
    pub is_primary: bool,
    pub is_global: bool,
    pub file_name: String,
    pub display_path: String,
    pub status: InstructionStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dedup_target: Option<String>,
    pub original_bytes: usize,
    pub included_bytes: usize,
    pub estimated_tokens: u64,
    pub truncated: bool,
    #[serde(skip)]
    pub canonical_path: Option<PathBuf>,
    #[serde(skip)]
    pub content: String,
}

/// Full result of scanning a project's roots (and optional global `~/.oort/AGENTS.md`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryReport {
    pub auto_load_instructions: bool,
    pub instruction_files: Vec<String>,
    pub total_bytes: usize,
    pub max_bytes_per_root: usize,
    pub max_total_bytes: usize,
    pub files: Vec<DiscoveredInstructionFile>,
    #[serde(skip)]
    pub loaded_canonical_paths: HashSet<PathBuf>,
    #[serde(skip)]
    pub loaded_contents: HashSet<String>,
}

/// Truncates `text` to at most `max_bytes` on a UTF-8 character boundary.
fn truncate_utf8(text: &str, max_bytes: usize) -> (&str, bool) {
    if text.len() <= max_bytes {
        return (text, false);
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    (&text[..end], true)
}

fn xml_escape_attr(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Discovers instruction files across global `~/.oort/AGENTS.md` and all project roots in
/// deterministic order (`is_primary DESC, sort_order ASC, alias ASC`), deduplicating by canonical
/// path and content hash and enforcing per-root and total byte budgets.
pub fn discover_project_instructions(
    roots: &[InstructionRootSpec],
    opts: &DiscoveryOptions,
) -> DiscoveryReport {
    let mut ordered: Vec<&InstructionRootSpec> = roots.iter().collect();
    ordered.sort_by(|a, b| {
        b.is_primary
            .cmp(&a.is_primary)
            .then_with(|| a.sort_order.cmp(&b.sort_order))
            .then_with(|| a.alias.cmp(&b.alias))
    });

    let mut files = Vec::new();
    let mut loaded_canonical: HashMap<PathBuf, String> = HashMap::new();
    let mut loaded_contents: HashMap<String, String> = HashMap::new();
    let mut total_bytes: usize = 0;

    // 1. Global user instructions (~/.oort/AGENTS.md), if present and auto_load is enabled.
    if opts.auto_load
        && let Some(global_path) = &opts.global_agents_path
        && global_path.is_file()
        && let Ok(raw) = std::fs::read_to_string(global_path)
    {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            let orig = raw.len();
            let canon = global_path
                .canonicalize()
                .unwrap_or_else(|_| global_path.clone());
            let budget = opts.max_bytes_per_root.min(opts.max_total_bytes);
            let (slice, truncated) = truncate_utf8(trimmed, budget);
            let included_bytes = slice.len();
            total_bytes += included_bytes;
            loaded_canonical.insert(canon.clone(), "~/.oort/AGENTS.md".to_string());
            loaded_contents.insert(trimmed.to_string(), "~/.oort/AGENTS.md".to_string());
            files.push(DiscoveredInstructionFile {
                root_alias: None,
                is_primary: false,
                is_global: true,
                file_name: "AGENTS.md".to_string(),
                display_path: "~/.oort/AGENTS.md".to_string(),
                status: InstructionStatus::Frozen,
                dedup_target: None,
                original_bytes: orig,
                included_bytes,
                estimated_tokens: estimate_tokens(slice),
                truncated,
                canonical_path: Some(canon),
                content: slice.to_string(),
            });
        }
    }

    // 2. Per-root discovery in deterministic order.
    for root in ordered {
        if root.is_remote {
            continue;
        }
        if opts.skip_primary_root_files && root.is_primary {
            continue;
        }
        let mut root_bytes: usize = 0;
        for file_name in &opts.instruction_files {
            let candidate = root.path.join(file_name);
            let Ok(meta) = std::fs::symlink_metadata(&candidate) else {
                continue;
            };
            let is_symlink = meta.file_type().is_symlink();
            // Follow symlink to ensure it points to a readable regular file.
            let Ok(target_meta) = std::fs::metadata(&candidate) else {
                continue;
            };
            if !target_meta.is_file() {
                continue;
            }
            let Ok(raw) = std::fs::read_to_string(&candidate) else {
                continue;
            };
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            let orig = raw.len();
            let canon = candidate
                .canonicalize()
                .unwrap_or_else(|_| candidate.clone());
            let label = format!("@{}/{file_name}", root.alias);

            // Excluded roots are still reported in the preview so the UI can show them with their
            // exclusion badge and size.
            if !opts.auto_load {
                files.push(DiscoveredInstructionFile {
                    root_alias: Some(root.alias.clone()),
                    is_primary: root.is_primary,
                    is_global: false,
                    file_name: file_name.clone(),
                    display_path: file_name.clone(),
                    status: InstructionStatus::ExcludedDisabled,
                    dedup_target: None,
                    original_bytes: orig,
                    included_bytes: 0,
                    estimated_tokens: 0,
                    truncated: false,
                    canonical_path: Some(canon),
                    content: String::new(),
                });
                continue;
            }
            if !root.enabled {
                let status = if root.read_only {
                    InstructionStatus::ExcludedReadOnly
                } else {
                    InstructionStatus::ExcludedDisabled
                };
                files.push(DiscoveredInstructionFile {
                    root_alias: Some(root.alias.clone()),
                    is_primary: root.is_primary,
                    is_global: false,
                    file_name: file_name.clone(),
                    display_path: file_name.clone(),
                    status,
                    dedup_target: None,
                    original_bytes: orig,
                    included_bytes: 0,
                    estimated_tokens: 0,
                    truncated: false,
                    canonical_path: Some(canon),
                    content: String::new(),
                });
                continue;
            }

            // Canonical path deduplication (e.g., symlinked CLAUDE.md -> AGENTS.md).
            if let Some(target_label) = loaded_canonical.get(&canon) {
                let short_target = target_label
                    .strip_prefix(&format!("@{}/", root.alias))
                    .unwrap_or(target_label)
                    .to_string();
                files.push(DiscoveredInstructionFile {
                    root_alias: Some(root.alias.clone()),
                    is_primary: root.is_primary,
                    is_global: false,
                    file_name: file_name.clone(),
                    display_path: if is_symlink {
                        format!("{file_name} → {short_target}")
                    } else {
                        file_name.clone()
                    },
                    status: if is_symlink {
                        InstructionStatus::DeduplicatedSymlink
                    } else {
                        InstructionStatus::DeduplicatedContent
                    },
                    dedup_target: Some(short_target),
                    original_bytes: orig,
                    included_bytes: 0,
                    estimated_tokens: 0,
                    truncated: false,
                    canonical_path: Some(canon),
                    content: String::new(),
                });
                continue;
            }

            // Identical content deduplication.
            if let Some(target_label) = loaded_contents.get(trimmed) {
                let short_target = target_label
                    .strip_prefix(&format!("@{}/", root.alias))
                    .unwrap_or(target_label)
                    .to_string();
                loaded_canonical.insert(canon.clone(), label);
                files.push(DiscoveredInstructionFile {
                    root_alias: Some(root.alias.clone()),
                    is_primary: root.is_primary,
                    is_global: false,
                    file_name: file_name.clone(),
                    display_path: file_name.clone(),
                    status: InstructionStatus::DeduplicatedContent,
                    dedup_target: Some(short_target),
                    original_bytes: orig,
                    included_bytes: 0,
                    estimated_tokens: 0,
                    truncated: false,
                    canonical_path: Some(canon),
                    content: String::new(),
                });
                continue;
            }

            let root_rem = opts.max_bytes_per_root.saturating_sub(root_bytes);
            let total_rem = opts.max_total_bytes.saturating_sub(total_bytes);
            let allowed = root_rem.min(total_rem);
            if allowed == 0 {
                files.push(DiscoveredInstructionFile {
                    root_alias: Some(root.alias.clone()),
                    is_primary: root.is_primary,
                    is_global: false,
                    file_name: file_name.clone(),
                    display_path: file_name.clone(),
                    status: InstructionStatus::SkippedBudget,
                    dedup_target: None,
                    original_bytes: orig,
                    included_bytes: 0,
                    estimated_tokens: 0,
                    truncated: true,
                    canonical_path: Some(canon),
                    content: String::new(),
                });
                continue;
            }

            let (slice, truncated) = truncate_utf8(trimmed, allowed);
            let included_bytes = slice.len();
            root_bytes += included_bytes;
            total_bytes += included_bytes;
            loaded_canonical.insert(canon.clone(), label.clone());
            loaded_contents.insert(trimmed.to_string(), label);
            let status = if root.is_primary {
                InstructionStatus::Frozen
            } else {
                InstructionStatus::Included
            };
            files.push(DiscoveredInstructionFile {
                root_alias: Some(root.alias.clone()),
                is_primary: root.is_primary,
                is_global: false,
                file_name: file_name.clone(),
                display_path: file_name.clone(),
                status,
                dedup_target: None,
                original_bytes: orig,
                included_bytes,
                estimated_tokens: estimate_tokens(slice),
                truncated,
                canonical_path: Some(canon),
                content: slice.to_string(),
            });
        }
    }

    DiscoveryReport {
        auto_load_instructions: opts.auto_load,
        instruction_files: opts.instruction_files.clone(),
        total_bytes,
        max_bytes_per_root: opts.max_bytes_per_root,
        max_total_bytes: opts.max_total_bytes,
        files,
        loaded_canonical_paths: loaded_canonical.into_keys().collect(),
        loaded_contents: loaded_contents.into_keys().collect(),
    }
}

impl DiscoveryReport {
    /// Formats discovered instructions and optional UI-edited project override into deterministic
    /// `<project_instructions>` XML blocks following the precedence hierarchy:
    /// 1. Global `~/.oort/AGENTS.md`
    /// 2. Project `instructions` override (SQLite)
    /// 3. Primary root instruction file(s)
    /// 4. Secondary roots' instruction file(s) in `sort_order`
    pub fn render_prompt_sections(&self, project_override: Option<&str>) -> String {
        let mut blocks = Vec::new();

        // 1. Global instructions
        for f in self
            .files
            .iter()
            .filter(|f| f.is_global && f.status.is_active())
        {
            blocks.push(format_instruction_block(f));
        }

        // 2. UI-edited project override
        if let Some(ov) = project_override.map(str::trim).filter(|s| !s.is_empty()) {
            blocks.push(format!(
                "<project_instructions scope=\"override\" path=\"Project override (SQLite)\">\n{ov}\n</project_instructions>"
            ));
        }

        // 3 & 4. Primary then secondary roots (already ordered in `self.files`)
        for f in self
            .files
            .iter()
            .filter(|f| !f.is_global && f.status.is_active())
        {
            blocks.push(format_instruction_block(f));
        }

        // Surface truncation / deduplication metadata compactly for Inspector observability.
        let mut truncated_items = Vec::new();
        let mut dedup_items = Vec::new();
        for f in &self.files {
            let tag = match &f.root_alias {
                Some(alias) => format!("@{alias}/{}", f.file_name),
                None => f.display_path.clone(),
            };
            if f.truncated && (f.status.is_active() || f.status == InstructionStatus::SkippedBudget)
            {
                truncated_items.push(format!("{tag}:{}:{}", f.original_bytes, f.included_bytes));
            }
            if matches!(
                f.status,
                InstructionStatus::DeduplicatedSymlink | InstructionStatus::DeduplicatedContent
            ) {
                let kind = if f.status == InstructionStatus::DeduplicatedSymlink {
                    "symlink"
                } else {
                    "content"
                };
                dedup_items.push(format!("{tag}:{kind}"));
            }
        }
        if !truncated_items.is_empty() || !dedup_items.is_empty() {
            let mut attrs = format!(
                "total_bytes=\"{}\" max_bytes=\"{}\"",
                self.total_bytes, self.max_total_bytes
            );
            if !truncated_items.is_empty() {
                attrs.push_str(&format!(
                    " truncated=\"{}\"",
                    xml_escape_attr(&truncated_items.join(","))
                ));
            }
            if !dedup_items.is_empty() {
                attrs.push_str(&format!(
                    " deduplicated=\"{}\"",
                    xml_escape_attr(&dedup_items.join(","))
                ));
            }
            blocks.push(format!("<project_instructions_notice {attrs} />"));
        }

        blocks.join("\n\n")
    }
}

fn format_instruction_block(f: &DiscoveredInstructionFile) -> String {
    let mut attrs = Vec::new();
    if f.is_global {
        attrs.push("scope=\"global\"".to_string());
    } else if let Some(alias) = &f.root_alias {
        attrs.push(format!("root=\"{}\"", xml_escape_attr(alias)));
    }
    attrs.push(format!("path=\"{}\"", xml_escape_attr(&f.display_path)));
    if f.is_primary {
        attrs.push("primary=\"true\"".to_string());
    }
    if f.truncated {
        attrs.push("truncated=\"true\"".to_string());
        attrs.push(format!("original_bytes=\"{}\"", f.original_bytes));
        attrs.push(format!("included_bytes=\"{}\"", f.included_bytes));
    }
    let mut body = f.content.clone();
    if f.truncated {
        body.push_str(&format!(
            "\n\n[Truncated: showing {} of {} bytes]",
            f.included_bytes, f.original_bytes
        ));
    }
    format!(
        "<project_instructions {}>\n{}\n</project_instructions>",
        attrs.join(" "),
        body
    )
}

// ----- Lazy nested subdirectory instruction tracker ------------------------------------------

#[derive(Default)]
struct TrackerState {
    loaded_paths: HashSet<PathBuf>,
    loaded_contents: HashSet<String>,
    remaining_bytes: usize,
}

/// Tracks already-loaded instruction files for one session so workspace tools can lazily append
/// nested subdirectory `AGENTS.md` / `CLAUDE.md` files to `tool_result` without mutating the
/// frozen `system_prompt` (#207).
pub struct NestedInstructionTracker {
    auto_load: bool,
    instruction_files: Vec<String>,
    enabled_roots: HashMap<String, bool>,
    max_bytes_per_file: usize,
    state: Mutex<TrackerState>,
}

impl NestedInstructionTracker {
    pub fn new(
        auto_load: bool,
        instruction_files: Vec<String>,
        enabled_roots: HashMap<String, bool>,
        initial_paths: HashSet<PathBuf>,
        initial_contents: HashSet<String>,
        max_bytes_per_file: usize,
        remaining_bytes: usize,
    ) -> Self {
        Self {
            auto_load,
            instruction_files,
            enabled_roots,
            max_bytes_per_file,
            state: Mutex::new(TrackerState {
                loaded_paths: initial_paths,
                loaded_contents: initial_contents,
                remaining_bytes,
            }),
        }
    }

    /// Seeds the tracker from an existing session's frozen `system_prompt` and message history
    /// (used when resuming a session so already-injected nested files are not repeated).
    pub fn seed_from_history(
        &self,
        root_paths: &HashMap<String, PathBuf>,
        system_prompt: &str,
        messages: &[Message],
    ) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut scan = |text: &str| {
            let mut rest = text;
            const OPEN: &str = "<project_instructions ";
            const CLOSE: &str = "</project_instructions>";
            while let Some(start) = rest.find(OPEN) {
                let after = &rest[start + OPEN.len()..];
                let Some(tag_end) = after.find('>') else {
                    break;
                };
                let attrs = &after[..tag_end];
                let body_start = &after[tag_end + 1..];
                let Some(close) = body_start.find(CLOSE) else {
                    break;
                };
                let body = body_start[..close].trim();
                if !body.is_empty() {
                    st.loaded_contents.insert(body.to_string());
                }
                if let (Some(root_alias), Some(rel_path)) =
                    (extract_attr(attrs, "root"), extract_attr(attrs, "path"))
                    && let Some(root_dir) = root_paths.get(root_alias)
                {
                    let candidate = root_dir.join(rel_path);
                    let canon = candidate.canonicalize().unwrap_or(candidate);
                    st.loaded_paths.insert(canon);
                }
                rest = &body_start[close + CLOSE.len()..];
            }
        };
        scan(system_prompt);
        for msg in messages {
            for part in &msg.content {
                if let ContentPart::ToolResult(r) = part {
                    scan(&r.content);
                }
            }
        }
    }

    /// Collects any unseen nested instruction files along ancestor directories strictly inside
    /// `root_dir` up to `touched_path`. Returns formatted `<project_instructions ... lazy="true">`
    /// blocks to append to a tool result, or `None` if nothing new was discovered.
    pub fn collect_for_path(
        &self,
        root_alias: &str,
        root_dir: &Path,
        touched_path: &Path,
    ) -> Option<String> {
        if !self.auto_load || self.instruction_files.is_empty() {
            return None;
        }
        if !self.enabled_roots.get(root_alias).copied().unwrap_or(false) {
            return None;
        }
        let canon_root = root_dir
            .canonicalize()
            .unwrap_or_else(|_| root_dir.to_path_buf());
        let start_dir = if touched_path.is_dir() {
            touched_path.to_path_buf()
        } else {
            touched_path.parent()?.to_path_buf()
        };
        let canon_start = start_dir.canonicalize().unwrap_or(start_dir);
        if !canon_start.starts_with(&canon_root) || canon_start == canon_root {
            return None;
        }

        // Collect strictly nested ancestor directories from outermost -> innermost.
        let mut dirs = Vec::new();
        let mut cur = canon_start.as_path();
        while cur != canon_root && cur.starts_with(&canon_root) {
            dirs.push(cur.to_path_buf());
            let Some(parent) = cur.parent() else {
                break;
            };
            cur = parent;
        }
        dirs.reverse();

        let mut blocks = Vec::new();
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        for dir in dirs {
            for file_name in &self.instruction_files {
                let candidate = dir.join(file_name);
                let Ok(meta) = std::fs::metadata(&candidate) else {
                    continue;
                };
                if !meta.is_file() {
                    continue;
                }
                let canon = candidate.canonicalize().unwrap_or(candidate.clone());
                if st.loaded_paths.contains(&canon) {
                    continue;
                }
                let Ok(raw) = std::fs::read_to_string(&candidate) else {
                    continue;
                };
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    st.loaded_paths.insert(canon);
                    continue;
                }
                if st.loaded_contents.contains(trimmed) {
                    st.loaded_paths.insert(canon);
                    continue;
                }
                let allowed = self.max_bytes_per_file.min(st.remaining_bytes);
                if allowed == 0 {
                    continue;
                }
                let (slice, truncated) = truncate_utf8(trimmed, allowed);
                let included_bytes = slice.len();
                st.remaining_bytes = st.remaining_bytes.saturating_sub(included_bytes);
                st.loaded_paths.insert(canon);
                st.loaded_contents.insert(trimmed.to_string());

                let rel = candidate
                    .strip_prefix(&canon_root)
                    .unwrap_or(&candidate)
                    .to_string_lossy()
                    .replace('\\', "/");
                let mut attrs = Vec::new();
                if !root_alias.is_empty() {
                    attrs.push(format!("root=\"{}\"", xml_escape_attr(root_alias)));
                }
                attrs.push(format!("path=\"{}\"", xml_escape_attr(&rel)));
                attrs.push("lazy=\"true\"".to_string());
                if truncated {
                    attrs.push("truncated=\"true\"".to_string());
                    attrs.push(format!("original_bytes=\"{}\"", raw.len()));
                    attrs.push(format!("included_bytes=\"{included_bytes}\""));
                }
                let mut body = slice.to_string();
                if truncated {
                    body.push_str(&format!(
                        "\n\n[Truncated: showing {included_bytes} of {} bytes]",
                        raw.len()
                    ));
                }
                blocks.push(format!(
                    "<project_instructions {}>\n{}\n</project_instructions>",
                    attrs.join(" "),
                    body
                ));
            }
        }

        if blocks.is_empty() {
            None
        } else {
            Some(blocks.join("\n\n"))
        }
    }
}

fn extract_attr<'a>(attrs: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("{key}=\"");
    let start = attrs.find(&needle)? + needle.len();
    let end = attrs[start..].find('"')?;
    Some(&attrs[start..start + end])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("oort-inst-test-{name}-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn multi_root_discovery_orders_dedups_and_enforces_budget() {
        let base = temp_dir("multi");
        let backend = base.join("backend");
        let web = base.join("web");
        let ref_dir = base.join("ref");
        std::fs::create_dir_all(&backend).unwrap();
        std::fs::create_dir_all(&web).unwrap();
        std::fs::create_dir_all(&ref_dir).unwrap();

        std::fs::write(
            backend.join("AGENTS.md"),
            "# Backend rules\nUse cargo test.",
        )
        .unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(backend.join("AGENTS.md"), backend.join("CLAUDE.md")).unwrap();
        std::fs::write(web.join("AGENTS.md"), "# Web rules\nUse npm test.").unwrap();
        std::fs::write(ref_dir.join("AGENTS.md"), "# Third-party rules").unwrap();

        let roots = vec![
            InstructionRootSpec {
                alias: "web".into(),
                path: web.clone(),
                is_primary: false,
                read_only: false,
                sort_order: 1,
                is_remote: false,
                enabled: true,
            },
            InstructionRootSpec {
                alias: "backend".into(),
                path: backend.clone(),
                is_primary: true,
                read_only: false,
                sort_order: 2,
                is_remote: false,
                enabled: true,
            },
            InstructionRootSpec {
                alias: "ref".into(),
                path: ref_dir.clone(),
                is_primary: false,
                read_only: true,
                sort_order: 3,
                is_remote: false,
                enabled: false,
            },
        ];

        let opts = DiscoveryOptions {
            global_agents_path: None,
            ..Default::default()
        };
        let report = discover_project_instructions(&roots, &opts);

        // Primary root comes first even though its sort_order was larger.
        assert_eq!(report.files[0].root_alias.as_deref(), Some("backend"));
        assert_eq!(report.files[0].file_name, "AGENTS.md");
        assert_eq!(report.files[0].status, InstructionStatus::Frozen);

        #[cfg(unix)]
        {
            assert_eq!(report.files[1].file_name, "CLAUDE.md");
            assert_eq!(
                report.files[1].status,
                InstructionStatus::DeduplicatedSymlink
            );
            assert_eq!(report.files[1].dedup_target.as_deref(), Some("AGENTS.md"));
        }

        let web_entry = report
            .files
            .iter()
            .find(|f| f.root_alias.as_deref() == Some("web"))
            .unwrap();
        assert_eq!(web_entry.status, InstructionStatus::Included);

        let ref_entry = report
            .files
            .iter()
            .find(|f| f.root_alias.as_deref() == Some("ref"))
            .unwrap();
        assert_eq!(ref_entry.status, InstructionStatus::ExcludedReadOnly);

        let rendered = report.render_prompt_sections(Some("Project override text"));
        let idx_override = rendered.find("Project override text").unwrap();
        let idx_backend = rendered.find("# Backend rules").unwrap();
        let idx_web = rendered.find("# Web rules").unwrap();
        assert!(idx_override < idx_backend && idx_backend < idx_web);
        assert!(!rendered.contains("Third-party rules"));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn nested_tracker_injects_once_and_skips_root_file() {
        let base = temp_dir("nested");
        let ui = base.join("packages").join("ui");
        let src = ui.join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(base.join("AGENTS.md"), "root rules").unwrap();
        std::fs::write(ui.join("AGENTS.md"), "ui nested rules").unwrap();
        let btn = src.join("Button.tsx");
        std::fs::write(&btn, "export const Button = () => null;").unwrap();

        let mut enabled = HashMap::new();
        enabled.insert("web".to_string(), true);
        let tracker = NestedInstructionTracker::new(
            true,
            vec!["AGENTS.md".into()],
            enabled,
            HashSet::new(),
            HashSet::new(),
            DEFAULT_MAX_BYTES_PER_ROOT,
            DEFAULT_MAX_TOTAL_BYTES,
        );

        let first = tracker.collect_for_path("web", &base, &btn).unwrap();
        assert!(first.contains("root=\"web\""));
        assert!(first.contains("path=\"packages/ui/AGENTS.md\""));
        assert!(first.contains("lazy=\"true\""));
        assert!(first.contains("ui nested rules"));
        assert!(!first.contains("root rules"));

        // Second touch in the same directory must not repeat it.
        assert!(tracker.collect_for_path("web", &base, &btn).is_none());

        let _ = std::fs::remove_dir_all(&base);
    }
}
