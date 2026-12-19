//! Files delivered into the chat: `present_file` snapshots from the workspace, and binary tool
//! results (MCP images, audio, blobs). Both become `assistant` attachments; the history only
//! holds a small reference, so it stays light and the prefix cache is unaffected.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use oort_agent::{Resolution, Tool, ToolContext, ToolError, ToolExecutor, ToolFile, ToolOutput};
use oort_llm::{ImageSource, ToolCall};
use oort_storage::attachments::{
    Attachment, AttachmentStore, NewAttachment, NewDeliverable, detect_file,
};
use serde::Serialize;
use tokio::io::AsyncReadExt;

/// Binary files taken from one tool result.
const MAX_FILES_PER_RESULT: usize = 10;

/// Pictures of one tool result the model is shown.
pub const MAX_VIEW_IMAGES: usize = 4;
/// Largest picture the model is shown (providers reject bigger ones, e.g. Anthropic's 5 MB).
pub const MAX_VIEW_IMAGE_BYTES: usize = 5 * 1024 * 1024;

/// Image formats every provider reads.
fn viewable(mime: &str) -> bool {
    matches!(
        mime,
        "image/png" | "image/jpeg" | "image/webp" | "image/gif"
    )
}

/// The history form of a stored picture.
fn attachment_image(a: &Attachment) -> ImageSource {
    ImageSource::Attachment {
        attachment_id: a.id.clone(),
        media_type: a.mime_type.clone(),
        filename: a.filename.clone(),
        width: a.width,
        height: a.height,
    }
}

/// Opens the line that refers to a bridged file in a tool result (the web client parses it).
pub const REFERENCE_OPEN: &str = "<oort_attachment>";
pub const REFERENCE_CLOSE: &str = "</oort_attachment>";

#[derive(Debug, Clone, Copy)]
pub struct DeliveryOptions {
    /// `--deliverable-max-bytes`.
    pub max_bytes: u64,
    /// `--present-allow-sensitive`: the user's override of the sensitive path blocklist.
    pub allow_sensitive: bool,
}

impl Default for DeliveryOptions {
    fn default() -> Self {
        Self {
            max_bytes: 50 * 1024 * 1024,
            allow_sensitive: false,
        }
    }
}

/// What a tool result says about a delivered file.
#[derive(Debug, Serialize)]
pub struct Delivered {
    pub attachment_id: String,
    pub filename: String,
    pub mime_type: String,
    pub size_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display: Option<String>,
}

impl From<Attachment> for Delivered {
    fn from(a: Attachment) -> Self {
        Self {
            attachment_id: a.id,
            filename: a.filename.unwrap_or_default(),
            mime_type: a.mime_type,
            size_bytes: a.size_bytes,
            width: a.width,
            height: a.height,
            source_path: a.source_path,
            caption: None,
            display: None,
        }
    }
}

/// Whether a path usually holds secrets: environment files, keys, credential stores, and
/// Oort's own database (it holds provider keys).
pub(crate) fn is_sensitive(path: &Path) -> bool {
    const DIRS: &[&str] = &[".ssh", ".gnupg", ".aws", ".kube", ".azure"];
    const NAMES: &[&str] = &[
        ".netrc",
        ".npmrc",
        ".pypirc",
        ".pgpass",
        ".git-credentials",
        ".htpasswd",
        "credentials",
        "credentials.json",
        "secrets.json",
        "secrets.yaml",
        "secrets.yml",
        "secrets.toml",
    ];
    const SUFFIXES: &[&str] = &[".env", ".pem", ".key", ".p12", ".pfx", ".jks", ".keystore"];
    let parts: Vec<String> = path
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase())
        .collect();
    let Some(name) = parts.last() else {
        return false;
    };
    parts.iter().any(|p| DIRS.contains(&p.as_str()))
        || NAMES.contains(&name.as_str())
        || SUFFIXES.iter().any(|s| name.ends_with(s))
        || name.starts_with(".env")
        || name.starts_with("oort.db")
        || ["id_rsa", "id_dsa", "id_ecdsa", "id_ed25519"].contains(&name.as_str())
        || parts.ends_with(&[".docker".into(), "config.json".into()])
}

/// A workspace file read for delivery.
pub struct Snapshot {
    pub bytes: Vec<u8>,
    pub filename: String,
    /// Relative to the workspace root.
    pub source_path: String,
}

