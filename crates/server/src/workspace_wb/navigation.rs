//! References, implementations, type definitions and calls (#268).
//!
//! `POST …/workspace/references` answers from the plugin LSP, or searches the identifier when
//! there is none (SSH workspaces, languages without a server). The other requests need a server.

use axum::extract::{Json, Path as AxumPath, State};
use oort_lsp::LspNav;
use regex::Regex;
use serde::Deserialize;

use crate::api::ApiError;

use super::definition_heuristic::{is_searchable_symbol, trim_preview, walk_code_files};
use super::lsp_target::{DefinitionLocation, DefinitionResponse, NavRequest, NavTarget};
use super::{ApiResult, AppState, GIT_TIMEOUT, git_for};

/// Well above definitions: a common function easily has a hundred callers.
pub(super) const MAX_REFERENCES: usize = 300;

/// Asks the document's language server. `None` when there is none or it cannot answer.
pub(super) async fn query_lsp(
    mgr: &AppState,
    target: NavTarget,
    nav: LspNav,
    req: &NavRequest,
    max: usize,
) -> Result<(NavTarget, Option<DefinitionResponse>), ApiError> {
    let Some(server) = target.server(mgr) else {
        return Ok((target, None));
    };
    let answer = async {
        let doc = target.open(mgr, &server).await?;
        let locs = doc.navigate(nav, req.line, req.col).await?;
        Ok::<_, oort_lsp::LspError>((doc.project_root().to_path_buf(), locs))
    };
    let (project_root, mut locs) = match answer.await {
        Ok(found) => found,
        Err(err) => {
            tracing::debug!(server = %server.spec.key, ?nav, %err, "LSP request failed");
            return Ok((target, None));
        }
    };
    if nav != LspNav::Definition {
        // This file first, then file by file.
        let here = target.local.as_ref().map(|(_, file)| file.clone());
        locs.sort_by(|a, b| {
            let elsewhere = |p| here.as_ref() != Some(p);
            (elsewhere(&a.path), &a.path, a.line, a.col).cmp(&(
                elsewhere(&b.path),
                &b.path,
                b.line,
                b.col,
            ))
        });
    }
    let (target, locations, truncated) = target.map_locations(mgr, project_root, locs, max).await?;
    let found = DefinitionResponse {
        source: if locations.is_empty() { "none" } else { "lsp" },
        locations,
        server: Some(server.spec.key),
        truncated,
    };
    Ok((target, Some(found)))
}

