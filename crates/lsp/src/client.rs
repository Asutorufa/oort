use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use async_lsp::lsp_types::{
    ClientCapabilities, DidChangeTextDocumentParams, DidChangeWatchedFilesParams,
    DidCloseTextDocumentParams, DidOpenTextDocumentParams, DidSaveTextDocumentParams,
    DocumentSymbolClientCapabilities, FileChangeType, FileEvent, GotoCapability,
    HoverClientCapabilities, InitializeParams, InitializedParams, MarkupKind, NumberOrString,
    ProgressParamsValue, PublishDiagnosticsClientCapabilities, RenameClientCapabilities,
    TextDocumentClientCapabilities, TextDocumentContentChangeEvent, TextDocumentIdentifier,
    TextDocumentItem, TextDocumentSyncClientCapabilities, Url, VersionedTextDocumentIdentifier,
    WindowClientCapabilities, WorkDoneProgress, WorkspaceClientCapabilities,
    WorkspaceEditClientCapabilities, WorkspaceFolder, notification, request,
};
use async_lsp::router::Router;
use async_lsp::{ErrorCode, LanguageServer, MainLoop, ServerSocket};
use tokio::process::{Child, Command};
use tokio::sync::{Mutex, watch};
use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};

use crate::types::{self, LspDiagnostic, LspFeatures};
use crate::watch::{FileChange, Snapshot};
use crate::{LspError, LspServerSpec};

const INIT_TIMEOUT: Duration = Duration::from_secs(30);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
/// How long a file snapshot is trusted before the next query re-takes it.
const RESCAN_INTERVAL: Duration = Duration::from_secs(10);
/// Files whose diagnostics are remembered (servers may report the whole project).
const MAX_DIAGNOSTIC_FILES: usize = 4_096;
/// Open documents larger than this are not re-read from disk.
const MAX_RELOAD_BYTES: u64 = 2 * 1024 * 1024;

static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(1);

