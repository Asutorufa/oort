//! Animated avatar packs of bots (#328): a still `anchor` and a clip for `idle`, `thinking`,
//! `working` and `done`, in `<data dir>/bots/<bot id>/avatar/` with a `manifest.json`.
//!
//! A bot with a pack has an ordinary `image` avatar, the anchor, so whatever shows avatars needs
//! to know nothing of packs. `avatar_pack_version` says that the pack is in use, and changes with
//! its files. A bot given another avatar no longer uses its pack, but the files stay until the
//! pack is cleared or the bot deleted. The built-in bot has a pack in the binary ([`builtin`]).

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use oort_agent::{BotProfile, ConfigStore, PresetRecord};
use oort_storage::stickers::valid_id;
use sha2::{Digest, Sha256};
use tokio::sync::RwLock;

use crate::api::ApiError;

pub mod api;
pub(crate) mod builtin;
mod manifest;
mod media;
#[cfg(test)]
mod tests;

use manifest::{MANIFEST, Pack};
pub use manifest::{MAX_FILE_BYTES, MAX_PACK_BYTES, Manifest, Slot};

/// Where the still picture of a bot's pack is served.
fn anchor_path(id: &str) -> String {
    format!("/api/bots/{id}/avatar/anchor")
}

/// The bot whose anchor is at `path` (without a query).
pub(crate) fn anchor_bot(path: &str) -> Option<&str> {
    path.strip_prefix("/api/bots/")?
        .strip_suffix("/avatar/anchor")
        .filter(|id| valid_id(id))
}

/// Whether a bot's avatar is the still picture of its own pack.
pub(crate) fn uses_pack(id: &str, bot: &BotProfile) -> bool {
    let path = bot.avatar_ref.as_deref().unwrap_or_default().trim();
    let path = path.split(['?', '#']).next().unwrap_or_default();
    bot.avatar_kind.as_deref() == Some("image") && path == anchor_path(id)
}

/// Makes the pack fields agree after a change of the avatar: with another avatar the pack is no
/// longer used, and an older address of the anchor becomes the present one.
pub(crate) fn settle(id: &str, bot: &mut BotProfile) {
    if !uses_pack(id, bot) {
        bot.avatar_pack_version = None;
    } else if let Some(v) = &bot.avatar_pack_version {
        bot.avatar_ref = Some(format!("{}?v={v}", anchor_path(id)));
    }
}

/// A file of a pack.
#[derive(Debug)]
pub struct File {
    pub bytes: Vec<u8>,
    pub mime: &'static str,
}

impl File {
    pub fn etag(&self) -> String {
        let hash = Sha256::digest(&self.bytes);
        let hex: String = hash[..12].iter().map(|b| format!("{b:02x}")).collect();
        format!("\"{hex}\"")
    }
}

/// A change of what a manifest says besides its files.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Patch {
    background: Option<String>,
    #[serde(default, deserialize_with = "crate::projects_api::double_option")]
    theme_hint: Option<Option<String>>,
    /// `true` uses a pack whose files are still there again.
    active: Option<bool>,
}

fn io(e: std::io::Error) -> ApiError {
    ApiError::Internal(format!("avatar pack: {e}"))
}

pub struct BotAvatars {
    dir: PathBuf,
    config: Arc<dyn ConfigStore>,
    /// Written while files change, so that nothing reads half a change.
    files: RwLock<()>,
}

impl BotAvatars {
    pub fn new(dir: PathBuf, config: Arc<dyn ConfigStore>) -> Self {
        Self {
            dir,
            config,
            files: RwLock::default(),
        }
    }

    /// Only for ids that passed [`Self::bot`] or [`valid_id`].
    fn pack_dir(&self, id: &str) -> PathBuf {
        self.dir.join(id).join("avatar")
    }

    /// The bot, if it can have a pack. One of a plugin cannot (its preset is written anew
    /// whenever plugins are read): its id has a `:`, which `valid_id` does not take.
    async fn bot(&self, id: &str) -> Result<PresetRecord, ApiError> {
        let preset = self.config.get_preset(id).await?;
        if !preset.bot.is_bot || !valid_id(id) {
            return Err(ApiError::BadRequest(format!(
                "`{id}` cannot have an avatar pack: it is not a bot of yours"
            )));
        }
        Ok(preset)
    }