/// Reads `rel` from the workspace: it must resolve (symlinks included) to a regular file inside
/// `root`, not be a sensitive path, and fit the size limit.
pub async fn read_workspace_file(
    root: &Path,
    rel: &str,
    options: DeliveryOptions,
) -> Result<Snapshot, ToolError> {
    let root: PathBuf = root
        .canonicalize()
        .map_err(|e| ToolError::Failed(format!("workspace: {e}")))?;
    let path = oort_tools::builtin::workspace::resolve_existing(&root, rel)?;
    let inside = path.strip_prefix(&root).unwrap_or(&path).to_path_buf();
    // Both the name that was asked for and the file it leads to.
    let asked = Path::new(rel);
    let asked = asked.strip_prefix(&root).unwrap_or(asked);
    if !options.allow_sensitive && (is_sensitive(&path) || is_sensitive(asked)) {
        return Err(ToolError::InvalidArguments(format!(
            "{rel} looks like a secret or credential file and is not delivered. The user can \
             allow it by starting the server with --present-allow-sensitive."
        )));
    }
    let failed = |e: std::io::Error| ToolError::Failed(format!("{rel}: {e}"));
    // Checked before opening: opening a FIFO would block.
    if !tokio::fs::metadata(&path).await.map_err(failed)?.is_file() {
        return Err(ToolError::InvalidArguments(format!("{rel} is not a file")));
    }
    let file = tokio::fs::File::open(&path).await.map_err(failed)?;
    let mut bytes = Vec::new();
    file.take(options.max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .await
        .map_err(failed)?;
    if bytes.len() as u64 > options.max_bytes {
        return Err(ToolError::Failed(format!(
            "{rel} is larger than the delivery limit of {} bytes",
            options.max_bytes
        )));
    }
    let filename = path
        .file_name()
        .map(|n| clean_name(&n.to_string_lossy()))
        .unwrap_or_else(|| "file".into());
    Ok(Snapshot {
        bytes,
        filename,
        source_path: inside.to_string_lossy().into_owned(),
    })
}

/// A file name without separators, control characters or markup.
fn clean_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let clean: String = base
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '<' | '>' | '"'))
        .take(200)
        .collect();
    match clean.trim() {
        "" | "." | ".." => "file".into(),
        other => other.to_string(),
    }
}

/// The name of a bridged file: the tool's own, or `<tool>-<n>.<detected extension>`.
fn bridged_name(file: &ToolFile, tool: &str, index: usize) -> String {
    let (_, ext) = detect_file(&file.bytes, file.filename.as_deref().unwrap_or_default());
    match &file.filename {
        Some(name) if name.contains('.') => clean_name(name),
        Some(name) => clean_name(&format!("{name}.{ext}")),
        None => clean_name(&format!("{tool}-{}.{ext}", index + 1)),
    }
}

/// Moves the binary results of every tool into the attachment store, leaving one reference
/// line per file in the result text.
pub struct DeliveringExecutor {
    inner: Arc<dyn ToolExecutor>,
    store: Arc<dyn AttachmentStore>,
    session_id: String,
    options: DeliveryOptions,
}

impl DeliveringExecutor {
    pub fn wrap(
        inner: Arc<dyn ToolExecutor>,
        store: Arc<dyn AttachmentStore>,
        session_id: String,
        options: DeliveryOptions,
    ) -> Arc<dyn ToolExecutor> {
        Arc::new(Self {
            inner,
            store,
            session_id,
            options,
        })
    }

    async fn deliver(&self, tool: &str, output: &mut ToolOutput) {
        let files = std::mem::take(&mut output.files);
        let total = files.len();
        let mut lines = Vec::new();
        for (i, file) in files.into_iter().take(MAX_FILES_PER_RESULT).enumerate() {
            let filename = bridged_name(&file, tool, i);
            if file.bytes.len() as u64 > self.options.max_bytes {
                lines.push(format!(
                    "[{filename} not kept: larger than {} bytes]",
                    self.options.max_bytes
                ));
                continue;
            }
            let saved = self
                .store
                .save_deliverable(NewDeliverable {
                    session_id: self.session_id.clone(),
                    bytes: file.bytes,
                    filename,
                    source_path: None,
                })
                .await;
            match saved {
                Ok(a) => {
                    // An image result (an MCP tool's screenshot) is also shown to the model.
                    if viewable(&a.mime_type)
                        && a.size_bytes as usize <= MAX_VIEW_IMAGE_BYTES
                        && output.images.len() < MAX_VIEW_IMAGES
                    {
                        output.images.push(attachment_image(&a));
                    }
                    match serde_json::to_string(&Delivered::from(a)) {
                        Ok(json) => lines.push(format!("{REFERENCE_OPEN}{json}{REFERENCE_CLOSE}")),
                        Err(e) => tracing::warn!(error = %e, "attachment reference not written"),
                    }
                }
                Err(e) => {
                    tracing::warn!(tool, error = %e, "binary tool result not stored");
                    lines.push("[a file of this result could not be stored]".into());
                }
            }
        }
        if total > MAX_FILES_PER_RESULT {
            lines.push(format!(
                "[{} more files not kept]",
                total - MAX_FILES_PER_RESULT
            ));
        }
        for line in lines {
            if !output.content.is_empty() {
                output.content.push('\n');
            }
            output.content.push_str(&line);
        }
    }
}

