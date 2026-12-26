//! Sticker packs (#45): an SQLite index (metadata, favorites, use counts, FTS5 search) over
//! media files kept in their own directory, apart from session attachments. The built-in pack
//! is compiled into the server: only its rows (switches, edits, stars) live here.

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use oort_agent::StoreError;
use serde::{Deserialize, Serialize};
use sqlx::types::Json;
use sqlx::{QueryBuilder, Sqlite};

use crate::{SqliteSessionStore, backend, classify, found, now_ms};

/// The media formats a sticker can have (Telegram's three kinds, plus PNG and GIF).
pub const FORMATS: [&str; 5] = ["png", "webp", "gif", "webm", "tgs"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow)]
pub struct StickerPack {
    pub id: String,
    pub name: String,
    pub version: String,
    pub builtin: bool,
    /// The plugin the pack came with: it decides what is in it.
    pub plugin_id: Option<String>,
    /// The Telegram sticker set name when imported from Telegram, used for one-click sync.
    pub telegram_set: Option<String>,
    /// False while that plugin is off; the pack then counts as switched off.
    pub available: bool,
    /// Shown in the composer's picker.
    pub enabled: bool,
    /// Offered to the model in new sessions whose preset does not choose packs itself.
    pub ai_enabled: bool,
    pub position: i64,
    pub sticker_count: u32,
    /// Stickers whose metadata a person or the tagging model has written.
    pub tagged_count: u32,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow)]
pub struct Sticker {
    pub pack_id: String,
    pub id: String,
    /// File name inside the pack.
    pub file: String,
    /// `png`, `webp`, `gif`, `webm` or `tgs`.
    pub format: String,
    pub label: String,
    pub emoji: String,
    /// Words written in the image (memes), or empty.
    pub text: String,
    /// Short emotion / intent tags used for search (2–4).
    #[sqlx(rename = "mood_json", json)]
    pub mood: Vec<String>,
    /// When to use it (a hint for the model).
    #[sqlx(rename = "when_hint")]
    pub when: String,
    pub tagged: bool,
    pub starred: bool,
    pub position: i64,
    pub use_count: i64,
    pub last_used_at: Option<i64>,
    pub updated_at: i64,
}

/// A sticker to store with a pack. `bytes` is `None` for the built-in pack.
#[derive(Debug, Clone, Default)]
pub struct NewSticker {
    pub id: String,
    pub file: String,
    pub format: String,
    pub label: String,
    pub emoji: String,
    pub text: String,
    pub mood: Vec<String>,
    pub when: String,
    pub tagged: bool,
    pub bytes: Option<Vec<u8>>,
}

#[derive(Debug, Clone, Default)]
pub struct NewStickerPack {
    pub id: String,
    pub name: String,
    pub version: String,
    pub builtin: bool,
    pub telegram_set: Option<String>,
    pub stickers: Vec<NewSticker>,
}

/// Where a plugin's pack comes from.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct PluginPack {
    /// The pack's id.
    pub id: String,
    pub plugin_id: String,
    /// The manifest's entry.
    #[sqlx(rename = "plugin_path")]
    pub path: String,
    /// Changes whenever the files do.
    #[sqlx(rename = "plugin_fingerprint")]
    pub fingerprint: String,
}

/// Fields of a sticker to change (`None` keeps the stored value).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct StickerEdit {
    pub label: Option<String>,
    pub emoji: Option<String>,
    pub text: Option<String>,
    pub mood: Option<Vec<String>>,
    pub when: Option<String>,
    pub starred: Option<bool>,
    pub tagged: Option<bool>,
}