    /// The manifest on disk, without looking at the bot or locking.
    async fn stored(&self, id: &str) -> Result<Option<Manifest>, ApiError> {
        match read_plain(&self.pack_dir(id).join(MANIFEST)).await? {
            None => Ok(None),
            Some(bytes) => Manifest::parse(&bytes)
                .map(Some)
                .map_err(ApiError::Internal),
        }
    }

    /// The manifest of the pack on disk, or else of the built-in one.
    async fn existing(&self, id: &str) -> Result<Manifest, ApiError> {
        self.stored(id)
            .await?
            .or_else(|| builtin::pack(id).map(|p| p.manifest.clone()))
            .ok_or_else(|| ApiError::NotFound(format!("bot {id} has no avatar pack")))
    }

    pub async fn manifest(&self, id: &str) -> Result<Manifest, ApiError> {
        self.bot(id).await?;
        let _reading = self.files.read().await;
        self.existing(id).await
    }

    pub async fn anchor(&self, id: &str) -> Result<File, ApiError> {
        self.file(id, Slot::Anchor.as_str()).await
    }

    /// A file that the manifest names, or `anchor` for the anchor whatever its type.
    pub async fn file(&self, id: &str, name: &str) -> Result<File, ApiError> {
        self.bot(id).await?;
        let _reading = self.files.read().await;
        let manifest = self.existing(id).await?;
        let missing = || ApiError::NotFound(format!("avatar file {name}"));
        let name = if name == Slot::Anchor.as_str() {
            manifest.anchor.as_str()
        } else {
            manifest.files().find(|f| *f == name).ok_or_else(missing)?
        };
        let mime = media::mime_of(name).ok_or_else(missing)?;
        // Unmodified slots of the built-in pack stay in the binary instead of being copied to disk,
        // so updating the binary updates every slot the user did not replace.
        if !manifest.builtin
            && let Some(bytes) = read_plain(&self.pack_dir(id).join(name)).await?
        {
            return Ok(File { bytes, mime });
        }
        let bytes = builtin::pack(id)
            .into_iter()
            .flat_map(|p| &p.files)
            .find(|(n, _)| n == name)
            .map(|(_, b)| b.clone());
        Ok(File {
            bytes: bytes.ok_or_else(missing)?,
            mime,
        })
    }

    /// Puts a file into a slot, and uses the pack.
    pub async fn put(&self, id: &str, slot: Slot, bytes: &[u8]) -> Result<PresetRecord, ApiError> {
        self.bot(id).await?;
        if bytes.len() > MAX_FILE_BYTES {
            return Err(ApiError::BadRequest(format!(
                "the file is larger than {} MiB",
                MAX_FILE_BYTES / 1024 / 1024
            )));
        }
        let media = media::check(bytes, slot == Slot::Anchor).map_err(ApiError::BadRequest)?;
        let _writing = self.files.write().await;
        let old = self
            .stored(id)
            .await?
            .or_else(|| builtin::pack(id).map(|p| p.manifest.clone()));
        let mut new = match (&old, slot) {
            (Some(m), _) => Manifest {
                builtin: false,
                ..m.clone()
            },
            (None, Slot::Anchor) => Manifest::new(slot.file(&media)),
            (None, _) => {
                return Err(ApiError::BadRequest(
                    "add the `anchor` picture first".into(),
                ));
            }
        };
        let dir = self.pack_dir(id);
        let mut total = bytes.len() as u64;
        for other in Slot::ALL.into_iter().filter(|s| *s != slot) {
            if let Some(f) = old.as_ref().and_then(|m| m.file(other)) {
                total += match tokio::fs::metadata(dir.join(f)).await {
                    Ok(m) => m.len(),
                    Err(_) => builtin::pack(id)
                        .and_then(|p| p.files.iter().find(|(n, _)| n == f))
                        .map_or(0, |(_, b)| b.len() as u64),
                };
            }
        }
        if total > MAX_PACK_BYTES {
            return Err(ApiError::BadRequest(format!(
                "the pack would be larger than {} MiB",
                MAX_PACK_BYTES / 1024 / 1024
            )));
        }
        new.set(slot, &media);
        tokio::fs::create_dir_all(&dir).await.map_err(io)?;
        write(&dir, &slot.file(&media), bytes).await?;
        self.write_manifest(&dir, old.as_ref(), &new).await?;
        self.point(id, true).await
    }

