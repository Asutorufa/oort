//! Requests about one document that its language server has in its current state.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_lsp::lsp_types::{
    CallHierarchyIncomingCallsParams, CallHierarchyOutgoingCallsParams, CallHierarchyPrepareParams,
    DocumentFormattingParams, DocumentSymbolParams, FormattingOptions, GotoDefinitionParams,
    HoverParams, Position, PrepareRenameResponse, ReferenceContext, ReferenceParams, RenameParams,
    TextDocumentIdentifier, TextDocumentPositionParams, Url, WorkspaceSymbolParams, request,
};

use crate::client::LspClient;
use crate::types::{self, LspDocumentState, LspFileEdit, LspLocation, LspNav, LspSymbol};
use crate::{LspError, LspTextEdit};

/// Functions of the prepared call hierarchy that are followed (overloads, trait methods).
const MAX_CALL_ITEMS: usize = 5;

/// A document synchronized with its running language server. Positions are 1-based lines and
/// UTF-16 columns.
pub struct LspDocument {
    pub(crate) client: Arc<LspClient>,
    pub(crate) uri: Url,
    pub(crate) path: PathBuf,
    /// Diagnostics report known before the content was sent, when it was new to the server.
    pub(crate) outdated: Option<u64>,
}

impl LspDocument {
    /// The project the server runs for.
    pub fn project_root(&self) -> &Path {
        self.client.project_root()
    }

    fn at(&self, line: u32, col: u32) -> TextDocumentPositionParams {
        TextDocumentPositionParams {
            text_document: TextDocumentIdentifier {
                uri: self.uri.clone(),
            },
            position: Position {
                line: line.saturating_sub(1),
                character: col.saturating_sub(1),
            },
        }
    }

    pub async fn navigate(
        &self,
        nav: LspNav,
        line: u32,
        col: u32,
    ) -> Result<Vec<LspLocation>, LspError> {
        let pos = self.at(line, col);
        let features = self.client.features;
        let goto = GotoDefinitionParams {
            text_document_position_params: pos.clone(),
            work_done_progress_params: Default::default(),
            partial_result_params: Default::default(),
        };
        Ok(match nav {
            LspNav::Definition => types::locations_from_goto(
                self.client.request::<request::GotoDefinition>(goto).await?,
            ),
            LspNav::Implementation => {
                supported(features.implementation, "implementation")?;
                types::locations_from_goto(
                    self.client
                        .request::<request::GotoImplementation>(goto)
                        .await?,
                )
            }
            LspNav::TypeDefinition => {
                supported(features.type_definition, "type definition")?;
                types::locations_from_goto(
                    self.client
                        .request::<request::GotoTypeDefinition>(goto)
                        .await?,
                )
            }
            LspNav::References => {
                supported(features.references, "references")?;
                let params = ReferenceParams {
                    text_document_position: pos,
                    work_done_progress_params: Default::default(),
                    partial_result_params: Default::default(),
                    context: ReferenceContext {
                        include_declaration: true,
                    },
                };
                types::locations(
                    self.client
                        .request::<request::References>(params)
                        .await?
                        .unwrap_or_default(),
                )
            }
            LspNav::IncomingCalls | LspNav::OutgoingCalls => {
                supported(features.call_hierarchy, "call hierarchy")?;
                let params = CallHierarchyPrepareParams {
                    text_document_position_params: pos,
                    work_done_progress_params: Default::default(),
                };
                let items = self
                    .client
                    .request::<request::CallHierarchyPrepare>(params)
                    .await?
                    .unwrap_or_default();
                let mut out = Vec::new();
                for item in items.into_iter().take(MAX_CALL_ITEMS) {
                    if nav == LspNav::IncomingCalls {
                        let params = CallHierarchyIncomingCallsParams {
                            item,
                            work_done_progress_params: Default::default(),
                            partial_result_params: Default::default(),
                        };
                        let calls = self
                            .client
                            .request::<request::CallHierarchyIncomingCalls>(params)
                            .await?;
                        out.extend(types::incoming_calls(calls.unwrap_or_default()));
                    } else {
                        let params = CallHierarchyOutgoingCallsParams {
                            item,
                            work_done_progress_params: Default::default(),
                            partial_result_params: Default::default(),
                        };
                        let calls = self
                            .client
                            .request::<request::CallHierarchyOutgoingCalls>(params)
                            .await?;
                        out.extend(types::outgoing_calls(calls.unwrap_or_default()));
                    }
                }
                out
            }
        })
    }

