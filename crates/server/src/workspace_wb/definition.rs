//! Code navigation (`POST /sessions/{id}/workspace/definition`) (#240):
//!
//! 1. **Plugin LSP** (local workspaces): if an enabled, approved plugin declares a matching
//!    `[[language_servers]]` for this file's extension, queries `textDocument/definition` via
//!    [`oort_lsp::LspPool`].
//! 2. **Import / module path resolution**: resolves relative imports (`import ... from`, `mod foo;`,
//!    `use crate::...`, `from .foo import`, `#include "..."`) directly to target files.
//! 3. **Heuristic symbol definition search**: falls back to same-file + workspace-wide language
//!    definition patterns (works on both local and SSH workspaces without any LSP installed).

use std::path::{Path, PathBuf};

use axum::extract::{Json, Path as AxumPath, State};
use oort_lsp::LspServerSpec;
use serde::{Deserialize, Serialize};

use crate::api::ApiError;
use crate::mentions::NamedLocalRoot;

use super::definition_heuristic::{
    build_definition_regex, dedup_locations, is_searchable_symbol, resolve_import_target,
    search_local_definitions, search_ssh_definitions, trim_preview,
};
use super::{
    ApiResult, AppState, MAX_EDITOR_BYTES, rel_to_unix, resolve_local_existing, resolve_root,
    validate_rel_path,
};

/// Virtual root alias for read-only external files (e.g. Go stdlib, `go/pkg/mod`, Cargo registry)
/// explicitly returned by an approved LSP server.
pub(super) const EXTERNAL_ROOT_ALIAS: &str = "__external__";

pub(super) const MAX_LOCATIONS: usize = 30;
#[derive(Debug, Deserialize)]
pub(super) struct DefinitionRequest {
    #[serde(default)]
    pub root: Option<String>,
    pub path: String,
    /// 1-based line number.
    pub line: u32,
    /// 1-based UTF-16 column number.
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
}

#[derive(Debug, Serialize)]
pub(super) struct DefinitionResponse {
    pub locations: Vec<DefinitionLocation>,
    /// `"lsp"` | `"import"` | `"heuristic"` | `"none"`
    pub source: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
}

/// Fire-and-forget pre-warming of any plugin LSP matching `file_path` when opened in the editor.
pub(super) fn warm_up_lsp(
    mgr: AppState,
    workspace_root: PathBuf,
    file_path: PathBuf,
    content: String,
) {
    let ext = file_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let Some(spec) = find_plugin_lsp(&mgr, &ext) else {
        return;
    };
    tokio::spawn(async move {
        let Ok(canon_root) = workspace_root.canonicalize() else {
            return;
        };
        mgr.lsp_pool()
            .warm_up(&canon_root, &spec, &file_path, &content)
            .await;
    });
}

