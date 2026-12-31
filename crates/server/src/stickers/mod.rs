//! What a chat adds to its stickers ([`oort_stickers`], #45): the packs it may use, the
//! workspace files new stickers are made from, and the REST API.

pub mod api;

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use oort_agent::{SessionStore, ToolError};
use oort_stickers::tools::StickerFiles;
use oort_stickers::{StickerScope, StickerService, prompt_section};
use oort_tools::LocalImageReader;

use crate::bots::avatar::{self, BotAvatars};
use crate::config::SessionConfig;
use crate::deliverables::{DeliveryOptions, read_workspace_file};

/// Reads a session's configured sticker scope from persisted session metadata.
pub(crate) async fn sticker_scope_from_store(
    store: &dyn SessionStore,
    session_id: &str,
) -> StickerScope {
    let Ok(stored) = store.load_state(session_id).await else {
        return StickerScope::default();
    };
    let Ok(cfg) = serde_json::from_value::<SessionConfig>(stored.meta.config) else {
        return StickerScope::default();
    };
    StickerScope {
        packs: cfg.sticker_packs,
        choice: cfg.sticker_choice,
    }
}

/// Builds the sticker prompt section for a session when stickers are active.
pub(crate) async fn sticker_prompt_for(
    store: &dyn SessionStore,
    stickers: &StickerService,
    session_id: &str,
    searchable: bool,
) -> Option<String> {
    let scope = sticker_scope_from_store(store, session_id).await;
    let packs = scope.resolve(stickers).await.ok()?;
    if packs.is_empty() {
        return None;
    }
    let (palette, total) = stickers.palette(&packs, session_id).await.ok()?;
    prompt_section(&palette, total, searchable)
}

/// A local workspace the sticker tools read from, under the same rules as delivered files.
struct WorkspaceFiles(PathBuf);

#[async_trait]
impl StickerFiles for WorkspaceFiles {
    async fn read(&self, path: &str, max: usize) -> Result<Vec<u8>, ToolError> {
        let options = DeliveryOptions {
            max_bytes: max as u64,
            allow_sensitive: false,
        };
        Ok(read_workspace_file(&self.0, path, options).await?.bytes)
    }
}

pub(crate) fn workspace_files(root: Option<PathBuf>) -> Option<Arc<dyn StickerFiles>> {
    root.map(|r| Arc::new(WorkspaceFiles(r)) as _)
}

/// Resolves `/api/stickers/<pack>/<id>/file` and `/api/bots/<id>/avatar/anchor` URLs for
/// `view_image` (including bot avatars).
struct LocalImages {
    stickers: Arc<StickerService>,
    avatars: Arc<BotAvatars>,
}

#[async_trait]
impl LocalImageReader for LocalImages {
    async fn read(&self, api_path: &str) -> Result<Vec<u8>, ToolError> {
        let path = api_path.split('?').next().unwrap_or(api_path);
        if let Some(rest) = path.strip_prefix("/api/stickers/")
            && let Some(stem) = rest.strip_suffix("/file")
            && let Some((pack, id)) = stem.split_once('/')
            && !pack.is_empty()
            && !id.is_empty()
            && !id.contains('/')
        {
            let (bytes, _mime) = self
                .stickers
                .file(pack, id)
                .await
                .map_err(|e| ToolError::Failed(e.to_string()))?;
            return Ok(bytes);
        }
        if let Some(id) = avatar::anchor_bot(path) {
            let anchor = self.avatars.anchor(id).await;
            return Ok(anchor.map_err(|e| ToolError::Failed(e.to_string()))?.bytes);
        }
        Err(ToolError::Failed(format!(
            "unsupported local image path `{api_path}`"
        )))
    }
}

pub(crate) fn local_image_reader(
    stickers: Arc<StickerService>,
    avatars: Arc<BotAvatars>,
) -> Arc<dyn LocalImageReader> {
    Arc::new(LocalImages { stickers, avatars })
}

#[cfg(test)]
mod tests {
    use oort_agent::ToolContext;
    use oort_stickers::tools::{
        READ_STICKER_PACK, SAVE_STICKER, SAVE_STICKER_PACK, executor, preview,
    };
    use serde_json::{Value, json};

