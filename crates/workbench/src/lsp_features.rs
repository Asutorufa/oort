//! Language server features of the editor besides navigation (#268): status and diagnostics,
//! hover, symbols, formatting and renaming. Each one needs a plugin LSP (local workspaces).

use std::path::PathBuf;
use std::time::Duration;

use oort_lsp::{LspDiagnostic, LspDocument, LspError, LspFeatures, apply_text_edits};
use serde::{Deserialize, Serialize};

use super::lsp_target::{NavRequest, NavTarget, PluginLsp};
use super::{
    MAX_EDITOR_BYTES, Workbench, WorkbenchError, check_writable, etag_hex, resolve_local_existing,
};

/// How long a first look waits for the diagnostics of new content.
const FRESH_WAIT: Duration = Duration::from_millis(1_500);
/// How long a follow-up waits for something new.
const FOLLOW_WAIT: Duration = Duration::from_secs(20);
const MAX_WORKSPACE_SYMBOLS: usize = 200;

fn lsp_error(err: LspError) -> WorkbenchError {
    match err {
        LspError::Rejected(m) => WorkbenchError::BadRequest(m),
        LspError::Unsupported(_) => WorkbenchError::BadRequest(err.to_string()),
        _ => WorkbenchError::BadGateway(err.to_string()),
    }
}

/// Resolves the document and opens it in its language server.
async fn open_document(
    ws: &Workbench,
    req: &mut NavRequest,
) -> Result<(NavTarget, LspDocument), WorkbenchError> {
    let target = NavTarget::resolve(ws, req).await?;
    let doc = open_target(ws, &target).await?;
    Ok((target, doc))
}

async fn open_target(ws: &Workbench, target: &NavTarget) -> Result<LspDocument, WorkbenchError> {
    let server = target.server(ws).ok_or_else(|| {
        WorkbenchError::BadRequest("no language server is available for this file".into())
    })?;
    target.open(ws, &server).await.map_err(lsp_error)
}

// ----- status and diagnostics ------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct SyncRequest {
    #[serde(flatten)]
    at: NavRequest,
    /// Token of the last answer: wait for something else to report.
    #[serde(default)]
    since: Option<String>,
    /// Files may have changed outside the editor (agent tools, Git).
    #[serde(default)]
    refresh: bool,
}

#[derive(Debug, Serialize)]
pub struct SyncResponse {
    /// `none` (heuristics only) | `failed` | `busy` (e.g. indexing) | `ready`
    status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    server: Option<String>,
    /// What the server is doing, or why it failed.
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
    token: String,
    features: LspFeatures,
    diagnostics: Vec<LspDiagnostic>,
}

/// Sends the editor's buffer to the language server and reports its status and diagnostics.
/// Gives up waiting for news when `closing` resolves.
pub async fn sync(
    ws: &Workbench,
    mut req: SyncRequest,
    closing: impl Future<Output = ()>,
) -> Result<SyncResponse, WorkbenchError> {
    let target = NavTarget::resolve(ws, &mut req.at).await?;
    let none = |status, server: Option<PluginLsp>, message| SyncResponse {
        status,
        server: server.map(|s| s.name),
        message,
        token: String::new(),
        features: LspFeatures::default(),
        diagnostics: Vec::new(),
    };
    let Some(server) = target.server(ws) else {
        return Ok(none("none", None, None));
    };
    if req.refresh {
        ws.files_changed(&target.root).await;
    }
    let doc = match target.open(ws, &server).await {
        Ok(doc) => doc,
        Err(err) => return Ok(none("failed", Some(server), Some(err.to_string()))),
    };
    let wait = match req.since {
        Some(_) => FOLLOW_WAIT,
        None => FRESH_WAIT,
    };
    let state = tokio::select! {
        state = doc.state(req.since.as_deref(), wait) => state,
        () = closing => {
            return Err(WorkbenchError::BadGateway("the server is shutting down".into()));
        }
    };
    Ok(SyncResponse {
        status: if state.progress.is_some() {
            "busy"
        } else {
            "ready"
        },
        server: Some(server.name),
        message: state.progress,
        token: state.token,
        features: state.features,
        diagnostics: state.diagnostics,
    })
}

#[derive(Debug, Serialize)]
pub struct ClosedResponse {
    ok: bool,
}

