//! Go to definition (`POST /sessions/{id}/workspace/definition`) (#240):
//!
//! 1. **Plugin LSP** (local workspaces): if an enabled, approved plugin declares a matching
//!    `[[language_servers]]` for this file's extension, queries `textDocument/definition` via
//!    [`oort_lsp::LspPool`].
//! 2. **Import / module path resolution**: resolves relative imports (`import ... from`, `mod foo;`,
//!    `use crate::...`, `from .foo import`, `#include "..."`) directly to target files.
//! 3. **Heuristic symbol definition search**: falls back to same-file + workspace-wide language
//!    definition patterns (works on both local and SSH workspaces without any LSP installed).

use axum::extract::{Json, Path as AxumPath, State};
use oort_lsp::LspNav;

use super::definition_heuristic::{
    build_definition_regex, dedup_locations, is_searchable_symbol, resolve_import_target,
    search_local_definitions, search_ssh_definitions, symbol_col, trim_preview,
};
use super::lsp_target::{DefinitionLocation, DefinitionResponse, NavRequest, NavTarget};
use super::navigation::query_lsp;
use super::{ApiResult, AppState, rel_to_unix};

pub(super) const MAX_LOCATIONS: usize = 30;

pub(super) async fn resolve_definition(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(mut req): Json<NavRequest>,
) -> ApiResult<DefinitionResponse> {
    let target = NavTarget::resolve(&mgr, &id, &mut req).await?;

    // 1. Plugin LSP (local workspaces only), also for chained lookups inside an LSP-authorized
    //    external stdlib / dependency file.
    let (target, found) = query_lsp(&mgr, target, LspNav::Definition, &req, MAX_LOCATIONS).await?;
    if let Some(found) = found
        && !found.locations.is_empty()
    {
        return Ok(Json(found));
    }
    if target.external {
        return Ok(Json(DefinitionResponse::none()));
    }
    let root = &target.root;
    let ext = target.ext.as_str();
    let rel_unix = target.rel_unix();

    // 2. Import / module path resolution (local workspaces).
    let current_line = req.line_text.as_deref().or_else(|| {
        target
            .text
            .as_deref()
            .and_then(|t| t.lines().nth(req.line.saturating_sub(1) as usize))
    });
    if let Some(line_text) = current_line
        && let Some((canon_root, _)) = &target.local
        && let Some(target_rel) = resolve_import_target(canon_root, &target.rel, ext, line_text)
    {
        return Ok(Json(DefinitionResponse {
            locations: vec![DefinitionLocation {
                root: root.alias.clone(),
                path: rel_to_unix(&target_rel),
                line: 1,
                col: 1,
                preview: Some(line_text.trim().to_string()),
                label: None,
            }],
            source: "import",
            server: None,
            truncated: false,
        }));
    }

    // 3. Heuristic symbol definition search (local + SSH).
    let symbol = req
        .symbol
        .as_deref()
        .map(str::trim)
        .filter(|s| is_searchable_symbol(s));
    let Some(symbol) = symbol else {
        return Ok(Json(DefinitionResponse::none()));
    };

    let def_re = build_definition_regex(symbol, ext);
    let mut locations = Vec::new();

    // 3a. Same-file definitions first.
    if let Some(text) = target.text.as_deref() {
        for (idx, line) in text.lines().enumerate() {
            if def_re.is_match(line) {
                locations.push(DefinitionLocation {
                    root: root.alias.clone(),
                    path: rel_unix.clone(),
                    line: (idx + 1) as u32,
                    col: symbol_col(line, symbol),
                    preview: Some(trim_preview(line)),
                    label: None,
                });
            }
        }
        // On a definition that is the answer (and the editor then shows its references).
        if let Some(here) = locations.iter().position(|l| {
            l.line == req.line
                && (l.col..=l.col + symbol.encode_utf16().count() as u32).contains(&req.col)
        }) {
            locations = vec![locations.swap_remove(here)];
        } else {
            locations.retain(|l| l.line != req.line);
        }
    }

    // 3b. Workspace-wide definition search if not found in the current file.
    if locations.is_empty() {
        if root.ssh.is_some() {
            locations = search_ssh_definitions(root, symbol, ext, &rel_unix).await;
        } else if let Ok(canon_root) = root.path.canonicalize() {
            let root_alias = root.alias.clone();
            let sym_owned = symbol.to_string();
            let ext_owned = ext.to_string();
            let cur_rel = rel_unix.clone();
            let text_clone = target.text.clone();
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
    let truncated = locations.len() > MAX_LOCATIONS;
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
        truncated,
    }))
}