pub(super) async fn find_references(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(mut req): Json<NavRequest>,
) -> ApiResult<DefinitionResponse> {
    let target = NavTarget::resolve(&mgr, &id, &mut req).await?;
    let (target, found) = query_lsp(&mgr, target, LspNav::References, &req, MAX_REFERENCES).await?;
    if let Some(found) = found
        && !found.locations.is_empty()
    {
        return Ok(Json(found));
    }
    let symbol = req.symbol.as_deref().map(str::trim).unwrap_or("");
    if target.external || !is_searchable_symbol(symbol) {
        return Ok(Json(DefinitionResponse::none()));
    }

    let mut locations = if target.root.ssh.is_some() {
        search_ssh_references(&target, symbol).await
    } else {
        let symbol = symbol.to_string();
        tokio::task::spawn_blocking(move || search_local_references(&target, &symbol))
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?
    };
    let truncated = locations.len() > MAX_REFERENCES;
    locations.truncate(MAX_REFERENCES);
    Ok(Json(DefinitionResponse {
        source: if locations.is_empty() {
            "none"
        } else {
            "heuristic"
        },
        locations,
        server: None,
        truncated,
    }))
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum NavKind {
    Implementation,
    TypeDefinition,
    IncomingCalls,
    OutgoingCalls,
}

#[derive(Debug, Deserialize)]
pub(super) struct NavigateRequest {
    kind: NavKind,
    #[serde(flatten)]
    at: NavRequest,
}

pub(super) async fn navigate(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(NavigateRequest { kind, mut at }): Json<NavigateRequest>,
) -> ApiResult<DefinitionResponse> {
    let target = NavTarget::resolve(&mgr, &id, &mut at).await?;
    let nav = match kind {
        NavKind::Implementation => LspNav::Implementation,
        NavKind::TypeDefinition => LspNav::TypeDefinition,
        NavKind::IncomingCalls => LspNav::IncomingCalls,
        NavKind::OutgoingCalls => LspNav::OutgoingCalls,
    };
    let (_, found) = query_lsp(&mgr, target, nav, &at, MAX_REFERENCES).await?;
    Ok(Json(found.unwrap_or_else(DefinitionResponse::none)))
}

/// Matches `symbol` as a whole identifier (`$` belongs to identifiers, unlike in `\b`).
fn identifier_regex(symbol: &str) -> Regex {
    Regex::new(&format!(
        r"(?:^|[^A-Za-z0-9_$])({})(?:[^A-Za-z0-9_$]|$)",
        regex::escape(symbol)
    ))
    .expect("an escaped identifier is a valid pattern")
}

fn reference_at(
    root: &str,
    path: &str,
    line_no: u32,
    line: &str,
    re: &Regex,
) -> Option<DefinitionLocation> {
    let at = re.captures(line)?.get(1)?.start();
    Some(DefinitionLocation {
        root: root.to_string(),
        path: path.to_string(),
        line: line_no,
        col: line[..at].encode_utf16().count() as u32 + 1,
        preview: Some(trim_preview(line)),
        label: None,
    })
}

/// This file first, then files of the same language.
fn sort_references(locs: &mut [DefinitionLocation], here: &str, ext: &str) {
    let rank = |l: &DefinitionLocation| {
        if l.path == here {
            0
        } else if l.path.rsplit_once('.').is_some_and(|(_, e)| e == ext) {
            1
        } else {
            2
        }
    };
    locs.sort_by(|a, b| (rank(a), &a.path, a.line).cmp(&(rank(b), &b.path, b.line)));
}

fn search_local_references(target: &NavTarget, symbol: &str) -> Vec<DefinitionLocation> {
    let Ok(canon_root) = target.root.path.canonicalize() else {
        return Vec::new();
    };
    let re = identifier_regex(symbol);
    let here = target.rel_unix();
    let mut out = Vec::new();
    let mut scan = |path: &str, text: &str| {
        if text.contains(symbol) {
            out.extend(text.lines().enumerate().filter_map(|(i, line)| {
                reference_at(&target.root.alias, path, i as u32 + 1, line, &re)
            }));
        }
        out.len() <= MAX_REFERENCES
    };
    // The open buffer stands in for its file.
    let buffer = target.text.as_deref();
    if buffer.is_none_or(|text| scan(&here, text)) {
        walk_code_files(&canon_root, |path, _, text| {
            (path == here && buffer.is_some()) || scan(path, text)
        });
    }
    sort_references(&mut out, &here, &target.ext);
    out
}

async fn search_ssh_references(target: &NavTarget, symbol: &str) -> Vec<DefinitionLocation> {
    // Fast over the existing SSH transport, and respects .gitignore.
    let args = ["grep", "-n", "-I", "-w", "-F", "-e", symbol];
    let Some(out) = git_for(&target.root, &args, None, GIT_TIMEOUT).await else {
        return Vec::new();
    };
    let re = identifier_regex(symbol);
    let mut locs: Vec<_> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|row| {
            let mut parts = row.splitn(3, ':');
            let (path, line_no, code) = (parts.next()?, parts.next()?, parts.next()?);
            reference_at(&target.root.alias, path, line_no.parse().ok()?, code, &re)
        })
        .take(MAX_REFERENCES + 1)
        .collect();
    sort_references(&mut locs, &target.rel_unix(), &target.ext);
    locs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_whole_identifiers_only() {
        let re = identifier_regex("foo");
        let at = |line: &str| reference_at("", "a.ts", 1, line, &re).map(|l| l.col);
        assert_eq!(at("foo();"), Some(1));
        assert_eq!(at("const é = foo;"), Some(11));
        assert_eq!(at("x.foo"), Some(3));
        assert_eq!(at("$foo + foo_bar + food"), None);
        assert_eq!(at("food(foo)"), Some(6));
    }

    #[test]
    fn lists_the_current_file_and_language_first() {
        let loc = |path: &str, line| DefinitionLocation {
            root: String::new(),
            path: path.into(),
            line,
            col: 1,
            preview: None,
            label: None,
        };
        let mut locs = [
            loc("a.py", 1),
            loc("a.rs", 2),
            loc("z.rs", 9),
            loc("z.rs", 3),
        ];
        sort_references(&mut locs, "z.rs", "rs");
        let order: Vec<_> = locs.iter().map(|l| (l.path.as_str(), l.line)).collect();
        assert_eq!(order, [("z.rs", 3), ("z.rs", 9), ("a.rs", 2), ("a.py", 1)]);
    }
}