    /// Type signature and documentation, as Markdown.
    pub async fn hover(&self, line: u32, col: u32) -> Result<Option<String>, LspError> {
        supported(self.client.features.hover, "hover")?;
        let params = HoverParams {
            text_document_position_params: self.at(line, col),
            work_done_progress_params: Default::default(),
        };
        let hover = self.client.request::<request::HoverRequest>(params).await?;
        Ok(hover.and_then(types::hover_markdown))
    }

    /// The outline of the document, in source order.
    pub async fn symbols(&self) -> Result<Vec<LspSymbol>, LspError> {
        supported(self.client.features.document_symbols, "document symbols")?;
        let params = DocumentSymbolParams {
            text_document: self.at(1, 1).text_document,
            work_done_progress_params: Default::default(),
            partial_result_params: Default::default(),
        };
        self.client
            .request::<request::DocumentSymbolRequest>(params)
            .await
            .map(types::document_symbols)
    }

    /// Symbols of the whole project matching `query`, at most `max`.
    pub async fn workspace_symbols(
        &self,
        query: &str,
        max: usize,
    ) -> Result<Vec<LspSymbol>, LspError> {
        supported(self.client.features.workspace_symbols, "workspace symbols")?;
        let params = WorkspaceSymbolParams {
            query: query.to_string(),
            work_done_progress_params: Default::default(),
            partial_result_params: Default::default(),
        };
        let resp = self
            .client
            .request::<request::WorkspaceSymbolRequest>(params)
            .await?;
        Ok(types::workspace_symbols(resp, max))
    }

    pub async fn format(
        &self,
        tab_size: u32,
        insert_spaces: bool,
    ) -> Result<Vec<LspTextEdit>, LspError> {
        supported(self.client.features.formatting, "formatting")?;
        let params = DocumentFormattingParams {
            text_document: self.at(1, 1).text_document,
            options: FormattingOptions {
                tab_size,
                insert_spaces,
                ..Default::default()
            },
            work_done_progress_params: Default::default(),
        };
        let edits = self.client.request::<request::Formatting>(params).await?;
        Ok(types::text_edits(edits.unwrap_or_default()))
    }

    /// Whether the symbol there can be renamed.
    pub async fn can_rename(&self, line: u32, col: u32) -> Result<bool, LspError> {
        supported(self.client.features.rename, "rename")?;
        if !self.client.prepare_rename {
            return Ok(true);
        }
        let resp = self
            .client
            .request::<request::PrepareRenameRequest>(self.at(line, col))
            .await?;
        Ok(match resp {
            Some(PrepareRenameResponse::DefaultBehavior { default_behavior }) => default_behavior,
            other => other.is_some(),
        })
    }

    /// The edits that rename the symbol there everywhere. Nothing is written.
    pub async fn rename(
        &self,
        line: u32,
        col: u32,
        new_name: &str,
    ) -> Result<Vec<LspFileEdit>, LspError> {
        supported(self.client.features.rename, "rename")?;
        let params = RenameParams {
            text_document_position: self.at(line, col),
            new_name: new_name.to_string(),
            work_done_progress_params: Default::default(),
        };
        let edit = self.client.request::<request::Rename>(params).await?;
        types::file_edits(edit.unwrap_or_default())
    }

    /// Whether the server's view of `path` is `content`, so its edits fit that text.
    pub async fn server_sees(&self, path: &Path, content: &str) -> bool {
        match Url::from_file_path(path) {
            Ok(uri) => self.client.sees(&uri, content).await,
            Err(()) => false,
        }
    }

    /// Diagnostics and activity of the server.
    ///
    /// With `since` (the token of an earlier state) this waits up to `wait` for something else to
    /// report; otherwise it waits only for the diagnostics of content the server had not seen.
    pub async fn state(&self, since: Option<&str>, wait: Duration) -> LspDocumentState {
        let client = &self.client;
        match (since, self.outdated) {
            (_, Some(old)) => {
                let fresh = || client.diagnostics(&self.path).0 != old;
                client.wait_until(wait, fresh).await;
            }
            (Some(token), None) => {
                let news = || client.token(&self.path) != token;
                client.wait_until(wait, news).await;
            }
            (None, None) => {}
        }
        LspDocumentState {
            // Before the rest: a report in between is then delivered by the next call.
            token: client.token(&self.path),
            progress: client.progress(),
            features: client.features,
            diagnostics: client.diagnostics(&self.path).1,
        }
    }
}

fn supported(yes: bool, what: &'static str) -> Result<(), LspError> {
    if yes {
        Ok(())
    } else {
        Err(LspError::Unsupported(what))
    }
}