#[async_trait]
pub trait StickerStore: Send + Sync {
    async fn list_sticker_packs(&self) -> Result<Vec<StickerPack>, StoreError>;
    async fn get_sticker_pack(&self, id: &str) -> Result<StickerPack, StoreError>;
    /// Every sticker of one pack, or of all packs, in pack then sticker order.
    async fn list_stickers(&self, pack_id: Option<&str>) -> Result<Vec<Sticker>, StoreError>;
    async fn get_sticker(&self, pack_id: &str, id: &str) -> Result<Option<Sticker>, StoreError>;
    /// Stores an imported pack: its files first, then its rows. An existing pack fails with
    /// `Conflict` unless `replace` is set; replacing keeps the stars and use counts of the
    /// stickers that stay, and the pack's switches.
    async fn put_sticker_pack(
        &self,
        pack: NewStickerPack,
        replace: bool,
    ) -> Result<StickerPack, StoreError>;
    /// Brings the built-in pack's rows in line with the compiled pack: new stickers are added,
    /// stickers it no longer has are removed, and what people changed is kept.
    async fn sync_builtin_sticker_pack(&self, pack: &NewStickerPack) -> Result<(), StoreError>;
    /// The packs that came with plugins.
    async fn list_plugin_sticker_packs(&self) -> Result<Vec<PluginPack>, StoreError>;
    /// Stores the pack `source.id` of a plugin, or replaces that plugin's earlier version of it.
    /// Switches, stars and use counts stay, and so does the metadata of stickers the plugin says
    /// nothing about. Fails with `Conflict` when the id is someone else's.
    async fn put_plugin_sticker_pack(
        &self,
        source: &PluginPack,
        pack: NewStickerPack,
    ) -> Result<(), StoreError>;
    /// Follows the plugin's own switch.
    async fn set_plugin_stickers_available(
        &self,
        plugin_id: &str,
        available: bool,
    ) -> Result<(), StoreError>;
    /// Deletes a pack its plugin no longer has.
    async fn delete_plugin_sticker_pack(&self, id: &str) -> Result<(), StoreError>;
    async fn set_sticker_pack_switches(
        &self,
        id: &str,
        enabled: Option<bool>,
        ai_enabled: Option<bool>,
    ) -> Result<StickerPack, StoreError>;
    /// Deletes an imported pack and its files (the built-in one and those of plugins cannot be
    /// deleted).
    async fn delete_sticker_pack(&self, id: &str) -> Result<(), StoreError>;
    async fn update_sticker(
        &self,
        pack_id: &str,
        id: &str,
        edit: StickerEdit,
    ) -> Result<Sticker, StoreError>;
    async fn record_sticker_use(&self, pack_id: &str, id: &str) -> Result<(), StoreError>;
    /// Full-text search over emoji, label, text, mood, when and pack name (every term must
    /// match), limited to `pack_ids` when given. Best matches first.
    async fn search_stickers(
        &self,
        query: &str,
        pack_ids: Option<&[String]>,
        limit: usize,
    ) -> Result<Vec<Sticker>, StoreError>;
    /// The media file of an imported sticker.
    async fn read_sticker_file(&self, sticker: &Sticker) -> Result<Vec<u8>, StoreError>;
    /// The saved Telegram Bot API token (a literal secret or `env:NAME`).
    async fn telegram_bot_token(&self) -> Result<Option<String>, StoreError>;
    /// Saves (or with `None` forgets) the Telegram Bot API token.
    async fn set_telegram_bot_token(&self, token: Option<&str>) -> Result<(), StoreError>;
}

const PACK_SELECT: &str = "SELECT p.id, p.name, p.version, p.builtin, p.plugin_id, p.telegram_set, p.available, \
     (p.enabled AND p.available) AS enabled, p.ai_enabled, p.position, p.created_at, p.updated_at, \
     (SELECT COUNT(*) FROM stickers s WHERE s.pack_id = p.id) AS sticker_count, \
     (SELECT COUNT(*) FROM stickers s WHERE s.pack_id = p.id AND s.tagged = 1) AS tagged_count \
     FROM sticker_packs p";

/// Ids are path segments: `[A-Za-z0-9_-]`, starting with a letter or digit.
pub fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id.bytes().next().is_some_and(|b| b.is_ascii_alphanumeric())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// A stored file name: one path segment, no hidden or traversing names.
fn valid_file(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('.')
        && !name.contains(['/', '\\', '\0'])
        && name != ".."
}

impl SqliteSessionStore {
    /// Where imported sticker packs are kept.
    pub fn stickers_dir(&self) -> &Path {
        &self.stickers_dir
    }