/// The editor closed a tab.
pub async fn close(ws: &Workbench, mut req: NavRequest) -> Result<ClosedResponse, WorkbenchError> {
    let target = NavTarget::resolve(ws, &mut req).await?;
    if let Some((_, file)) = &target.local {
        ws.lsp.close(file).await;
    }
    Ok(ClosedResponse { ok: true })
}

// ----- hover -----------------------------------------------------------------------------------

#[derive(Debug, Serialize)]
pub struct HoverResponse {
    /// Markdown.
    #[serde(skip_serializing_if = "Option::is_none")]
    contents: Option<String>,
}

pub async fn hover(ws: &Workbench, mut req: NavRequest) -> Result<HoverResponse, WorkbenchError> {
    let (_, doc) = open_document(ws, &mut req).await?;
    let contents = doc.hover(req.line, req.col).await.map_err(lsp_error)?;
    Ok(HoverResponse { contents })
}

// ----- symbols ---------------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct SymbolsRequest {
    /// The open document; it also selects the project whose symbols are searched.
    #[serde(flatten)]
    at: NavRequest,
    /// Search the whole project instead of outlining the document.
    #[serde(default)]
    query: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct SymbolEntry {
    name: String,
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    container: Option<String>,
    depth: u32,
    root: String,
    path: String,
    line: u32,
    col: u32,
}

#[derive(Debug, Serialize)]
pub struct SymbolsResponse {
    symbols: Vec<SymbolEntry>,
}

pub async fn symbols(
    ws: &Workbench,
    mut req: SymbolsRequest,
) -> Result<SymbolsResponse, WorkbenchError> {
    // The path the client knows the document by.
    let here = (req.at.root.clone().unwrap_or_default(), req.at.path.clone());
    let (target, doc) = open_document(ws, &mut req.at).await?;
    let found = match &req.query {
        Some(query) => {
            doc.workspace_symbols(query.trim(), MAX_WORKSPACE_SYMBOLS)
                .await
        }
        None => doc.symbols().await,
    }
    .map_err(lsp_error)?;
    let project_root = doc.project_root().to_path_buf();
    let symbols = found
        .into_iter()
        .filter_map(|s| {
            let (root, path) = match &s.path {
                Some(p) => target.address(ws, &project_root, p)?,
                None => here.clone(),
            };
            Some(SymbolEntry {
                name: s.name,
                kind: s.kind,
                container: s.container,
                depth: s.depth,
                root,
                path,
                line: s.line,
                col: s.col,
            })
        })
        .collect();
    Ok(SymbolsResponse { symbols })
}

// ----- formatting ------------------------------------------------------------------------------

#[derive(Debug, Serialize)]
pub struct FormatResponse {
    /// The formatted buffer. Nothing is written to disk.
    content: String,
    changed: bool,
}

/// `(tab size, insert spaces)` as the text already does it.
fn indentation(text: &str) -> (u32, bool) {
    let mut smallest = None;
    for line in text.lines().take(2_000) {
        if line.starts_with('\t') {
            return (4, false);
        }
        let spaces = line.len() - line.trim_start_matches(' ').len();
        // One space is the ` * ` of a comment.
        if spaces >= 2 && spaces < line.len() {
            smallest = Some(smallest.map_or(spaces, |s: usize| s.min(spaces)));
        }
    }
    (if smallest == Some(2) { 2 } else { 4 }, true)
}

pub async fn format_document(
    ws: &Workbench,
    mut req: NavRequest,
) -> Result<FormatResponse, WorkbenchError> {
    let (target, doc) = open_document(ws, &mut req).await?;
    let text = target.text.unwrap_or_default();
    let (tab_size, insert_spaces) = indentation(&text);
    let edits = doc
        .format(tab_size, insert_spaces)
        .await
        .map_err(lsp_error)?;
    let content = apply_text_edits(&text, &edits).map_err(lsp_error)?;
    Ok(FormatResponse {
        changed: content != text,
        content,
    })
}

// ----- rename ----------------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct RenameSymbolRequest {
    #[serde(flatten)]
    at: NavRequest,
    /// Without it, only checks that the symbol can be renamed.
    #[serde(default)]
    new_name: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct RenamedFile {
    root: String,
    path: String,
    etag: String,
    edits: usize,
}