impl DeliveringExecutor {
    /// Moves the pictures a tool shows the model into the attachment store, so the history
    /// holds a reference instead of the bytes. One that cannot be stored is dropped with a note.
    async fn keep_images(&self, tool: &str, output: &mut ToolOutput) {
        let mut kept = Vec::new();
        let mut notes = Vec::new();
        for (i, image) in std::mem::take(&mut output.images).into_iter().enumerate() {
            if kept.len() == MAX_VIEW_IMAGES {
                notes.push("[more images not shown]".to_string());
                break;
            }
            let ImageSource::Base64 { media_type, data } = image else {
                kept.push(image);
                continue;
            };
            let bytes = match STANDARD.decode(data.as_bytes()) {
                Ok(b) if !b.is_empty() && b.len() <= MAX_VIEW_IMAGE_BYTES => b,
                _ => {
                    notes.push(format!("[image {} not shown: invalid or too large]", i + 1));
                    continue;
                }
            };
            // Judged by the bytes, not by what the tool claimed.
            if !viewable(&detect_file(&bytes, "image").0) {
                notes.push(format!(
                    "[image {} not shown: not a PNG, JPEG, WebP or GIF]",
                    i + 1
                ));
                continue;
            }
            let ext = media_type.strip_prefix("image/").unwrap_or("img");
            let saved = self
                .store
                .save_attachment(NewAttachment {
                    session_id: Some(self.session_id.clone()),
                    bytes,
                    filename: Some(format!("{tool}-{}.{ext}", i + 1)),
                })
                .await;
            match saved {
                Ok(a) if viewable(&a.mime_type) => kept.push(attachment_image(&a)),
                Ok(_) => notes.push(format!("[image {} not shown: not an image]", i + 1)),
                Err(e) => {
                    tracing::warn!(tool, error = %e, "tool image not stored");
                    notes.push(format!("[image {} could not be stored]", i + 1));
                }
            }
        }
        output.images = kept;
        for note in notes {
            if !output.content.is_empty() {
                output.content.push('\n');
            }
            output.content.push_str(&note);
        }
    }
}

#[async_trait]
impl ToolExecutor for DeliveringExecutor {
    fn tools(&self) -> Vec<Arc<dyn Tool>> {
        self.inner.tools()
    }

    fn resolve(&self, call: &ToolCall) -> Option<Resolution> {
        self.inner.resolve(call)
    }

    async fn prepare(&self, calls: &[ToolCall]) {
        self.inner.prepare(calls).await;
    }