pub(super) async fn resolve_definition(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<DefinitionRequest>,
) -> ApiResult<DefinitionResponse> {
    let roots = mgr.session_local_roots(&id).await?;

    // Chained go-to-definition inside an LSP-authorized external stdlib / dependency file.
    if req.root.as_deref() == Some(EXTERNAL_ROOT_ALIAS) {
        return resolve_external_definition(&mgr, &roots, req).await;
    }

    let root = resolve_root(&roots, req.root.as_deref())?;
    let rel = validate_rel_path(&req.path, false)?;
    let rel_unix = rel_to_unix(&rel);
    let ext = rel
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    // Load file text (preferring unsaved buffer from editor).
    let file_text = match req.content {
        Some(c) => Some(c),
        None if root.ssh.is_none() => {
            if let Ok((_, full)) = resolve_local_existing(&root.path, &rel) {
                tokio::fs::read(&full)
                    .await
                    .ok()
                    .filter(|b| b.len() <= MAX_EDITOR_BYTES)
                    .and_then(|b| String::from_utf8(b).ok())
            } else {
                None
            }
        }
        None => None,
    };

    // 1. Plugin LSP (local workspaces only).
    if root.ssh.is_none()
        && let Some(spec) = find_plugin_lsp(&mgr, &ext)
        && let Ok((canon_root, full_path)) = resolve_local_existing(&root.path, &rel)
        && let Some(text) = file_text.as_deref()
    {
        match mgr
            .lsp_pool()
            .goto_definition(&canon_root, &spec, &full_path, text, req.line, req.col)
            .await
        {
            Ok(lsp_locs) if !lsp_locs.is_empty() => {
                let mut mapped = Vec::new();
                for loc in lsp_locs {
                    if let Some(dl) = map_lsp_location(&mgr, &roots, root, &loc) {
                        mapped.push(dl);
                    }
                }
                if !mapped.is_empty() {
                    dedup_locations(&mut mapped);
                    return Ok(Json(DefinitionResponse {
                        locations: mapped,
                        source: "lsp",
                        server: Some(spec.key),
                    }));
                }
            }
            Ok(_) => {}
            Err(err) => {
                tracing::debug!(server = %spec.key, %err, "LSP definition failed; falling back to heuristic");
            }
        }
    }

    // 2. Import / module path resolution (local workspaces).
    let current_line = req.line_text.as_deref().or_else(|| {
        file_text
            .as_deref()
            .and_then(|t| t.lines().nth(req.line.saturating_sub(1) as usize))
    });
    if root.ssh.is_none()
        && let Some(line_text) = current_line
        && let Ok((canon_root, _)) = resolve_local_existing(&root.path, &rel)
        && let Some(target_rel) = resolve_import_target(&canon_root, &rel, &ext, line_text)
    {
        return Ok(Json(DefinitionResponse {
            locations: vec![DefinitionLocation {
                root: root.alias.clone(),
                path: rel_to_unix(&target_rel),
                line: 1,
                col: 1,
                preview: Some(line_text.trim().to_string()),
            }],
            source: "import",
            server: None,
        }));
    }

    // 3. Heuristic symbol definition search (local + SSH).
    let symbol = req
        .symbol
        .as_deref()
        .map(str::trim)
        .filter(|s| is_searchable_symbol(s));
    let Some(symbol) = symbol else {
        return Ok(Json(DefinitionResponse {
            locations: Vec::new(),
            source: "none",
            server: None,
        }));
    };

    let def_re = build_definition_regex(symbol, &ext);
    let mut locations = Vec::new();

    // 3a. Same-file definitions first.
    if let Some(text) = file_text.as_deref() {
        for (idx, line) in text.lines().enumerate() {
            let ln = (idx + 1) as u32;
            if ln == req.line {
                continue;
            }
            if def_re.is_match(line) {
                let col = line.find(symbol).map(|i| (i + 1) as u32).unwrap_or(1);
                locations.push(DefinitionLocation {
                    root: root.alias.clone(),
                    path: rel_unix.clone(),
                    line: ln,
                    col,
                    preview: Some(trim_preview(line)),
                });
            }
        }
    }

    // 3b. Workspace-wide definition search if not found in the current file.
    if locations.is_empty() {
        if root.ssh.is_some() {
            locations = search_ssh_definitions(root, symbol, &ext, &rel_unix).await;
        } else if let Ok(canon_root) = root.path.canonicalize() {
            let root_alias = root.alias.clone();
            let sym_owned = symbol.to_string();
            let ext_owned = ext.clone();
            let cur_rel = rel_unix.clone();
            let text_clone = file_text.clone();
            locations = tokio::task::spawn_blocking(move || {
                search_local_definitions(
                    &canon_root,
                    &root_alias,
                    &sym_owned,
                    &ext_owned,
                    &cur_rel,
                    text_clone.as_deref(),
                )
            })
            .await
            .unwrap_or_default();
        }
    }

    dedup_locations(&mut locations);
    locations.truncate(MAX_LOCATIONS);
    let source = if locations.is_empty() {
        "none"
    } else {
        "heuristic"
    };
    Ok(Json(DefinitionResponse {
        locations,
        source,
        server: None,
    }))
}

fn find_plugin_lsp(mgr: &AppState, ext: &str) -> Option<LspServerSpec> {
    if ext.is_empty() {
        return None;
    }
    for installed in mgr.registry().plugins.installed() {
        if !installed.active() {
            continue;
        }
        for ls in &installed.plugin.manifest.language_servers {
            if ls.handles_extension(ext) {
                return Some(LspServerSpec {
                    key: format!("{}:{}", installed.plugin.id(), ls.id),
                    command: ls.command.clone(),
                    args: ls.args.clone(),
                    env: ls.env.clone(),
                    language_id: ls.language_id.clone(),
                    root_markers: ls.root_markers.clone(),
                    initialization_options: ls.initialization_options.clone(),
                });
            }
        }
    }
    None
}