    /// Keeps sticker pack files in `dir` instead of next to the database.
    pub fn with_stickers_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.stickers_dir = dir.into();
        self
    }

    fn pack_dir(&self, pack_id: &str) -> PathBuf {
        self.stickers_dir.join(pack_id)
    }

    async fn write_pack_files(&self, pack: &NewStickerPack) -> Result<(), StoreError> {
        let dir = self.pack_dir(&pack.id);
        tokio::fs::create_dir_all(&dir).await.map_err(backend)?;
        for s in &pack.stickers {
            let Some(bytes) = &s.bytes else { continue };
            let tmp = dir.join(format!(".{}.{}.tmp", s.file, uuid::Uuid::now_v7().simple()));
            tokio::fs::write(&tmp, bytes).await.map_err(backend)?;
            tokio::fs::rename(&tmp, dir.join(&s.file))
                .await
                .map_err(backend)?;
        }
        Ok(())
    }

    /// Removes the files of `pack_id` that no row refers to any more.
    async fn prune_pack_files(&self, pack_id: &str) -> Result<(), StoreError> {
        let keep: Vec<String> = sqlx::query_scalar("SELECT file FROM stickers WHERE pack_id = ?")
            .bind(pack_id)
            .fetch_all(&self.read_pool)
            .await
            .map_err(backend)?;
        let dir = self.pack_dir(pack_id);
        let Ok(mut entries) = tokio::fs::read_dir(&dir).await else {
            return Ok(());
        };
        while let Ok(Some(entry)) = entries.next_entry().await {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !keep.contains(&name)
                && let Err(e) = tokio::fs::remove_file(entry.path()).await
            {
                tracing::warn!(file = %name, error = %e, "sticker file not removed");
            }
        }
        Ok(())
    }

    /// Who has the pack id: nobody (`None`), the user (`Some(None)`) or a plugin. The built-in
    /// pack's id is never free.
    async fn pack_owner(&self, id: &str) -> Result<Option<Option<String>>, StoreError> {
        let row: Option<(bool, Option<String>)> =
            sqlx::query_as("SELECT builtin, plugin_id FROM sticker_packs WHERE id = ?")
                .bind(id)
                .fetch_optional(&self.read_pool)
                .await
                .map_err(backend)?;
        match row {
            Some((true, _)) => Err(StoreError::Conflict(format!(
                "`{id}` is the built-in pack's id"
            ))),
            row => Ok(row.map(|(_, plugin)| plugin)),
        }
    }

    /// Writes a pack over whatever its id held.
    async fn store_pack(
        &self,
        pack: NewStickerPack,
        source: Option<&PluginPack>,
    ) -> Result<(), StoreError> {
        check_pack(&pack)?;
        // Files first: a row must never point at a file that is not there.
        self.write_pack_files(&pack).await?;
        let now = now_ms();
        let mut tx = self
            .write_pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(backend)?;
        let position: i64 =
            sqlx::query_scalar("SELECT COALESCE(MAX(position), 0) + 1 FROM sticker_packs")
                .fetch_one(&mut *tx)
                .await
                .map_err(backend)?;
        sqlx::query(
            "INSERT INTO sticker_packs (id, name, version, builtin, enabled, ai_enabled, position, \
             created_at, updated_at, plugin_id, plugin_path, plugin_fingerprint, telegram_set) \
             VALUES (?, ?, ?, 0, 1, 0, ?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT (id) DO UPDATE SET name = excluded.name, version = excluded.version, \
             updated_at = excluded.updated_at, plugin_path = excluded.plugin_path, \
             plugin_fingerprint = excluded.plugin_fingerprint, \
             telegram_set = COALESCE(excluded.telegram_set, sticker_packs.telegram_set)",
        )
        .bind(&pack.id)
        .bind(&pack.name)
        .bind(&pack.version)
        .bind(position)
        .bind(now)
        .bind(now)
        .bind(source.map(|s| &s.plugin_id))
        .bind(source.map(|s| &s.path))
        .bind(source.map(|s| &s.fingerprint))
        .bind(&pack.telegram_set)
        .execute(&mut *tx)
        .await
        .map_err(classify)?;
        let ids: Vec<&str> = pack.stickers.iter().map(|s| s.id.as_str()).collect();
        let stale: Vec<String> = sqlx::query_scalar("SELECT id FROM stickers WHERE pack_id = ?")
            .bind(&pack.id)
            .fetch_all(&mut *tx)
            .await
            .map_err(backend)?;
        for id in stale.iter().filter(|id| !ids.contains(&id.as_str())) {
            sqlx::query("DELETE FROM stickers WHERE pack_id = ? AND id = ?")
                .bind(&pack.id)
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(backend)?;
        }
        for (i, s) in pack.stickers.iter().enumerate() {
            sqlx::query(
                "INSERT INTO stickers (pack_id, id, file, format, label, emoji, text, mood_json, \
                 when_hint, tagged, position, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
                 ON CONFLICT (pack_id, id) DO UPDATE SET file = excluded.file, \
                 format = excluded.format, label = excluded.label, emoji = excluded.emoji, \
                 text = excluded.text, mood_json = excluded.mood_json, \
                 when_hint = excluded.when_hint, tagged = excluded.tagged, \
                 position = excluded.position, updated_at = excluded.updated_at",
            )
            .bind(&pack.id)
            .bind(&s.id)
            .bind(&s.file)
            .bind(&s.format)
            .bind(&s.label)
            .bind(&s.emoji)
            .bind(&s.text)
            .bind(Json(&s.mood))
            .bind(&s.when)
            .bind(s.tagged)
            .bind(i as i64)
            .bind(now)
            .execute(&mut *tx)
            .await
            .map_err(classify)?;
        }
        tx.commit().await.map_err(backend)?;
        self.prune_pack_files(&pack.id).await
    }

    async fn drop_pack(&self, id: &str) -> Result<(), StoreError> {
        sqlx::query("DELETE FROM sticker_packs WHERE id = ?")
            .bind(id)
            .execute(&self.write_pool)
            .await
            .map_err(backend)?;
        if valid_id(id)
            && let Err(e) = tokio::fs::remove_dir_all(self.pack_dir(id)).await
            && e.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(pack = %id, error = %e, "sticker pack files not removed");
        }
        Ok(())
    }
}