#[derive(Debug, Serialize)]
pub struct RenameSymbolResponse {
    ok: bool,
    files: Vec<RenamedFile>,
}

struct PlannedWrite {
    file: PathBuf,
    before: String,
    after: String,
}

/// Renames a symbol everywhere and writes the files. All of them are checked before the first is
/// written: a file with unsaved edits, outside the workspace or in a read-only root stops it.
pub async fn rename_symbol(
    ws: &Workbench,
    mut req: RenameSymbolRequest,
) -> Result<RenameSymbolResponse, WorkbenchError> {
    let target = NavTarget::resolve(ws, &mut req.at).await?;
    let (line, col) = (req.at.line, req.at.col);
    if target.external {
        return Err(WorkbenchError::Forbidden(
            "symbols of external files cannot be renamed".into(),
        ));
    }
    check_writable(&target.root)?;
    // Agent edits a moment ago must be part of what is renamed.
    ws.files_changed(&target.root).await;
    let doc = open_target(ws, &target).await?;
    let Some(new_name) = req.new_name.as_deref().map(str::trim) else {
        return Ok(RenameSymbolResponse {
            ok: doc.can_rename(line, col).await.map_err(lsp_error)?,
            files: Vec::new(),
        });
    };
    if new_name.is_empty() {
        return Err(WorkbenchError::BadRequest("a new name is required".into()));
    }

    let edits = doc.rename(line, col, new_name).await.map_err(lsp_error)?;
    let mut plan = Vec::new();
    let mut files = Vec::new();
    for f in edits {
        let shown = f.path.display().to_string();
        let file = f
            .path
            .canonicalize()
            .map_err(|e| WorkbenchError::BadRequest(format!("{shown}: {e}")))?;
        let (root, rel) = target.locate(&file).ok_or_else(|| {
            WorkbenchError::Forbidden(format!(
                "`{shown}` is outside the workspace; nothing was renamed"
            ))
        })?;
        check_writable(root)?;
        // The canonical path is inside the root, but go through the common check all the same.
        let (_, file) = resolve_local_existing(&root.path, rel.as_ref())?;
        let before = tokio::fs::read_to_string(&file)
            .await
            .map_err(|e| WorkbenchError::BadRequest(format!("{shown}: {e}")))?;
        if !doc.server_sees(&f.path, &before).await {
            return Err(WorkbenchError::Conflict(format!(
                "`{rel}` has unsaved or newer changes; save it and rename again"
            )));
        }
        let after = apply_text_edits(&before, &f.edits).map_err(lsp_error)?;
        if after.len() > MAX_EDITOR_BYTES.max(before.len()) {
            return Err(WorkbenchError::BadRequest(format!(
                "`{rel}` would become too large"
            )));
        }
        files.push(RenamedFile {
            root: root.alias.clone(),
            path: rel,
            etag: etag_hex(after.as_bytes()),
            edits: f.edits.len(),
        });
        plan.push(PlannedWrite {
            file,
            before,
            after,
        });
    }

    for (i, write) in plan.iter().enumerate() {
        if let Err(err) = tokio::fs::write(&write.file, &write.after).await {
            // Half a rename does not compile: put back what was written.
            for done in &plan[..=i] {
                if let Err(err) = tokio::fs::write(&done.file, &done.before).await {
                    tracing::warn!(file = %done.file.display(), %err, "could not undo a rename");
                }
            }
            return Err(WorkbenchError::Internal(format!(
                "{}: {err}; nothing was renamed",
                write.file.display()
            )));
        }
    }
    for write in &plan {
        ws.lsp.file_saved(&write.file, &write.after).await;
    }
    Ok(RenameSymbolResponse {
        ok: !files.is_empty(),
        files,
    })
}

#[cfg(test)]
mod tests {
    use super::indentation;

    #[test]
    fn follows_the_indentation_of_the_text() {
        assert_eq!(indentation("a {\n  b\n    c\n}"), (2, true));
        assert_eq!(indentation("/*\n * x\n */\nfn a() {\n    b\n}"), (4, true));
        assert_eq!(indentation("func a() {\n\tb\n}"), (4, false));
        assert_eq!(indentation(""), (4, true));
    }
}
