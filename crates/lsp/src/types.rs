//! Protocol-independent results: 1-based lines and UTF-16 columns, native paths (#240, #268).

use std::path::PathBuf;

use async_lsp::lsp_types::{
    CallHierarchyIncomingCall, CallHierarchyOutgoingCall, Diagnostic, DiagnosticSeverity,
    DocumentChangeOperation, DocumentChanges, DocumentSymbol, DocumentSymbolResponse,
    GotoDefinitionResponse, Hover, HoverContents, Location, LocationLink, MarkedString,
    NumberOrString, OneOf, Range, SymbolKind, TextEdit, Url, WorkspaceEdit,
    WorkspaceSymbolResponse,
};
use serde::Serialize;

use crate::LspError;

const MAX_DIAGNOSTICS_PER_FILE: usize = 500;
const MAX_SYMBOLS: usize = 5_000;
const MAX_HOVER_BYTES: usize = 16 * 1024;

/// Normalized location returned by an LSP server (1-based line and UTF-16 column).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspLocation {
    pub path: PathBuf,
    pub line: u32,
    pub col: u32,
    pub end_line: u32,
    pub end_col: u32,
    /// Name of the symbol there, when the request reports one (call hierarchy).
    pub label: Option<String>,
}

/// A navigation request answered with locations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LspNav {
    Definition,
    References,
    Implementation,
    TypeDefinition,
    IncomingCalls,
    OutgoingCalls,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LspDiagnostic {
    pub line: u32,
    pub col: u32,
    pub end_line: u32,
    pub end_col: u32,
    /// `error` | `warning` | `info` | `hint`
    pub severity: &'static str,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspSymbol {
    pub name: String,
    pub kind: &'static str,
    pub container: Option<String>,
    /// Nesting level in the outline of a document.
    pub depth: u32,
    pub line: u32,
    pub col: u32,
    /// Set for workspace symbols.
    pub path: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspTextEdit {
    pub line: u32,
    pub col: u32,
    pub end_line: u32,
    pub end_col: u32,
    pub new_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspFileEdit {
    pub path: PathBuf,
    pub edits: Vec<LspTextEdit>,
}

/// Optional requests the running server supports.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct LspFeatures {
    pub references: bool,
    pub implementation: bool,
    pub type_definition: bool,
    pub call_hierarchy: bool,
    pub hover: bool,
    pub document_symbols: bool,
    pub workspace_symbols: bool,
    pub formatting: bool,
    pub rename: bool,
}

/// State of the server for one document.
#[derive(Debug, Clone)]
pub struct LspDocumentState {
    /// Changes whenever anything below does.
    pub token: String,
    /// Title of the work in progress (e.g. `Indexing`), if any.
    pub progress: Option<String>,
    pub features: LspFeatures,
    pub diagnostics: Vec<LspDiagnostic>,
}

pub(crate) fn locations_from_goto(resp: Option<GotoDefinitionResponse>) -> Vec<LspLocation> {
    match resp {
        None => Vec::new(),
        Some(GotoDefinitionResponse::Scalar(loc)) => location(loc).into_iter().collect(),
        Some(GotoDefinitionResponse::Array(locs)) => locations(locs),
        Some(GotoDefinitionResponse::Link(links)) => links
            .into_iter()
            .filter_map(
                |LocationLink {
                     target_uri,
                     target_selection_range,
                     ..
                 }| at(&target_uri, target_selection_range, None),
            )
            .collect(),
    }
}

pub(crate) fn locations(locs: Vec<Location>) -> Vec<LspLocation> {
    locs.into_iter().filter_map(location).collect()
}

fn location(loc: Location) -> Option<LspLocation> {
    at(&loc.uri, loc.range, None)
}

fn at(uri: &Url, r: Range, label: Option<String>) -> Option<LspLocation> {
    Some(LspLocation {
        path: uri.to_file_path().ok()?,
        line: r.start.line + 1,
        col: r.start.character + 1,
        end_line: r.end.line + 1,
        end_col: r.end.character + 1,
        label,
    })
}

/// One location per call site.
pub(crate) fn incoming_calls(calls: Vec<CallHierarchyIncomingCall>) -> Vec<LspLocation> {
    calls
        .into_iter()
        .flat_map(|c| {
            let ranges = if c.from_ranges.is_empty() {
                vec![c.from.selection_range]
            } else {
                c.from_ranges
            };
            ranges
                .into_iter()
                .filter_map(|r| at(&c.from.uri, r, Some(c.from.name.clone())))
                .collect::<Vec<_>>()
        })
        .collect()
}

/// The functions called.
pub(crate) fn outgoing_calls(calls: Vec<CallHierarchyOutgoingCall>) -> Vec<LspLocation> {
    calls
        .into_iter()
        .filter_map(|c| at(&c.to.uri, c.to.selection_range, Some(c.to.name)))
        .collect()
}

pub(crate) fn diagnostics(items: Vec<Diagnostic>) -> Vec<LspDiagnostic> {
    let mut out: Vec<_> = items
        .into_iter()
        .map(|d| LspDiagnostic {
            line: d.range.start.line + 1,
            col: d.range.start.character + 1,
            end_line: d.range.end.line + 1,
            end_col: d.range.end.character + 1,
            severity: match d.severity {
                Some(DiagnosticSeverity::WARNING) => "warning",
                Some(DiagnosticSeverity::INFORMATION) => "info",
                Some(DiagnosticSeverity::HINT) => "hint",
                _ => "error",
            },
            message: d.message,
            source: d.source,
            code: d.code.map(|c| match c {
                NumberOrString::Number(n) => n.to_string(),
                NumberOrString::String(s) => s,
            }),
        })
        .collect();
    // Errors survive the cap first.
    out.sort_by_key(|d| (severity_rank(d.severity), d.line, d.col));
    out.truncate(MAX_DIAGNOSTICS_PER_FILE);
    out.sort_by_key(|d| (d.line, severity_rank(d.severity), d.col));
    out
}

fn severity_rank(s: &str) -> u8 {
    match s {
        "error" => 0,
        "warning" => 1,
        "info" => 2,
        _ => 3,
    }
}

/// Hover contents as Markdown, or `None` when there is nothing to show.
pub(crate) fn hover_markdown(hover: Hover) -> Option<String> {
    let marked = |m: MarkedString| match m {
        MarkedString::String(s) => s,
        MarkedString::LanguageString(l) => format!("```{}\n{}\n```", l.language, l.value),
    };
    let mut text = match hover.contents {
        HoverContents::Scalar(m) => marked(m),
        HoverContents::Array(ms) => ms.into_iter().map(marked).collect::<Vec<_>>().join("\n\n"),
        HoverContents::Markup(m) => m.value,
    };
    if text.len() > MAX_HOVER_BYTES {
        let mut end = MAX_HOVER_BYTES;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push('…');
    }
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

pub(crate) fn document_symbols(resp: Option<DocumentSymbolResponse>) -> Vec<LspSymbol> {
    fn flatten(items: Vec<DocumentSymbol>, depth: u32, out: &mut Vec<LspSymbol>) {
        for s in items {
            if out.len() >= MAX_SYMBOLS {
                return;
            }
            out.push(LspSymbol {
                name: s.name,
                kind: symbol_kind(s.kind),
                container: s.detail.filter(|d| !d.is_empty()),
                depth,
                line: s.selection_range.start.line + 1,
                col: s.selection_range.start.character + 1,
                path: None,
            });
            flatten(s.children.unwrap_or_default(), depth + 1, out);
        }
    }
    let mut out = Vec::new();
    match resp {
        None => {}
        Some(DocumentSymbolResponse::Nested(items)) => flatten(items, 0, &mut out),
        Some(DocumentSymbolResponse::Flat(items)) => {
            out.extend(items.into_iter().take(MAX_SYMBOLS).map(|s| LspSymbol {
                name: s.name,
                kind: symbol_kind(s.kind),
                container: s.container_name,
                depth: 0,
                line: s.location.range.start.line + 1,
                col: s.location.range.start.character + 1,
                path: None,
            }));
        }
    }
    out
}

pub(crate) fn workspace_symbols(
    resp: Option<WorkspaceSymbolResponse>,
    max: usize,
) -> Vec<LspSymbol> {
    let make = |name, kind, container, uri: &Url, range: Option<Range>| {
        let start = range.unwrap_or_default().start;
        Some(LspSymbol {
            name,
            kind: symbol_kind(kind),
            container,
            depth: 0,
            line: start.line + 1,
            col: start.character + 1,
            path: Some(uri.to_file_path().ok()?),
        })
    };
    match resp {
        None => Vec::new(),
        Some(WorkspaceSymbolResponse::Flat(items)) => items
            .into_iter()
            .filter_map(|s| {
                make(
                    s.name,
                    s.kind,
                    s.container_name,
                    &s.location.uri,
                    Some(s.location.range),
                )
            })
            .take(max)
            .collect(),
        Some(WorkspaceSymbolResponse::Nested(items)) => items
            .into_iter()
            .filter_map(|s| match s.location {
                OneOf::Left(l) => make(s.name, s.kind, s.container_name, &l.uri, Some(l.range)),
                OneOf::Right(l) => make(s.name, s.kind, s.container_name, &l.uri, None),
            })
            .take(max)
            .collect(),
    }
}

fn symbol_kind(kind: SymbolKind) -> &'static str {
    match kind {
        SymbolKind::FILE => "file",
        SymbolKind::MODULE | SymbolKind::NAMESPACE | SymbolKind::PACKAGE => "module",
        SymbolKind::CLASS => "class",
        SymbolKind::METHOD | SymbolKind::CONSTRUCTOR => "method",
        SymbolKind::PROPERTY | SymbolKind::FIELD => "field",
        SymbolKind::ENUM => "enum",
        SymbolKind::ENUM_MEMBER => "enum member",
        SymbolKind::INTERFACE => "interface",
        SymbolKind::FUNCTION => "function",
        SymbolKind::CONSTANT => "constant",
        SymbolKind::STRUCT => "struct",
        SymbolKind::TYPE_PARAMETER => "type",
        SymbolKind::OBJECT => "object",
        _ => "variable",
    }
}

pub(crate) fn text_edits(edits: Vec<TextEdit>) -> Vec<LspTextEdit> {
    edits.into_iter().map(text_edit).collect()
}

fn text_edit(e: TextEdit) -> LspTextEdit {
    LspTextEdit {
        line: e.range.start.line + 1,
        col: e.range.start.character + 1,
        end_line: e.range.end.line + 1,
        end_col: e.range.end.character + 1,
        new_text: e.new_text,
    }
}

/// Text changes per file. Creating, renaming or deleting files is not supported (and not
/// advertised), so an edit asking for it is refused as a whole.
pub(crate) fn file_edits(edit: WorkspaceEdit) -> Result<Vec<LspFileEdit>, LspError> {
    let mut raw: Vec<(Url, Vec<TextEdit>)> = Vec::new();
    match edit.document_changes {
        Some(changes) => {
            let docs = match changes {
                DocumentChanges::Edits(docs) => docs,
                DocumentChanges::Operations(ops) => ops
                    .into_iter()
                    .map(|op| match op {
                        DocumentChangeOperation::Edit(e) => Ok(e),
                        DocumentChangeOperation::Op(_) => {
                            Err(LspError::Unsupported("file operations in an edit"))
                        }
                    })
                    .collect::<Result<_, _>>()?,
            };
            for doc in docs {
                let edits = doc
                    .edits
                    .into_iter()
                    .map(|e| match e {
                        OneOf::Left(e) => e,
                        OneOf::Right(a) => a.text_edit,
                    })
                    .collect();
                raw.push((doc.text_document.uri, edits));
            }
        }
        None => raw.extend(edit.changes.unwrap_or_default()),
    }

    let mut out: Vec<LspFileEdit> = Vec::new();
    for (uri, edits) in raw {
        let path = uri
            .to_file_path()
            .map_err(|()| LspError::InvalidUri(uri.to_string()))?;
        let edits = text_edits(edits);
        match out.iter_mut().find(|f| f.path == path) {
            Some(f) => f.edits.extend(edits),
            None => out.push(LspFileEdit { path, edits }),
        }
    }
    out.retain(|f| !f.edits.is_empty());
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

/// Applies `edits`, whose positions all refer to the original `text`. Overlapping edits are
/// refused.
pub fn apply_text_edits(text: &str, edits: &[LspTextEdit]) -> Result<String, LspError> {
    let mut line_starts = vec![0usize];
    line_starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
    let offset = |line: u32, col: u32| -> usize {
        let Some(&start) = line_starts.get(line.saturating_sub(1) as usize) else {
            return text.len();
        };
        let body = text[start..].split('\n').next().unwrap_or("");
        let body = body.strip_suffix('\r').unwrap_or(body);
        let mut units = col.saturating_sub(1) as usize;
        for (i, c) in body.char_indices() {
            if units < c.len_utf16() {
                return start + i;
            }
            units -= c.len_utf16();
        }
        start + body.len()
    };
    let mut spans: Vec<(usize, usize, &str)> = edits
        .iter()
        .map(|e| {
            (
                offset(e.line, e.col),
                offset(e.end_line, e.end_col),
                e.new_text.as_str(),
            )
        })
        .collect();
    // Stable: several insertions at one place keep their order.
    spans.sort_by_key(|s| (s.0, s.1));

    let mut out = String::with_capacity(text.len());
    let mut pos = 0;
    for (start, end, new_text) in spans {
        if start < pos || end < start {
            return Err(LspError::Protocol("overlapping text edits".into()));
        }
        out.push_str(&text[pos..start]);
        out.push_str(new_text);
        pos = end;
    }
    out.push_str(&text[pos..]);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(line: u32, col: u32, end_line: u32, end_col: u32, new_text: &str) -> LspTextEdit {
        LspTextEdit {
            line,
            col,
            end_line,
            end_col,
            new_text: new_text.into(),
        }
    }

    #[test]
    fn applies_edits_against_the_original_positions() {
        // `😀` is two UTF-16 units.
        let text = "let 😀a = foo;\nfoo();\n";
        let out = apply_text_edits(
            text,
            &[edit(2, 1, 2, 4, "barbaz"), edit(1, 11, 1, 14, "barbaz")],
        )
        .unwrap();
        assert_eq!(out, "let 😀a = barbaz;\nbarbaz();\n");

        // Past the end of a line and of the text, and CRLF line ends stay intact.
        let out = apply_text_edits("a\r\nb", &[edit(1, 99, 1, 99, ";"), edit(9, 1, 9, 1, "\n")]);
        assert_eq!(out.unwrap(), "a;\r\nb\n");

        let clash = [edit(1, 1, 1, 4, "x"), edit(1, 2, 1, 3, "y")];
        assert!(apply_text_edits("abcdef", &clash).is_err());
    }

    #[test]
    fn refuses_file_operations_in_workspace_edits() {
        let ok: WorkspaceEdit = serde_json::from_value(serde_json::json!({
            "changes": { "file:///w/a.rs": [{
                "range": {"start": {"line": 0, "character": 3}, "end": {"line": 0, "character": 6}},
                "newText": "bar"
            }]}
        }))
        .unwrap();
        let files = file_edits(ok).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].edits, [edit(1, 4, 1, 7, "bar")]);

        let op: WorkspaceEdit = serde_json::from_value(serde_json::json!({
            "documentChanges": [
                {"kind": "rename", "oldUri": "file:///w/a.rs", "newUri": "file:///w/b.rs"}
            ]
        }))
        .unwrap();
        assert!(matches!(file_edits(op), Err(LspError::Unsupported(_))));
    }
}