    use super::*;

    /// A 1×1 PNG.
    const PNG: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0x0D, 0x49, 0x48, 0x44, 0x52, 0,
        0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0, 0x1F, 0x15, 0xC4, 0x89, 0, 0, 0, 0x0D, 0x49, 0x44,
        0x41, 0x54, 0x78, 0x9C, 0x63, 0x60, 0, 0x02, 0, 0, 0x05, 0, 0x01, 0xE9, 0xFA, 0xDC, 0xD8,
        0, 0, 0, 0, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];

    #[tokio::test]
    async fn makes_edits_finds_and_deletes_stickers_in_chat() {
        use oort_agent::ToolExecutor;
        use oort_llm::ToolCall;
        use tokio_util::sync::CancellationToken;

        let store = Arc::new(oort_storage::SqliteSessionStore::in_memory().await.unwrap());
        let service = Arc::new(StickerService::new(store));
        let root =
            std::env::temp_dir().join(format!("oort-sticker-tools-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(root.join("out")).unwrap();
        std::fs::write(root.join("out/cat_ok.png"), PNG).unwrap();
        std::fs::write(root.join("out/fake.png"), b"<svg/>").unwrap();
        let ex = executor(service.clone(), workspace_files(Some(root.clone())));
        let call = |name: &str, arguments: Value| {
            let ex = &ex;
            let call = ToolCall {
                id: "c".into(),
                name: name.into(),
                arguments,
                signature: None,
            };
            async move {
                ex.execute(&call, ToolContext::new("c", CancellationToken::new()))
                    .await
                    .map(|o| o.content)
            }
        };

        let out = call(SAVE_STICKER_PACK, json!({ "pack": "cats", "name": "Cats", "ai_enabled": true,
            "files": [{ "path": "out/cat_ok.png", "label": "OK", "emoji": "👌", "mood": ["agree"] }] }))
        .await
        .unwrap();
        assert!(out.contains("Created sticker pack `cats`"), "{out}");
        // Uploads' checks apply: an SVG named .png is refused, and so is a path outside.
        assert!(
            call(
                SAVE_STICKER,
                json!({ "pack": "cats", "id": "bad", "path": "out/fake.png" })
            )
            .await
            .is_err()
        );
        assert!(
            call(
                SAVE_STICKER,
                json!({ "pack": "cats", "id": "x", "path": "../../etc/passwd" })
            )
            .await
            .is_err()
        );

        let out = call(
            SAVE_STICKER,
            json!({ "pack": "cats", "id": "cat_ok", "when": "to agree", "mood": ["yes", "agree"] }),
        )
        .await
        .unwrap();
        assert!(out.contains("[sticker:cats/cat_ok]"), "{out}");
        let read = call(READ_STICKER_PACK, json!({ "pack": "cats" }))
            .await
            .unwrap();
        assert!(read.contains("to agree") && read.contains("👌"), "{read}");
        // The search index changed at once.
        let found = service.search("agree", None, 5).await.unwrap();
        assert_eq!(found.len(), 1);

        let p = preview(
            &service,
            SAVE_STICKER,
            &json!({ "pack": "cats", "id": "cat_ok", "label": "Okay" }),
        )
        .await
        .unwrap();
        assert_eq!(p["before"]["label"], "OK");
        assert_eq!(p["after"]["label"], "Okay");

        // The built-in pack only switches.
        assert!(
            call(
                SAVE_STICKER_PACK,
                json!({ "pack": "oort-basic", "remove": ["wave"] })
            )
            .await
            .is_err()
        );
        call(
            SAVE_STICKER,
            json!({ "pack": "cats", "id": "cat_ok", "delete": true }),
        )
        .await
        .unwrap();
        assert!(
            service
                .catalog()
                .await
                .unwrap()
                .get("cats", "cat_ok")
                .is_none()
        );
        call(SAVE_STICKER_PACK, json!({ "pack": "cats", "delete": true }))
            .await
            .unwrap();
        assert!(service.catalog().await.unwrap().pack("cats").is_none());
        let _ = std::fs::remove_dir_all(root);
    }
}