fn check_pack(pack: &NewStickerPack) -> Result<(), StoreError> {
    let bad = |m: String| Err(StoreError::Conflict(m));
    if !valid_id(&pack.id) {
        return bad(format!("invalid pack id `{}`", pack.id));
    }
    let mut seen = std::collections::BTreeSet::new();
    for s in &pack.stickers {
        if !valid_id(&s.id) {
            return bad(format!("invalid sticker id `{}`", s.id));
        }
        if !seen.insert(s.id.as_str()) {
            return bad(format!("duplicate sticker id `{}`", s.id));
        }
        if !valid_file(&s.file) {
            return bad(format!("invalid sticker file name `{}`", s.file));
        }
        if !FORMATS.contains(&s.format.as_str()) {
            return bad(format!("unsupported sticker format `{}`", s.format));
        }
    }
    Ok(())
}

/// Search terms for FTS5 (each one quoted).
fn fts_query(text: &str) -> String {
    text.split_whitespace()
        .map(|t| format!("\"{}\"", t.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" ")
}

#[async_trait]
impl StickerStore for SqliteSessionStore {
    async fn list_sticker_packs(&self) -> Result<Vec<StickerPack>, StoreError> {
        sqlx::query_as::<_, StickerPack>(&format!(
            "{PACK_SELECT} ORDER BY p.builtin DESC, p.position, p.created_at, p.id"
        ))
        .fetch_all(&self.read_pool)
        .await
        .map_err(backend)
    }

    async fn get_sticker_pack(&self, id: &str) -> Result<StickerPack, StoreError> {
        sqlx::query_as::<_, StickerPack>(&format!("{PACK_SELECT} WHERE p.id = ?"))
            .bind(id)
            .fetch_optional(&self.read_pool)
            .await
            .map_err(backend)?
            .ok_or_else(|| StoreError::NotFound(id.to_string()))
    }

    async fn list_stickers(&self, pack_id: Option<&str>) -> Result<Vec<Sticker>, StoreError> {
        match pack_id {
            Some(p) => {
                sqlx::query_as::<_, Sticker>(
                    "SELECT * FROM stickers WHERE pack_id = ? ORDER BY position, id",
                )
                .bind(p)
                .fetch_all(&self.read_pool)
                .await
            }
            None => {
                sqlx::query_as::<_, Sticker>(
                    "SELECT s.* FROM stickers s JOIN sticker_packs p ON p.id = s.pack_id \
                     ORDER BY p.builtin DESC, p.position, p.created_at, p.id, s.position, s.id",
                )
                .fetch_all(&self.read_pool)
                .await
            }
        }
        .map_err(backend)
    }

    async fn get_sticker(&self, pack_id: &str, id: &str) -> Result<Option<Sticker>, StoreError> {
        sqlx::query_as::<_, Sticker>("SELECT * FROM stickers WHERE pack_id = ? AND id = ?")
            .bind(pack_id)
            .bind(id)
            .fetch_optional(&self.read_pool)
            .await
            .map_err(backend)
    }

    async fn put_sticker_pack(
        &self,
        mut pack: NewStickerPack,
        replace: bool,
    ) -> Result<StickerPack, StoreError> {
        let taken = match self.pack_owner(&pack.id).await? {
            Some(Some(plugin)) => Some(format!(
                "the sticker pack `{}` belongs to plugin `{plugin}`",
                pack.id
            )),
            Some(None) if !replace => Some(format!(
                "a sticker pack with id `{}` already exists",
                pack.id
            )),
            _ => None,
        };
        if let Some(m) = taken {
            return Err(StoreError::Conflict(m));
        }
        let id = pack.id.clone();
        if replace {
            for cur in self.list_stickers(Some(&id)).await? {
                if cur.tagged
                    && let Some(s) = pack.stickers.iter_mut().find(|s| s.id == cur.id)
                    && !s.tagged
                {
                    s.label = cur.label;
                    s.emoji = cur.emoji;
                    s.text = cur.text;
                    s.mood = cur.mood;
                    s.when = cur.when;
                    s.tagged = true;
                }
            }
        }
        self.store_pack(pack, None).await?;
        self.get_sticker_pack(&id).await
    }

    async fn list_plugin_sticker_packs(&self) -> Result<Vec<PluginPack>, StoreError> {
        sqlx::query_as(
            "SELECT id, plugin_id, plugin_path, plugin_fingerprint FROM sticker_packs \
             WHERE plugin_id IS NOT NULL ORDER BY id",
        )
        .fetch_all(&self.read_pool)
        .await
        .map_err(backend)
    }

    async fn put_plugin_sticker_pack(
        &self,
        source: &PluginPack,
        mut pack: NewStickerPack,
    ) -> Result<(), StoreError> {
        match self.pack_owner(&source.id).await? {
            Some(owner) if owner.as_ref() != Some(&source.plugin_id) => {
                return Err(StoreError::Conflict(format!(
                    "a sticker pack with id `{}` already exists",
                    source.id
                )));
            }
            _ => {}
        }
        pack.id = source.id.clone();
        for cur in self.list_stickers(Some(&source.id)).await? {
            if cur.tagged
                && let Some(s) = pack.stickers.iter_mut().find(|s| s.id == cur.id)
                && !s.tagged
            {
                s.label = cur.label;
                s.emoji = cur.emoji;
                s.text = cur.text;
                s.mood = cur.mood;
                s.when = cur.when;
                s.tagged = true;
            }
        }
        self.store_pack(pack, Some(source)).await
    }

    async fn set_plugin_stickers_available(
        &self,
        plugin_id: &str,
        available: bool,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE sticker_packs SET available = ?, updated_at = ? \
             WHERE plugin_id = ? AND available != ?",
        )
        .bind(available)
        .bind(now_ms())
        .bind(plugin_id)
        .bind(available)
        .execute(&self.write_pool)
        .await
        .map_err(backend)?;
        Ok(())
    }

    async fn delete_plugin_sticker_pack(&self, id: &str) -> Result<(), StoreError> {
        self.drop_pack(id).await
    }

    async fn sync_builtin_sticker_pack(&self, pack: &NewStickerPack) -> Result<(), StoreError> {
        check_pack(pack)?;
        let now = now_ms();
        let mut tx = self
            .write_pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(backend)?;
        sqlx::query(
            "INSERT INTO sticker_packs (id, name, version, builtin, enabled, ai_enabled, position, \
             created_at, updated_at) VALUES (?, ?, ?, 1, 1, 0, 0, ?, ?) \
             ON CONFLICT (id) DO UPDATE SET name = excluded.name, version = excluded.version, \
             builtin = 1",
        )
        .bind(&pack.id)
        .bind(&pack.name)
        .bind(&pack.version)
        .bind(now)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(classify)?;
        let stored: Vec<String> = sqlx::query_scalar("SELECT id FROM stickers WHERE pack_id = ?")
            .bind(&pack.id)
            .fetch_all(&mut *tx)
            .await
            .map_err(backend)?;
        for id in &stored {
            if !pack.stickers.iter().any(|s| &s.id == id) {
                sqlx::query("DELETE FROM stickers WHERE pack_id = ? AND id = ?")
                    .bind(&pack.id)
                    .bind(id)
                    .execute(&mut *tx)
                    .await
                    .map_err(backend)?;
            }
        }
        for (i, s) in pack.stickers.iter().enumerate() {
            // Metadata is the compiled pack's until someone edits it (`tagged` stays as stored).
            sqlx::query(
                "INSERT INTO stickers (pack_id, id, file, format, label, emoji, text, mood_json, \
                 when_hint, tagged, position, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?) \
                 ON CONFLICT (pack_id, id) DO UPDATE SET file = excluded.file, \
                 format = excluded.format, position = excluded.position",
            )
            .bind(&pack.id)
            .bind(&s.id)
            .bind(&s.file)
            .bind(&s.format)
            .bind(&s.label)
            .bind(&s.emoji)
            .bind(&s.text)
            .bind(Json(&s.mood))
            .bind(&s.when)
            .bind(i as i64)
            .bind(now)
            .execute(&mut *tx)
            .await
            .map_err(classify)?;
        }
        tx.commit().await.map_err(backend)
    }

    async fn set_sticker_pack_switches(
        &self,
        id: &str,
        enabled: Option<bool>,
        ai_enabled: Option<bool>,
    ) -> Result<StickerPack, StoreError> {
        let pack = self.get_sticker_pack(id).await?;
        if enabled == Some(true) && !pack.available {
            return Err(StoreError::Conflict(format!(
                "plugin `{}`, which this sticker pack belongs to, is off",
                pack.plugin_id.unwrap_or_default()
            )));
        }
        let done = sqlx::query(
            "UPDATE sticker_packs SET enabled = COALESCE(?, enabled), \
             ai_enabled = COALESCE(?, ai_enabled), updated_at = ? WHERE id = ?",
        )
        .bind(enabled)
        .bind(ai_enabled)
        .bind(now_ms())
        .bind(id)
        .execute(&self.write_pool)
        .await
        .map_err(backend)?;
        found(done.rows_affected(), id)?;
        self.get_sticker_pack(id).await
    }

    async fn delete_sticker_pack(&self, id: &str) -> Result<(), StoreError> {
        let pack = self.get_sticker_pack(id).await?;
        if pack.builtin {
            return Err(StoreError::Conflict(
                "the built-in sticker pack cannot be deleted (switch it off instead)".into(),
            ));
        }
        if let Some(plugin) = pack.plugin_id {
            return Err(StoreError::Conflict(format!(
                "this sticker pack belongs to plugin `{plugin}`: switch the pack off, or \
                 uninstall the plugin"
            )));
        }
        self.drop_pack(id).await
    }

    async fn update_sticker(
        &self,
        pack_id: &str,
        id: &str,
        edit: StickerEdit,
    ) -> Result<Sticker, StoreError> {
        let mut cur = self
            .get_sticker(pack_id, id)
            .await?
            .ok_or_else(|| StoreError::NotFound(format!("{pack_id}/{id}")))?;
        let metadata = edit.label.is_some()
            || edit.emoji.is_some()
            || edit.text.is_some()
            || edit.mood.is_some()
            || edit.when.is_some();
        if let Some(v) = edit.label {
            cur.label = v.trim().to_string();
        }
        if let Some(v) = edit.emoji {
            cur.emoji = v.trim().to_string();
        }
        if let Some(v) = edit.text {
            cur.text = v.trim().to_string();
        }
        if let Some(v) = edit.mood {
            cur.mood = v
                .into_iter()
                .map(|m| m.trim().to_string())
                .filter(|m| !m.is_empty())
                .take(8)
                .collect();
        }
        if let Some(v) = edit.when {
            cur.when = v.trim().to_string();
        }
        if let Some(v) = edit.starred {
            cur.starred = v;
        }
        // Writing metadata by hand (or by the tagging model) counts as tagged.
        cur.tagged = edit.tagged.unwrap_or(cur.tagged || metadata);
        cur.updated_at = now_ms();
        sqlx::query(
            "UPDATE stickers SET label = ?, emoji = ?, text = ?, mood_json = ?, when_hint = ?, \
             starred = ?, tagged = ?, updated_at = ? WHERE pack_id = ? AND id = ?",
        )
        .bind(&cur.label)
        .bind(&cur.emoji)
        .bind(&cur.text)
        .bind(Json(&cur.mood))
        .bind(&cur.when)
        .bind(cur.starred)
        .bind(cur.tagged)
        .bind(cur.updated_at)
        .bind(pack_id)
        .bind(id)
        .execute(&self.write_pool)
        .await
        .map_err(backend)?;
        Ok(cur)
    }

    async fn record_sticker_use(&self, pack_id: &str, id: &str) -> Result<(), StoreError> {
        let done = sqlx::query(
            "UPDATE stickers SET use_count = use_count + 1, last_used_at = ? \
             WHERE pack_id = ? AND id = ?",
        )
        .bind(now_ms())
        .bind(pack_id)
        .bind(id)
        .execute(&self.write_pool)
        .await
        .map_err(backend)?;
        found(done.rows_affected(), &format!("{pack_id}/{id}"))
    }

    async fn search_stickers(
        &self,
        query: &str,
        pack_ids: Option<&[String]>,
        limit: usize,
    ) -> Result<Vec<Sticker>, StoreError> {
        let text = query.trim();
        let limit = limit.clamp(1, 200);
        if pack_ids.is_some_and(<[String]>::is_empty) {
            return Ok(vec![]);
        }
        let terms: Vec<&str> = text.split_whitespace().collect();
        // Trigram FTS needs 3 characters a term; emoji and short words go through LIKE.
        let short = terms.iter().any(|t| t.chars().count() < 3);
        let mut qb = QueryBuilder::<Sqlite>::new("");
        let order = if terms.is_empty() {
            qb.push("SELECT s.* FROM stickers s WHERE 1 = 1");
            " ORDER BY s.starred DESC, s.use_count DESC, s.position LIMIT "
        } else if short {
            qb.push(
                "SELECT s.* FROM stickers s JOIN sticker_packs p ON p.id = s.pack_id WHERE 1 = 1",
            );
            for t in &terms {
                let like = format!(
                    "%{}%",
                    t.replace('\\', "\\\\")
                        .replace('%', "\\%")
                        .replace('_', "\\_")
                );
                qb.push(" AND (");
                let mut any = qb.separated(" OR ");
                for col in [
                    "s.emoji",
                    "s.label",
                    "s.text",
                    "s.mood_json",
                    "s.when_hint",
                    "p.name",
                    "s.id",
                ] {
                    any.push(col)
                        .push_unseparated(" LIKE ")
                        .push_bind_unseparated(like.clone())
                        .push_unseparated(" ESCAPE '\\'");
                }
                qb.push(")");
            }
            " ORDER BY s.starred DESC, s.use_count DESC, s.position LIMIT "
        } else {
            qb.push(
                "SELECT s.* FROM stickers_fts f JOIN stickers s ON s.rowid = f.rowid \
                 WHERE stickers_fts MATCH ",
            )
            .push_bind(fts_query(text));
            " ORDER BY bm25(stickers_fts) - s.starred * 0.5, s.use_count DESC LIMIT "
        };
        if let Some(ids) = pack_ids {
            qb.push(" AND s.pack_id IN (");
            let mut list = qb.separated(", ");
            for id in ids {
                list.push_bind(id);
            }
            qb.push(")");
        }
        qb.push(order).push_bind(limit as i64);
        qb.build_query_as::<Sticker>()
            .fetch_all(&self.read_pool)
            .await
            .map_err(backend)
    }

    async fn read_sticker_file(&self, sticker: &Sticker) -> Result<Vec<u8>, StoreError> {
        if !valid_id(&sticker.pack_id) || !valid_file(&sticker.file) {
            return Err(StoreError::NotFound(sticker.file.clone()));
        }
        tokio::fs::read(self.pack_dir(&sticker.pack_id).join(&sticker.file))
            .await
            .map_err(|e| match e.kind() {
                std::io::ErrorKind::NotFound => StoreError::NotFound(sticker.file.clone()),
                _ => backend(e),
            })
    }

    async fn telegram_bot_token(&self) -> Result<Option<String>, StoreError> {
        let token: Option<String> =
            sqlx::query_scalar("SELECT telegram_bot_token FROM sticker_settings WHERE id = 1")
                .fetch_optional(&self.read_pool)
                .await
                .map_err(backend)?
                .flatten();
        Ok(token.filter(|t| !t.is_empty()))
    }

    async fn set_telegram_bot_token(&self, token: Option<&str>) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO sticker_settings (id, telegram_bot_token, updated_at) VALUES (1, ?, ?) \
             ON CONFLICT (id) DO UPDATE SET telegram_bot_token = excluded.telegram_bot_token, \
             updated_at = excluded.updated_at",
        )
        .bind(token.map(str::trim).filter(|t| !t.is_empty()))
        .bind(now_ms())
        .execute(&self.write_pool)
        .await
        .map_err(backend)?;
        Ok(())
    }
}
