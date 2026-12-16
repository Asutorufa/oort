use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::ops::ControlFlow;
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_lsp::lsp_types::{
    ClientCapabilities, DidChangeTextDocumentParams, DidOpenTextDocumentParams, GotoCapability,
    GotoDefinitionParams, GotoDefinitionResponse, InitializeParams, InitializedParams, Location,
    LocationLink, Position, TextDocumentClientCapabilities, TextDocumentContentChangeEvent,
    TextDocumentIdentifier, TextDocumentItem, TextDocumentPositionParams,
    TextDocumentSyncClientCapabilities, Url, VersionedTextDocumentIdentifier, WorkspaceFolder,
    notification, request,
};
use async_lsp::router::Router;
use async_lsp::{LanguageServer, MainLoop, ServerSocket};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;
use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};

use crate::{LspError, LspLocation, LspServerSpec};

const INIT_TIMEOUT: Duration = Duration::from_secs(30);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

struct OpenDoc {
    version: i32,
    content_hash: u64,
}

pub(crate) struct LspClient {
    key: String,
    server: Mutex<ServerSocket>,
    open_docs: Mutex<HashMap<Url, OpenDoc>>,
    closed: Arc<AtomicBool>,
    child: Mutex<Option<Child>>,
}

impl LspClient {
    pub(crate) async fn spawn(project_root: &Path, spec: &LspServerSpec) -> Result<Self, LspError> {
        let mut cmd = Command::new(&spec.command);
        cmd.args(&spec.args)
            .current_dir(project_root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        for (k, v) in &spec.env {
            let resolved = resolve_env_value(v);
            cmd.env(k, resolved);
        }

        let mut child = cmd.spawn().map_err(|source| LspError::Spawn {
            command: spec.command.clone(),
            source,
        })?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| LspError::ExitedEarly(spec.key.clone()))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| LspError::ExitedEarly(spec.key.clone()))?;