    /// Takes the file out of a slot. The anchor stays as long as the pack does.
    pub async fn remove(&self, id: &str, slot: Slot) -> Result<PresetRecord, ApiError> {
        self.bot(id).await?;
        if slot == Slot::Anchor {
            return Err(ApiError::BadRequest(
                "a pack needs its `anchor`: replace it, or clear the whole pack".into(),
            ));
        }
        let _writing = self.files.write().await;
        let old = self.existing(id).await?;
        let mut new = Manifest {
            builtin: false,
            ..old.clone()
        };
        if new.states.remove(slot.as_str()).is_none() {
            return Err(ApiError::NotFound(format!("no `{}` clip", slot.as_str())));
        }
        let dir = self.pack_dir(id);
        tokio::fs::create_dir_all(&dir).await.map_err(io)?;
        self.write_manifest(&dir, Some(&old), &new).await?;
        self.point(id, false).await
    }

    pub async fn patch(&self, id: &str, patch: Patch) -> Result<PresetRecord, ApiError> {
        self.bot(id).await?;
        if patch.active == Some(false) {
            return Err(ApiError::BadRequest(
                "`active` can only be true: give the bot another avatar to stop using its pack"
                    .into(),
            ));
        }
        let _writing = self.files.write().await;
        let old = self.existing(id).await?;
        let mut new = old.clone();
        if let Some(b) = patch.background {
            new.background = b;
        }
        if let Some(t) = patch.theme_hint {
            new.theme_hint = t;
        }
        new.check().map_err(ApiError::BadRequest)?;
        if new == old {
            return self.point(id, patch.active == Some(true)).await;
        }
        let dir = self.pack_dir(id);
        // Reverting metadata to the built-in defaults with no custom files on disk restores the pure
        // built-in state instead of leaving an orphaned `manifest.json` behind.
        if let Some(pack) = builtin::pack(id) {
            let mut plain = pack.manifest.clone();
            plain.builtin = false;
            let mut cand = new.clone();
            cand.builtin = false;
            if cand == plain && !has_disk_media(&dir).await? {
                remove_dir(&dir).await?;
                return self.point(id, patch.active == Some(true)).await;
            }
        }
        new.builtin = false;
        tokio::fs::create_dir_all(&dir).await.map_err(io)?;
        self.write_manifest(&dir, Some(&old), &new).await?;
        self.point(id, patch.active == Some(true)).await
    }

    /// After an import: the built-in bot of a bundle shows its pack, which has no version there.
    pub async fn resume_builtin(&self) -> Result<(), ApiError> {
        let id = builtin::OORT_BOT;
        let Ok(preset) = self.config.get_preset(id).await else {
            return Ok(()); // deleted
        };
        if uses_pack(id, &preset.bot) && preset.bot.avatar_pack_version.is_none() {
            let _writing = self.files.write().await;
            self.point(id, true).await?;
        }
        Ok(())
    }

    /// Replaces the whole pack with that of a `.zip`, and uses it.
    pub async fn import(&self, id: &str, zip: Vec<u8>) -> Result<PresetRecord, ApiError> {
        self.bot(id).await?;
        let Pack { manifest, files } =
            tokio::task::spawn_blocking(move || manifest::from_zip(&zip))
                .await
                .map_err(|e| ApiError::Internal(e.to_string()))?
                .map_err(ApiError::BadRequest)?;
        let _writing = self.files.write().await;
        self.replace(id, &manifest, &files).await?;
        self.point(id, true).await
    }

    /// Puts a whole pack in the place of the one on disk.
    async fn replace(
        &self,
        id: &str,
        manifest: &Manifest,
        files: &[(String, Vec<u8>)],
    ) -> Result<(), ApiError> {
        let dir = self.pack_dir(id);
        let fresh = dir.with_file_name(format!(".avatar-{}", revision()));
        let written = async {
            tokio::fs::create_dir_all(&fresh).await.map_err(io)?;
            for (name, bytes) in files {
                write(&fresh, name, bytes).await?;
            }
            write(&fresh, MANIFEST, &manifest.to_json()).await?;
            remove_dir(&dir).await?;
            tokio::fs::rename(&fresh, &dir).await.map_err(io)
        }
        .await;
        if written.is_err() {
            let _ = remove_dir(&fresh).await;
        }
        written
    }

