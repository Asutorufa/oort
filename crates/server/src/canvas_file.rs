//! Live workspace files behind `render_canvas(path=…)`: resolved, checked and read the same way
//! by the tool (before it reports success) and by the pane's reload endpoint.

use std::path::Path;
use std::sync::Arc;

use axum::Router;
use axum::extract::{Json, Path as AxumPath, Query, State};
use axum::routing::get;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::api::ApiError;
use crate::manager::SessionManager;

/// Larger files would not fit an iframe's `srcdoc` comfortably.
pub const MAX_CANVAS_FILE_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Debug, Serialize)]
pub struct CanvasFile {
    /// The workspace folder alias (empty: the primary folder).
    pub root: String,
    /// The path inside that folder.
    pub path: String,
    pub etag: String,
    pub size_bytes: u64,
    /// Absent when the caller already had this `etag`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
}

/// Reads a canvas file. Errors are written for the model (and shown in the pane).
pub async fn read(
    ws: Option<&oort_tools::WorkspaceSet>,
    root: Option<&str>,
    path: &str,
    known_etag: Option<&str>,
) -> Result<CanvasFile, String> {
    let ws = ws
        .filter(|w| !w.is_empty())
        .ok_or("`path` needs a workspace folder: this chat has none")?;
    let (named, rel) = ws.resolve_target(root, path).map_err(|e| e.to_string())?;
    if rel == "." || rel.trim().is_empty() {
        return Err(format!("`{path}` is a folder, not a file"));
    }
    if crate::deliverables::is_sensitive(Path::new(rel)) {
        return Err(format!(
            "{rel} looks like a secret or credential file and is not rendered"
        ));
    }
    let (size, bytes) = named
        .backend
        .read_bytes(rel, MAX_CANVAS_FILE_BYTES)
        .await
        .map_err(|e| e.to_string())?;
    if size > MAX_CANVAS_FILE_BYTES || bytes.len() as u64 > MAX_CANVAS_FILE_BYTES {
        return Err(format!(
            "{rel} is {size} bytes; canvas files are limited to {} MiB",
            MAX_CANVAS_FILE_BYTES / (1024 * 1024)
        ));
    }
    let etag: String = Sha256::digest(&bytes)[..12]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let content = if known_etag == Some(etag.as_str()) {
        None
    } else {
        Some(String::from_utf8(bytes).map_err(|_| format!("{rel} is not UTF-8 text"))?)
    };
    Ok(CanvasFile {
        root: named.alias.clone(),
        path: rel.to_string(),
        etag,
        size_bytes: size,
        content,
    })
}

pub(crate) fn routes() -> Router<Arc<SessionManager>> {
    Router::new().route("/sessions/{id}/canvas/file", get(file))
}

#[derive(Debug, Deserialize)]
struct FileQuery {
    path: String,
    #[serde(default)]
    root: Option<String>,
    /// The pane's current version: an unchanged file comes back without `content`.
    #[serde(default)]
    etag: Option<String>,
}

/// `GET /sessions/:id/canvas/file?path=&root=&etag=`: the pane's reload source.
async fn file(
    State(m): State<Arc<SessionManager>>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<FileQuery>,
) -> Result<Json<CanvasFile>, ApiError> {
    let ws = m.session_workspace_set(&id).await?;
    read(ws.as_deref(), q.root.as_deref(), &q.path, q.etag.as_deref())
        .await
        .map(Json)
        .map_err(ApiError::BadRequest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn reads_checks_and_skips_unchanged_files() {
        let dir = std::env::temp_dir().join(format!("oort-canvas-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(dir.join("site")).unwrap();
        std::fs::write(dir.join("site/index.html"), "<p>v1</p>").unwrap();
        std::fs::write(dir.join(".env"), "KEY=1").unwrap();
        std::fs::write(dir.join("bin.html"), [0xff, 0xfe, 0x00]).unwrap();
        std::fs::write(
            dir.join("big.html"),
            vec![b'a'; MAX_CANVAS_FILE_BYTES as usize + 1],
        )
        .unwrap();
        let ws = oort_tools::WorkspaceSet::single_local(dir.canonicalize().unwrap());

        let f = read(Some(&ws), None, "site/index.html", None)
            .await
            .unwrap();
        assert_eq!(
            (f.path.as_str(), f.content.as_deref()),
            ("site/index.html", Some("<p>v1</p>"))
        );
        // The same version comes back without its content; an edit changes the etag.
        let same = read(Some(&ws), None, "site/index.html", Some(&f.etag))
            .await
            .unwrap();
        assert_eq!((same.etag.as_str(), same.content), (f.etag.as_str(), None));
        std::fs::write(dir.join("site/index.html"), "<p>v2</p>").unwrap();
        let next = read(Some(&ws), None, "site/index.html", Some(&f.etag))
            .await
            .unwrap();
        assert_ne!(next.etag, f.etag);
        assert_eq!(next.content.as_deref(), Some("<p>v2</p>"));

        for bad in [
            "../outside.html",
            ".env",
            "bin.html",
            "big.html",
            "missing.html",
            "site",
        ] {
            assert!(read(Some(&ws), None, bad, None).await.is_err(), "{bad}");
        }
        assert!(read(None, None, "site/index.html", None).await.is_err());
        assert!(
            read(Some(&ws), Some("nope"), "site/index.html", None)
                .await
                .is_err()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