async fn resolve_external_definition(
    mgr: &AppState,
    roots: &[NamedLocalRoot],
    req: DefinitionRequest,
) -> ApiResult<DefinitionResponse> {
    let canon = Path::new(req.path.trim())
        .canonicalize()
        .map_err(|_| ApiError::NotFound("external file not found".into()))?;
    if !mgr.lsp_pool().is_authorized_external(&canon) {
        return Err(ApiError::Forbidden(
            "external file is not authorized by an active language server".into(),
        ));
    }
    let primary = resolve_root(roots, None)?;
    if primary.ssh.is_some() {
        return Ok(Json(DefinitionResponse {
            locations: Vec::new(),
            source: "none",
            server: None,
        }));
    }
    let ext = canon
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let Some(spec) = find_plugin_lsp(mgr, &ext) else {
        return Ok(Json(DefinitionResponse {
            locations: Vec::new(),
            source: "none",
            server: None,
        }));
    };
    let text = match req.content {
        Some(c) => c,
        None => tokio::fs::read_to_string(&canon)
            .await
            .map_err(|e| ApiError::BadRequest(e.to_string()))?,
    };
    let Ok(canon_root) = primary.path.canonicalize() else {
        return Ok(Json(DefinitionResponse {
            locations: Vec::new(),
            source: "none",
            server: None,
        }));
    };
    match mgr
        .lsp_pool()
        .goto_definition(&canon_root, &spec, &canon, &text, req.line, req.col)
        .await
    {
        Ok(lsp_locs) => {
            let mut mapped: Vec<_> = lsp_locs
                .iter()
                .filter_map(|loc| map_lsp_location(mgr, roots, primary, loc))
                .collect();
            dedup_locations(&mut mapped);
            let source = if mapped.is_empty() { "none" } else { "lsp" };
            Ok(Json(DefinitionResponse {
                locations: mapped,
                source,
                server: Some(spec.key),
            }))
        }
        Err(err) => {
            tracing::debug!(server = %spec.key, %err, "LSP definition failed for external file");
            Ok(Json(DefinitionResponse {
                locations: Vec::new(),
                source: "none",
                server: None,
            }))
        }
    }
}

fn map_lsp_location(
    mgr: &AppState,
    roots: &[NamedLocalRoot],
    current_root: &NamedLocalRoot,
    loc: &oort_lsp::LspLocation,
) -> Option<DefinitionLocation> {
    let target_canon = loc.path.canonicalize().ok()?;
    let ordered =
        std::iter::once(current_root).chain(roots.iter().filter(|r| r.alias != current_root.alias));
    for r in ordered {
        if r.ssh.is_some() {
            continue;
        }
        let Ok(r_canon) = r.path.canonicalize() else {
            continue;
        };
        if let Ok(rel) = target_canon.strip_prefix(&r_canon) {
            let preview = read_line_preview(&target_canon, loc.line);
            return Some(DefinitionLocation {
                root: r.alias.clone(),
                path: rel_to_unix(rel),
                line: loc.line,
                col: loc.col,
                preview,
            });
        }
    }
    // External stdlib / third-party library file returned by the LSP: authorize read-only viewing.
    if target_canon.is_file() {
        mgr.lsp_pool().authorize_external_file(target_canon.clone());
        let preview = read_line_preview(&target_canon, loc.line);
        return Some(DefinitionLocation {
            root: EXTERNAL_ROOT_ALIAS.to_string(),
            path: target_canon.to_string_lossy().into_owned(),
            line: loc.line,
            col: loc.col,
            preview,
        });
    }
    None
}

fn read_line_preview(path: &Path, line_1based: u32) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    if bytes.len() > MAX_EDITOR_BYTES {
        return None;
    }
    let text = String::from_utf8(bytes).ok()?;
    text.lines()
        .nth(line_1based.saturating_sub(1) as usize)
        .map(trim_preview)
}