    /// Deletes the pack. A bot that used it has no avatar of its own then, and the built-in one
    /// has its built-in pack again.
    pub async fn clear(&self, id: &str) -> Result<PresetRecord, ApiError> {
        let mut preset = self.bot(id).await?;
        let _writing = self.files.write().await;
        if builtin::pack(id).is_some() {
            if self.stored(id).await?.is_none() {
                return Err(ApiError::BadRequest(
                    "the built-in pack cannot be cleared: give the bot another avatar".into(),
                ));
            }
            remove_dir(&self.pack_dir(id)).await?;
            return self.point(id, false).await;
        }
        if uses_pack(id, &preset.bot) {
            preset.bot.avatar_kind = None;
            preset.bot.avatar_ref = None;
            preset.bot.avatar_pack_version = None;
            self.save(&mut preset).await?;
        }
        remove_dir(&self.pack_dir(id)).await?;
        Ok(preset)
    }

    /// Deletes the files of a bot that was deleted.
    pub async fn forget(&self, id: &str) {
        if !valid_id(id) {
            return;
        }
        let _writing = self.files.write().await;
        if let Err(e) = remove_dir(&self.dir.join(id)).await {
            tracing::warn!(bot = id, error = %e, "the files of a deleted bot remain");
        }
    }

    /// Writes the manifest, then removes the files that only the old one names.
    async fn write_manifest(
        &self,
        dir: &Path,
        old: Option<&Manifest>,
        new: &Manifest,
    ) -> Result<(), ApiError> {
        write(dir, MANIFEST, &new.to_json()).await?;
        for file in old.iter().flat_map(|m| m.files()) {
            if !new.files().any(|f| f == file)
                && let Err(e) = tokio::fs::remove_file(dir.join(file)).await
                && e.kind() != ErrorKind::NotFound
            {
                tracing::warn!(file, error = %e, "avatar file not removed");
            }
        }
        Ok(())
    }

    /// Gives the bot the new revision of its pack. One that shows another avatar keeps it, unless
    /// the pack is to be used.
    async fn point(&self, id: &str, activate: bool) -> Result<PresetRecord, ApiError> {
        let mut preset = self.bot(id).await?;
        if activate {
            preset.bot.avatar_kind = Some("image".into());
            preset.bot.avatar_ref = Some(anchor_path(id));
        } else if preset.bot.avatar_pack_version.is_none() {
            return Ok(preset);
        }
        preset.bot.avatar_pack_version = Some(if self.existing(id).await?.builtin {
            builtin::VERSION.into()
        } else {
            revision()
        });
        settle(id, &mut preset.bot);
        self.save(&mut preset).await?;
        Ok(preset)
    }

    async fn save(&self, preset: &mut PresetRecord) -> Result<(), ApiError> {
        preset.updated_at = crate::now_ms().max(preset.updated_at + 1);
        Ok(self.config.update_preset(preset).await?)
    }
}

/// The random end of an id: never the same twice.
fn revision() -> String {
    let id = uuid::Uuid::now_v7().simple().to_string();
    id[20..].to_string()
}

/// A regular file's bytes; a link is not followed. `None`: there is none.
async fn read_plain(path: &Path) -> Result<Option<Vec<u8>>, ApiError> {
    match tokio::fs::symlink_metadata(path).await {
        Ok(m) if m.is_file() => tokio::fs::read(path).await.map(Some).map_err(io),
        Ok(_) => Ok(None),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io(e)),
    }
}

/// Writes a file as a whole: what reads it never sees a part.
async fn write(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), ApiError> {
    let tmp = dir.join(format!(".{name}.{}.tmp", revision()));
    let written = async {
        tokio::fs::write(&tmp, bytes).await?;
        tokio::fs::rename(&tmp, dir.join(name)).await
    }
    .await;
    if written.is_err() {
        let _ = tokio::fs::remove_file(&tmp).await;
    }
    written.map_err(io)
}

async fn has_disk_media(dir: &Path) -> Result<bool, ApiError> {
    let mut entries = match tokio::fs::read_dir(dir).await {
        Ok(e) => e,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(io(e)),
    };
    while let Some(entry) = entries.next_entry().await.map_err(io)? {
        if entry.file_name().to_str() != Some(MANIFEST) {
            return Ok(true);
        }
    }
    Ok(false)
}

async fn remove_dir(dir: &Path) -> Result<(), ApiError> {
    match tokio::fs::remove_dir_all(dir).await {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(io(e)),
        _ => Ok(()),
    }
}