        let root_uri = Url::from_directory_path(project_root)
            .map_err(|()| LspError::InvalidUri(project_root.display().to_string()))?;
        let folder_name = project_root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "workspace".into());
        let ws_folder = WorkspaceFolder {
            uri: root_uri.clone(),
            name: folder_name,
        };
        let ws_folder_cb = ws_folder.clone();

        let (mainloop, mut server) = MainLoop::new_client(move |_server| {
            let mut router = Router::new(());
            let folder = ws_folder_cb.clone();
            router
                .notification::<notification::PublishDiagnostics>(|_, _| ControlFlow::Continue(()))
                .notification::<notification::ShowMessage>(|_, _| ControlFlow::Continue(()))
                .notification::<notification::LogMessage>(|_, _| ControlFlow::Continue(()))
                .notification::<notification::Progress>(|_, _| ControlFlow::Continue(()))
                .request::<request::RegisterCapability, _>(|_, _| async { Ok(()) })
                .request::<request::UnregisterCapability, _>(|_, _| async { Ok(()) })
                .request::<request::WorkDoneProgressCreate, _>(|_, _| async { Ok(()) })
                .request::<request::WorkspaceFoldersRequest, _>(move |_, _| {
                    let f = folder.clone();
                    async move { Ok(Some(vec![f])) }
                })
                .request::<request::WorkspaceConfiguration, _>(|_, params| async move {
                    Ok(vec![serde_json::Value::Null; params.items.len()])
                });
            router
        });

        let closed = Arc::new(AtomicBool::new(false));
        let closed_bg = Arc::clone(&closed);
        let key_bg = spec.key.clone();
        tokio::spawn(async move {
            if let Err(err) = mainloop
                .run_buffered(stdout.compat(), stdin.compat_write())
                .await
            {
                tracing::debug!(server = %key_bg, %err, "LSP main loop ended");
            }
            closed_bg.store(true, Ordering::Relaxed);
        });

        #[allow(deprecated)]
        let init_params = InitializeParams {
            process_id: Some(std::process::id()),
            root_uri: Some(root_uri),
            workspace_folders: Some(vec![ws_folder]),
            initialization_options: spec.initialization_options.clone(),
            capabilities: ClientCapabilities {
                text_document: Some(TextDocumentClientCapabilities {
                    synchronization: Some(TextDocumentSyncClientCapabilities {
                        did_save: Some(true),
                        ..Default::default()
                    }),
                    definition: Some(GotoCapability {
                        link_support: Some(true),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            },
            ..Default::default()
        };

        let init_res = tokio::time::timeout(INIT_TIMEOUT, server.initialize(init_params))
            .await
            .map_err(|_| LspError::Timeout(spec.key.clone()))?;
        if let Err(err) = init_res {
            closed.store(true, Ordering::Relaxed);
            let _ = child.kill().await;
            return Err(LspError::Protocol(err.to_string()));
        }

        if let Err(err) = server.initialized(InitializedParams {}) {
            closed.store(true, Ordering::Relaxed);
            let _ = child.kill().await;
            return Err(LspError::Protocol(err.to_string()));
        }

        Ok(Self {
            key: spec.key.clone(),
            server: Mutex::new(server),
            open_docs: Mutex::new(HashMap::new()),
            closed,
            child: Mutex::new(Some(child)),
        })
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Relaxed)
    }

    pub(crate) async fn warm_open(
        &self,
        file_path: &Path,
        language_id: &str,
        content: &str,
    ) -> Result<(), LspError> {
        let uri = Url::from_file_path(file_path)
            .map_err(|()| LspError::InvalidUri(file_path.display().to_string()))?;
        self.ensure_document(&uri, language_id, content).await
    }

    pub(crate) async fn goto_definition(
        &self,
        file_path: &Path,
        language_id: &str,
        content: &str,
        line0: u32,
        col0: u32,
    ) -> Result<Vec<LspLocation>, LspError> {
        let uri = Url::from_file_path(file_path)
            .map_err(|()| LspError::InvalidUri(file_path.display().to_string()))?;

        self.ensure_document(&uri, language_id, content).await?;

        let params = GotoDefinitionParams {
            text_document_position_params: TextDocumentPositionParams {
                text_document: TextDocumentIdentifier { uri },
                position: Position {
                    line: line0,
                    character: col0,
                },
            },
            work_done_progress_params: Default::default(),
            partial_result_params: Default::default(),
        };

        let fut = {
            let mut server = self.server.lock().await;
            server.definition(params)
        };
        let resp = tokio::time::timeout(REQUEST_TIMEOUT, fut)
            .await
            .map_err(|_| LspError::Timeout(self.key.clone()))?
            .map_err(|e| LspError::Protocol(e.to_string()))?;

        Ok(normalize_response(resp))
    }

    async fn ensure_document(
        &self,
        uri: &Url,
        language_id: &str,
        content: &str,
    ) -> Result<(), LspError> {
        let content_hash = hash_str(content);
        let mut docs = self.open_docs.lock().await;
        let mut server = self.server.lock().await;

        if let Some(doc) = docs.get_mut(uri) {
            if doc.content_hash != content_hash {
                doc.version = doc.version.saturating_add(1);
                doc.content_hash = content_hash;
                server
                    .did_change(DidChangeTextDocumentParams {
                        text_document: VersionedTextDocumentIdentifier {
                            uri: uri.clone(),
                            version: doc.version,
                        },
                        content_changes: vec![TextDocumentContentChangeEvent {
                            range: None,
                            range_length: None,
                            text: content.to_string(),
                        }],
                    })
                    .map_err(|e| LspError::Protocol(e.to_string()))?;
            }
            return Ok(());
        }

        server
            .did_open(DidOpenTextDocumentParams {
                text_document: TextDocumentItem {
                    uri: uri.clone(),
                    language_id: language_id.to_string(),
                    version: 1,
                    text: content.to_string(),
                },
            })
            .map_err(|e| LspError::Protocol(e.to_string()))?;
        docs.insert(
            uri.clone(),
            OpenDoc {
                version: 1,
                content_hash,
            },
        );
        Ok(())
    }

    pub(crate) async fn shutdown(&self) {
        self.closed.store(true, Ordering::Relaxed);
        {
            let mut server = self.server.lock().await;
            let _ = tokio::time::timeout(Duration::from_secs(2), server.shutdown(())).await;
            let _ = server.exit(());
        }
        if let Some(mut child) = self.child.lock().await.take() {
            let _ = tokio::time::timeout(Duration::from_secs(1), child.wait()).await;
            let _ = child.kill().await;
        }
    }
}

fn normalize_response(resp: Option<GotoDefinitionResponse>) -> Vec<LspLocation> {
    let Some(resp) = resp else {
        return Vec::new();
    };
    match resp {
        GotoDefinitionResponse::Scalar(loc) => location_to_lsp(loc).into_iter().collect(),
        GotoDefinitionResponse::Array(locs) => {
            locs.into_iter().filter_map(location_to_lsp).collect()
        }
        GotoDefinitionResponse::Link(links) => links.into_iter().filter_map(link_to_lsp).collect(),
    }
}

fn location_to_lsp(loc: Location) -> Option<LspLocation> {
    let path = loc.uri.to_file_path().ok()?;
    Some(LspLocation {
        path,
        line: loc.range.start.line + 1,
        col: loc.range.start.character + 1,
        end_line: loc.range.end.line + 1,
        end_col: loc.range.end.character + 1,
    })
}

fn link_to_lsp(link: LocationLink) -> Option<LspLocation> {
    let path = link.target_uri.to_file_path().ok()?;
    let r = link.target_selection_range;
    Some(LspLocation {
        path,
        line: r.start.line + 1,
        col: r.start.character + 1,
        end_line: r.end.line + 1,
        end_col: r.end.character + 1,
    })
}

fn hash_str(s: &str) -> u64 {
    let mut h = DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

fn resolve_env_value(raw: &str) -> String {
    if let Some(var) = raw.strip_prefix("env:") {
        std::env::var(var).unwrap_or_default()
    } else {
        raw.to_string()
    }
}