fn lock<T>(m: &StdMutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

struct OpenDoc {
    version: i32,
    content_hash: u64,
}

#[derive(Default)]
struct FileDiagnostics {
    /// Increases with every report.
    seq: u64,
    items: Vec<LspDiagnostic>,
}

/// What the server reports on its own, written by the main loop's handlers.
struct Reported {
    diagnostics: StdMutex<HashMap<PathBuf, FileDiagnostics>>,
    /// Title by progress token.
    progress: StdMutex<BTreeMap<String, String>>,
    changed: watch::Sender<u64>,
}

impl Reported {
    fn new() -> Self {
        Self {
            diagnostics: StdMutex::default(),
            progress: StdMutex::default(),
            changed: watch::channel(0).0,
        }
    }

    fn bump(&self) -> u64 {
        let mut seq = 0;
        self.changed.send_modify(|v| {
            *v += 1;
            seq = *v;
        });
        seq
    }

    fn publish(&self, path: PathBuf, items: Vec<LspDiagnostic>) {
        {
            let mut all = lock(&self.diagnostics);
            if all.len() >= MAX_DIAGNOSTIC_FILES && !all.contains_key(&path) {
                all.retain(|_, d| !d.items.is_empty());
                if all.len() >= MAX_DIAGNOSTIC_FILES {
                    return;
                }
            }
            let entry = all.entry(path).or_default();
            entry.seq += 1;
            entry.items = items;
        }
        self.bump();
    }

    fn progress(&self, token: NumberOrString, value: WorkDoneProgress) {
        let token = match token {
            NumberOrString::Number(n) => n.to_string(),
            NumberOrString::String(s) => s,
        };
        match value {
            WorkDoneProgress::Begin(b) => {
                lock(&self.progress).insert(token, b.title);
            }
            // Percentages would wake waiting clients many times a second.
            WorkDoneProgress::Report(_) => return,
            WorkDoneProgress::End(_) => {
                lock(&self.progress).remove(&token);
            }
        }
        self.bump();
    }
}

struct Watched {
    snapshot: Snapshot,
    /// `None` forces the next query to look again.
    scanned_at: Option<Instant>,
}

pub(crate) struct LspClient {
    key: String,
    instance: u64,
    project_root: PathBuf,
    server: Mutex<ServerSocket>,
    open_docs: Mutex<HashMap<Url, OpenDoc>>,
    closed: Arc<AtomicBool>,
    child: Mutex<Option<Child>>,
    reported: Arc<Reported>,
    pub(crate) features: LspFeatures,
    pub(crate) prepare_rename: bool,
    watched: Mutex<Watched>,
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
        let reported = Arc::new(Reported::new());
        let reported_cb = Arc::clone(&reported);

        let (mainloop, mut server) = MainLoop::new_client(move |_server| {
            let mut router = Router::new(reported_cb);
            let folder = ws_folder_cb.clone();
            router
                .notification::<notification::PublishDiagnostics>(|reported, params| {
                    if let Ok(path) = params.uri.to_file_path() {
                        reported.publish(path, types::diagnostics(params.diagnostics));
                    }
                    ControlFlow::Continue(())
                })
                .notification::<notification::Progress>(|reported, params| {
                    let ProgressParamsValue::WorkDone(value) = params.value;
                    reported.progress(params.token, value);
                    ControlFlow::Continue(())
                })
                // Messages, logs and server-specific notifications.
                .unhandled_notification(|_, _| ControlFlow::Continue(()))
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
        let reported_bg = Arc::clone(&reported);
        let key_bg = spec.key.clone();
        tokio::spawn(async move {
            if let Err(err) = mainloop
                .run_buffered(stdout.compat(), stdin.compat_write())
                .await
            {
                tracing::debug!(server = %key_bg, %err, "LSP main loop ended");
            }
            closed_bg.store(true, Ordering::Relaxed);
            reported_bg.bump();
        });

        #[allow(deprecated)]
        let init_params = InitializeParams {
            process_id: Some(std::process::id()),
            root_uri: Some(root_uri),
            workspace_folders: Some(vec![ws_folder]),
            initialization_options: spec.initialization_options.clone(),
            capabilities: client_capabilities(),
            ..Default::default()
        };

        // The baseline must not be younger than what the server reads while it starts.
        let root = project_root.to_path_buf();
        let baseline = tokio::task::spawn_blocking(move || Snapshot::take(&root));
        let init_res = tokio::time::timeout(INIT_TIMEOUT, server.initialize(init_params)).await;
        let init = match init_res {
            Ok(Ok(init)) => init,
            failed => {
                closed.store(true, Ordering::Relaxed);
                let _ = child.kill().await;
                return Err(match failed {
                    Ok(Err(err)) => LspError::Protocol(err.to_string()),
                    _ => LspError::Timeout(spec.key.clone()),
                });
            }
        };

        if let Err(err) = server.initialized(InitializedParams {}) {
            closed.store(true, Ordering::Relaxed);
            let _ = child.kill().await;
            return Err(LspError::Protocol(err.to_string()));
        }

        let caps = serde_json::to_value(&init.capabilities).unwrap_or_default();
        Ok(Self {
            key: spec.key.clone(),
            instance: NEXT_INSTANCE.fetch_add(1, Ordering::Relaxed),
            project_root: project_root.to_path_buf(),
            server: Mutex::new(server),
            open_docs: Mutex::new(HashMap::new()),
            closed,
            child: Mutex::new(Some(child)),
            reported,
            features: features(&caps),
            prepare_rename: caps["renameProvider"]["prepareProvider"] == true,
            watched: Mutex::new(Watched {
                snapshot: baseline.await.unwrap_or_default(),
                scanned_at: Some(Instant::now()),
            }),
        })
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Relaxed)
    }

    pub(crate) fn project_root(&self) -> &Path {
        &self.project_root
    }

    /// Sends a request, repeating it when the server was still digesting a change.
    pub(crate) async fn request<R>(&self, params: R::Params) -> Result<R::Result, LspError>
    where
        R: request::Request,
        R::Params: Clone,
    {
        let mut retries = 3;
        loop {
            let fut = {
                let server = self.server.lock().await.clone();
                let params = params.clone();
                async move { server.request::<R>(params).await }
            };
            let res = tokio::time::timeout(REQUEST_TIMEOUT, fut)
                .await
                .map_err(|_| LspError::Timeout(self.key.clone()))?;
            match res {
                Ok(v) => return Ok(v),
                Err(async_lsp::Error::Response(e))
                    if retries > 0
                        && matches!(
                            e.code,
                            ErrorCode::CONTENT_MODIFIED | ErrorCode::SERVER_CANCELLED
                        ) =>
                {
                    retries -= 1;
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
                Err(async_lsp::Error::Response(e)) => return Err(LspError::Rejected(e.message)),
                Err(e) => return Err(LspError::Protocol(e.to_string())),
            }
        }
    }

    /// Makes the server see `content`. Returns whether that was news to it.
    pub(crate) async fn ensure_document(
        &self,
        uri: &Url,
        language_id: &str,
        content: &str,
    ) -> Result<bool, LspError> {
        let content_hash = hash_str(content);
        let mut docs = self.open_docs.lock().await;
        let mut server = self.server.lock().await;

        if let Some(doc) = docs.get_mut(uri) {
            if doc.content_hash == content_hash {
                return Ok(false);
            }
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
            return Ok(true);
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
        Ok(true)
    }

    /// Whether the server works with `content` for `uri` (unopened files are read from disk).
    pub(crate) async fn sees(&self, uri: &Url, content: &str) -> bool {
        self.open_docs
            .lock()
            .await
            .get(uri)
            .is_none_or(|d| d.content_hash == hash_str(content))
    }

    pub(crate) async fn close_document(&self, uri: &Url) {
        let mut docs = self.open_docs.lock().await;
        if docs.remove(uri).is_some() {
            let _ = self
                .server
                .lock()
                .await
                .did_close(DidCloseTextDocumentParams {
                    text_document: TextDocumentIdentifier { uri: uri.clone() },
                });
        }
    }

    /// `path` was written with `content` through oort.
    pub(crate) async fn file_saved(&self, path: &Path, content: &str) {
        let Ok(uri) = Url::from_file_path(path) else {
            return;
        };
        let open = self.open_docs.lock().await.contains_key(&uri);
        if open {
            // The language id only matters when a document is opened.
            let _ = self.ensure_document(&uri, "", content).await;
        }
        self.watched.lock().await.snapshot.record(path);
        let mut server = self.server.lock().await;
        let _ = server.did_change_watched_files(DidChangeWatchedFilesParams {
            changes: vec![FileEvent::new(uri.clone(), FileChangeType::CHANGED)],
        });
        if open {
            let _ = server.did_save(DidSaveTextDocumentParams {
                text_document: TextDocumentIdentifier { uri },
                text: Some(content.to_string()),
            });
        }
    }

    /// The next query looks for changed files whatever the interval.
    pub(crate) async fn request_rescan(&self) {
        self.watched.lock().await.scanned_at = None;
    }

    /// Reports files that changed on disk since the last look.
    pub(crate) async fn sync_watched_files(&self) {
        let changes = {
            let mut watched = self.watched.lock().await;
            if watched
                .scanned_at
                .is_some_and(|t| t.elapsed() < RESCAN_INTERVAL)
            {
                return;
            }
            let root = self.project_root.clone();
            let Ok(newer) = tokio::task::spawn_blocking(move || Snapshot::take(&root)).await else {
                return;
            };
            let changes = watched.snapshot.changes_to(&newer);
            watched.snapshot = newer;
            watched.scanned_at = Some(Instant::now());
            changes
        };
        if changes.is_empty() {
            return;
        }

        let mut events = Vec::with_capacity(changes.len());
        for (path, change) in changes {
            let Ok(uri) = Url::from_file_path(&path) else {
                continue;
            };
            // An open document hides the file on disk from the server.
            if self.open_docs.lock().await.contains_key(&uri) {
                if change == FileChange::Deleted {
                    self.close_document(&uri).await;
                } else if tokio::fs::metadata(&path)
                    .await
                    .is_ok_and(|m| m.len() <= MAX_RELOAD_BYTES)
                    && let Ok(text) = tokio::fs::read_to_string(&path).await
                {
                    let _ = self.ensure_document(&uri, "", &text).await;
                }
            }
            let typ = match change {
                FileChange::Created => FileChangeType::CREATED,
                FileChange::Changed => FileChangeType::CHANGED,
                FileChange::Deleted => FileChangeType::DELETED,
            };
            events.push(FileEvent::new(uri, typ));
        }
        let _ = self
            .server
            .lock()
            .await
            .did_change_watched_files(DidChangeWatchedFilesParams { changes: events });
    }

    pub(crate) fn diagnostics(&self, path: &Path) -> (u64, Vec<LspDiagnostic>) {
        lock(&self.reported.diagnostics)
            .get(path)
            .map_or((0, Vec::new()), |d| (d.seq, d.items.clone()))
    }

    /// Title of the work in progress.
    pub(crate) fn progress(&self) -> Option<String> {
        lock(&self.reported.progress).values().next().cloned()
    }

    /// Identifies what is currently reported about `path`.
    pub(crate) fn token(&self, path: &Path) -> String {
        let seq = lock(&self.reported.diagnostics)
            .get(path)
            .map_or(0, |d| d.seq);
        let progress = self.progress().unwrap_or_default();
        format!("{}:{seq}:{progress}", self.instance)
    }

    /// Waits until `done` holds, checking whenever the server reports something.
    pub(crate) async fn wait_until(&self, timeout: Duration, done: impl Fn() -> bool) {
        let mut rx = self.reported.changed.subscribe();
        let _ = tokio::time::timeout(timeout, async {
            while !done() && !self.is_closed() {
                if rx.changed().await.is_err() {
                    break;
                }
            }
        })
        .await;
    }

    pub(crate) async fn shutdown(&self) {
        self.closed.store(true, Ordering::Relaxed);
        self.reported.bump();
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

fn client_capabilities() -> ClientCapabilities {
    let goto = Some(GotoCapability {
        link_support: Some(true),
        ..Default::default()
    });
    ClientCapabilities {
        text_document: Some(TextDocumentClientCapabilities {
            synchronization: Some(TextDocumentSyncClientCapabilities {
                did_save: Some(true),
                ..Default::default()
            }),
            definition: goto,
            implementation: goto,
            type_definition: goto,
            references: Some(Default::default()),
            call_hierarchy: Some(Default::default()),
            formatting: Some(Default::default()),
            hover: Some(HoverClientCapabilities {
                content_format: Some(vec![MarkupKind::Markdown, MarkupKind::PlainText]),
                ..Default::default()
            }),
            document_symbol: Some(DocumentSymbolClientCapabilities {
                hierarchical_document_symbol_support: Some(true),
                ..Default::default()
            }),
            rename: Some(RenameClientCapabilities {
                prepare_support: Some(true),
                ..Default::default()
            }),
            publish_diagnostics: Some(PublishDiagnosticsClientCapabilities::default()),
            ..Default::default()
        }),
        workspace: Some(WorkspaceClientCapabilities {
            symbol: Some(Default::default()),
            // No `resourceOperations`: servers must not ask to create, rename or delete files.
            workspace_edit: Some(WorkspaceEditClientCapabilities {
                document_changes: Some(true),
                ..Default::default()
            }),
            workspace_folders: Some(true),
            configuration: Some(true),
            ..Default::default()
        }),
        window: Some(WindowClientCapabilities {
            work_done_progress: Some(true),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn features(caps: &serde_json::Value) -> LspFeatures {
    // A provider is `true` or an options object.
    let has = |name: &str| {
        caps.get(name)
            .is_some_and(|v| !v.is_null() && v.as_bool() != Some(false))
    };
    LspFeatures {
        references: has("referencesProvider"),
        implementation: has("implementationProvider"),
        type_definition: has("typeDefinitionProvider"),
        call_hierarchy: has("callHierarchyProvider"),
        hover: has("hoverProvider"),
        document_symbols: has("documentSymbolProvider"),
        workspace_symbols: has("workspaceSymbolProvider"),
        formatting: has("documentFormattingProvider"),
        rename: has("renameProvider"),
    }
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
