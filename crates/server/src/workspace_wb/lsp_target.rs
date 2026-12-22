//! Resolves a code-navigation request to a file and its plugin language server, and maps what the
//! server answers back to workspace roots (#240, #268).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use oort_lsp::{LspDocument, LspError, LspLocation, LspServerSpec};
use serde::{Deserialize, Serialize};

use crate::api::ApiError;
use crate::mentions::NamedLocalRoot;

use super::definition_heuristic::trim_preview;
use super::worktrees::resolve_target_root;
use super::{
    AppState, MAX_EDITOR_BYTES, rel_to_unix, resolve_local_existing, resolve_root,
    validate_rel_path,
};

/// Virtual root alias for read-only external files (e.g. Go stdlib, `go/pkg/mod`, Cargo registry)
/// explicitly returned by an approved LSP server.
pub(super) const EXTERNAL_ROOT_ALIAS: &str = "__external__";

fn one() -> u32 {
    1
}

/// A place in an editor document.
#[derive(Debug, Deserialize)]
pub(super) struct NavRequest {
    #[serde(default)]
    pub root: Option<String>,
    /// Inspected Git worktree the file belongs to.
    #[serde(default)]
    pub worktree: Option<String>,
    pub path: String,
    /// 1-based line number.
    #[serde(default = "one")]
    pub line: u32,
    /// 1-based UTF-16 column number.
    #[serde(default = "one")]
    pub col: u32,
    /// Identifier under cursor (used by heuristic fallback).
    #[serde(default)]
    pub symbol: Option<String>,
    /// Text of the current line (used by import/module path resolver).
    #[serde(default)]
    pub line_text: Option<String>,
    /// Optional unsaved editor buffer content.
    #[serde(default)]
    pub content: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct DefinitionLocation {
    pub root: String,
    pub path: String,
    pub line: u32,
    pub col: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
    /// Caller or callee (call hierarchy).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

#[derive(Debug, Serialize)]
pub(super) struct DefinitionResponse {
    pub locations: Vec<DefinitionLocation>,
    /// `"lsp"` | `"import"` | `"heuristic"` | `"none"`
    pub source: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    /// More were found than are listed.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}

impl DefinitionResponse {
    pub(super) fn none() -> Self {
        Self {
            locations: Vec::new(),
            source: "none",
            server: None,
            truncated: false,
        }
    }
}

/// The document a request is about.
pub(super) struct NavTarget {
    /// The root the file is in; for an external file, the primary root.
    pub root: NamedLocalRoot,
    roots: Vec<NamedLocalRoot>,
    /// Workspace-relative path; the absolute path of an external file.
    pub rel: PathBuf,
    pub external: bool,
    /// Lowercase extension.
    pub ext: String,
    /// Canonical `(root, file)` of an existing local file.
    pub local: Option<(PathBuf, PathBuf)>,
    /// The editor's buffer, or else the file on disk.
    pub text: Option<String>,
}

pub(super) fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

impl NavTarget {
    pub(super) async fn resolve(
        mgr: &AppState,
        session_id: &str,
        req: &mut NavRequest,
    ) -> Result<Self, ApiError> {
        let roots = mgr.session_local_roots(session_id).await?;
        let external = req.root.as_deref() == Some(EXTERNAL_ROOT_ALIAS);
        let (root, rel, local) = if external {
            let canon = Path::new(req.path.trim())
                .canonicalize()
                .map_err(|_| ApiError::NotFound("external file not found".into()))?;
            if !mgr.lsp_pool().is_authorized_external(&canon) {
                return Err(ApiError::Forbidden(
                    "external file is not authorized by an active language server".into(),
                ));
            }
            let primary = resolve_root(&roots, None)?.clone();
            let local = match primary.ssh {
                Some(_) => None,
                None => primary.path.canonicalize().ok().map(|r| (r, canon.clone())),
            };
            (primary, canon, local)
        } else {
            let root =
                resolve_target_root(&roots, req.root.as_deref(), req.worktree.as_deref()).await?;
            let rel = validate_rel_path(&req.path, false)?;
            let local = match root.ssh {
                Some(_) => None,
                None => resolve_local_existing(&root.path, &rel).ok(),
            };
            (root, rel, local)
        };
        let text = match (req.content.take(), &local) {
            (Some(content), _) => Some(content),
            (None, Some((_, file))) => tokio::fs::read(file)
                .await
                .ok()
                .filter(|b| b.len() <= MAX_EDITOR_BYTES)
                .and_then(|b| String::from_utf8(b).ok()),
            (None, None) => None,
        };
        Ok(Self {
            ext: extension(&rel),
            root,
            roots,
            rel,
            external,
            local,
            text,
        })
    }

    pub(super) fn rel_unix(&self) -> String {
        rel_to_unix(&self.rel)
    }

    /// The enabled language server for this file, if any (local workspaces only).
    pub(super) fn server(&self, mgr: &AppState) -> Option<PluginLsp> {
        self.local.as_ref()?;
        find_plugin_lsp(mgr, &self.ext)
    }

    /// Opens the document in `server`.
    pub(super) async fn open(
        &self,
        mgr: &AppState,
        server: &PluginLsp,
    ) -> Result<LspDocument, LspError> {
        let (Some((root, file)), Some(text)) = (&self.local, &self.text) else {
            return Err(LspError::InvalidUri(self.rel_unix()));
        };
        mgr.lsp_pool().open(root, &server.spec, file, text).await
    }

    /// Which root `path` (canonical) is in: this document's first.
    pub(super) fn locate(&self, path: &Path) -> Option<(&NamedLocalRoot, String)> {
        std::iter::once(&self.root)
            .chain(self.roots.iter().filter(|r| r.alias != self.root.alias))
            .filter(|r| r.ssh.is_none())
            .find_map(|r| {
                let canon = r.path.canonicalize().ok()?;
                Some((r, rel_to_unix(path.strip_prefix(canon).ok()?)))
            })
    }

    /// Root alias and path the editor opens `path` with. A file outside the workspace (stdlib,
    /// dependency) becomes readable, because a language server the user approved returned it.
    pub(super) fn address(
        &self,
        mgr: &AppState,
        project_root: &Path,
        path: &Path,
    ) -> Option<(String, String)> {
        let canon = path.canonicalize().ok()?;
        if let Some((root, rel)) = self.locate(&canon) {
            return Some((root.alias.clone(), rel));
        }
        if !canon.is_file() {
            return None;
        }
        let shown = canon.to_string_lossy().into_owned();
        mgr.lsp_pool().authorize_external_file(canon, project_root);
        Some((EXTERNAL_ROOT_ALIAS.to_string(), shown))
    }

    /// Maps up to `max` server locations, one per line, with a preview of each. The flag tells
    /// that there are more. Hands the target back because the files are read on another thread.
    pub(super) async fn map_locations(
        self,
        mgr: &AppState,
        project_root: PathBuf,
        locs: Vec<LspLocation>,
        max: usize,
    ) -> Result<(Self, Vec<DefinitionLocation>, bool), ApiError> {
        let mgr = Arc::clone(mgr);
        tokio::task::spawn_blocking(move || {
            let mut previews = Previews::default();
            if let (Some((_, file)), Some(text)) = (&self.local, &self.text) {
                previews.insert(file, text);
            }
            let mut addresses: HashMap<PathBuf, Option<(String, String)>> = HashMap::new();
            let mut seen = std::collections::HashSet::new();
            let mut out = Vec::new();
            let mut truncated = false;
            for loc in locs {
                let address = addresses
                    .entry(loc.path.clone())
                    .or_insert_with(|| self.address(&mgr, &project_root, &loc.path));
                let Some((root, path)) = address.clone() else {
                    continue;
                };
                if !seen.insert((root.clone(), path.clone(), loc.line)) {
                    continue;
                }
                if out.len() == max {
                    truncated = true;
                    break;
                }
                out.push(DefinitionLocation {
                    root,
                    path,
                    line: loc.line,
                    col: loc.col,
                    preview: previews.line(&loc.path, loc.line),
                    label: loc.label,
                });
            }
            (self, out, truncated)
        })
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))
    }
}

/// Lines of the files locations point to, each file read once.
#[derive(Default)]
struct Previews(HashMap<PathBuf, Vec<String>>);

impl Previews {
    fn insert(&mut self, path: &Path, text: &str) {
        self.0
            .insert(path.to_path_buf(), text.lines().map(trim_preview).collect());
    }