    async fn execute(&self, call: &ToolCall, ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        // A proxied call is named after the tool it runs.
        let name = match self.inner.resolve(call) {
            Some(Resolution::Proxy { call, .. }) => call.name,
            _ => call.name.clone(),
        };
        let mut output = self.inner.execute(call, ctx).await?;
        if !output.images.is_empty() {
            self.keep_images(&name, &mut output).await;
        }
        if !output.files.is_empty() {
            self.deliver(&name, &mut output).await;
        }
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use oort_agent::{LocalTool, LocalToolExecutor};
    use oort_llm::ToolDefinition;
    use oort_storage::SqliteSessionStore;
    use serde_json::{Value, json};
    use tokio_util::sync::CancellationToken;

    use super::*;

    fn workspace() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("oort-deliver-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(dir.join("out")).unwrap();
        dir
    }

    #[tokio::test]
    async fn reads_only_safe_files_inside_the_workspace() {
        let dir = workspace();
        let options = DeliveryOptions {
            max_bytes: 8,
            ..Default::default()
        };
        std::fs::write(dir.join("out/a.txt"), "hello").unwrap();
        std::fs::write(dir.join("big.bin"), [0u8; 9]).unwrap();
        for secret in [".env", ".env.local", "server.pem", "oort.db"] {
            std::fs::write(dir.join(secret), "s").unwrap();
        }
        let ok = read_workspace_file(&dir, "out/a.txt", options)
            .await
            .unwrap();
        assert_eq!(ok.filename, "a.txt");
        assert_eq!(ok.source_path, "out/a.txt");

        let mut refused = vec![
            "big.bin",
            "out",
            "missing",
            "../",
            "/etc/hostname",
            ".env",
            ".env.local",
            "server.pem",
            "oort.db",
        ];
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/etc/hostname", dir.join("escape")).unwrap();
            std::os::unix::fs::symlink(dir.join(".env"), dir.join("innocent.txt")).unwrap();
            refused.extend(["escape", "innocent.txt"]);
        }
        for path in refused {
            assert!(
                read_workspace_file(&dir, path, options).await.is_err(),
                "{path}"
            );
        }
        let allowed = DeliveryOptions {
            allow_sensitive: true,
            ..options
        };
        assert!(read_workspace_file(&dir, ".env", allowed).await.is_ok());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn sensitive_paths() {
        for path in [
            ".ssh/config",
            "a/id_ed25519",
            "x/.docker/config.json",
            "prod.env",
        ] {
            assert!(is_sensitive(Path::new(path)), "{path}");
        }
        for path in ["report.pdf", "config.json", "keys.md", "env/readme.txt"] {
            assert!(!is_sensitive(Path::new(path)), "{path}");
        }
    }

    struct Screenshot;

    impl Tool for Screenshot {
        fn definition(&self) -> ToolDefinition {
            ToolDefinition::new("screenshot", "", json!({ "type": "object" }))
        }
    }

    #[async_trait]
    impl LocalTool for Screenshot {
        async fn run(&self, _: Value, _: ToolContext) -> Result<ToolOutput, ToolError> {
            let mut out = ToolOutput::ok("[image: image/png]");
            out.files.push(ToolFile {
                mime_type: "text/html".into(),
                filename: None,
                bytes: b"\x89PNG\r\n\x1a\nrest".to_vec(),
            });
            Ok(out)
        }
    }

    #[tokio::test]
    async fn binary_results_become_attachment_references() {
        let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
        // The rows need no real session here (the in-memory pool has one connection).
        sqlx::query("PRAGMA foreign_keys = OFF")
            .execute(store.pool())
            .await
            .unwrap();
        let executor = DeliveringExecutor::wrap(
            Arc::new(LocalToolExecutor::new().with_tool(Arc::new(Screenshot))),
            store.clone(),
            "s".into(),
            DeliveryOptions::default(),
        );
        let call = ToolCall {
            id: "c".into(),
            name: "screenshot".into(),
            arguments: json!({}),
            signature: None,
        };
        let out = executor
            .execute(&call, ToolContext::new("c", CancellationToken::new()))
            .await
            .unwrap();
        assert!(out.files.is_empty());
        let (placeholder, reference) = out.content.split_once('\n').unwrap();
        assert_eq!(placeholder, "[image: image/png]");
        let json: Value = serde_json::from_str(
            reference
                .strip_prefix(REFERENCE_OPEN)
                .and_then(|r| r.strip_suffix(REFERENCE_CLOSE))
                .unwrap(),
        )
        .unwrap();
        // Detected from the bytes, not what the tool claimed.
        assert_eq!(json["mime_type"], "image/png");
        assert_eq!(json["filename"], "screenshot-1.png");
        let id = json["attachment_id"].as_str().unwrap();
        assert!(store.get_attachment(id).await.unwrap().is_some());
        // The picture is also shown to the model, by reference.
        assert!(matches!(
            &out.images[..],
            [ImageSource::Attachment { attachment_id, media_type, .. }]
                if attachment_id == id && media_type == "image/png"
        ));
    }

    /// A 1×1 PNG.
    const PIXEL: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

    struct Viewer;

    impl Tool for Viewer {
        fn definition(&self) -> ToolDefinition {
            ToolDefinition::new("view_image", "", json!({ "type": "object" }))
        }
    }

    #[async_trait]
    impl LocalTool for Viewer {
        async fn run(&self, _: Value, _: ToolContext) -> Result<ToolOutput, ToolError> {
            let mut out = ToolOutput::ok("pixel.png");
            out.images.push(ImageSource::Base64 {
                media_type: "image/png".into(),
                data: PIXEL.into(),
            });
            out.images.push(ImageSource::Base64 {
                media_type: "image/png".into(),
                data: STANDARD.encode(b"not a picture"),
            });
            Ok(out)
        }
    }

    #[tokio::test]
    async fn shown_images_are_kept_as_attachments() {
        let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
        sqlx::query("PRAGMA foreign_keys = OFF")
            .execute(store.pool())
            .await
            .unwrap();
        let executor = DeliveringExecutor::wrap(
            Arc::new(LocalToolExecutor::new().with_tool(Arc::new(Viewer))),
            store.clone(),
            "s".into(),
            DeliveryOptions::default(),
        );
        let call = ToolCall {
            id: "c".into(),
            name: "view_image".into(),
            arguments: json!({}),
            signature: None,
        };
        let out = executor
            .execute(&call, ToolContext::new("c", CancellationToken::new()))
            .await
            .unwrap();
        let [
            ImageSource::Attachment {
                attachment_id,
                media_type,
                width,
                ..
            },
        ] = &out.images[..]
        else {
            panic!("{:?}", out.images);
        };
        assert_eq!(media_type, "image/png");
        assert_eq!(*width, Some(1));
        let kept = store.get_attachment(attachment_id).await.unwrap().unwrap();
        assert_eq!(kept.session_id.as_deref(), Some("s"));
        // The bad one is dropped with a note the model reads.
        assert!(out.content.contains("image 2"), "{}", out.content);
    }
}