    fn line(&mut self, path: &Path, line_1based: u32) -> Option<String> {
        if !self.0.contains_key(path) {
            let small = std::fs::metadata(path).is_ok_and(|m| m.len() <= MAX_EDITOR_BYTES as u64);
            let text = if small {
                std::fs::read_to_string(path).unwrap_or_default()
            } else {
                String::new()
            };
            self.insert(path, &text);
        }
        self.0
            .get(path)?
            .get(line_1based.saturating_sub(1) as usize)
            .cloned()
    }
}

/// A language server declared by an enabled, approved plugin.
pub(super) struct PluginLsp {
    pub spec: LspServerSpec,
    /// For people.
    pub name: String,
}

fn find_plugin_lsp(mgr: &AppState, ext: &str) -> Option<PluginLsp> {
    if ext.is_empty() {
        return None;
    }
    for installed in mgr.registry().plugins.installed() {
        if !installed.active() {
            continue;
        }
        for ls in &installed.plugin.manifest.language_servers {
            if ls.handles_extension(ext) {
                return Some(PluginLsp {
                    name: ls.name.clone().unwrap_or_else(|| ls.id.clone()),
                    spec: LspServerSpec {
                        key: format!("{}:{}", installed.plugin.id(), ls.id),
                        command: ls.command.clone(),
                        args: ls.args.clone(),
                        env: ls.env.clone(),
                        language_id: ls.language_id.clone(),
                        root_markers: ls.root_markers.clone(),
                        initialization_options: ls.initialization_options.clone(),
                    },
                });
            }
        }
    }
    None
}

/// Fire-and-forget pre-warming of any plugin LSP matching `file_path` when opened in the editor.
pub(super) fn warm_up_lsp(
    mgr: AppState,
    workspace_root: PathBuf,
    file_path: PathBuf,
    content: String,
) {
    let Some(server) = find_plugin_lsp(&mgr, &extension(&file_path)) else {
        return;
    };
    tokio::spawn(async move {
        let Ok(canon_root) = workspace_root.canonicalize() else {
            return;
        };
        let _ = mgr
            .lsp_pool()
            .open(&canon_root, &server.spec, &file_path, &content)
            .await;
    });
}

/// Files below a local `root` changed through oort: running language servers hear about it before
/// they answer again.
pub(super) async fn files_changed(mgr: &AppState, root: &NamedLocalRoot) {
    if root.ssh.is_none()
        && let Ok(canon) = root.path.canonicalize()
    {
        mgr.lsp_pool().files_changed(&canon).await;
    }
}
