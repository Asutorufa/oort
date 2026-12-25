//! Sticker packs that plugins bring along (`sticker_packs` in `oort-plugin.toml`, #43). Their
//! files are checked like any import and copied to the other packs, so nothing is served from
//! the plugin's directory.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use oort_agent::StoreError;
use oort_plugins::Plugin;
use oort_storage::stickers::{NewStickerPack, PluginPack, valid_id};
use sha2::{Digest, Sha256};

use super::StickerService;
use super::pack::{self, Entry, MAX_STICKERS, MAX_UNPACKED_BYTES, MAX_UPLOAD_BYTES};
use crate::StickerError;

/// How deep the media may lie below a pack's directory.
const MAX_DEPTH: usize = 4;

/// The id a plugin's pack `name` has in markers: `<plugin>-<name>`, since `:` is not allowed
/// there.
pub fn pack_id(plugin: &str, name: &str) -> String {
    format!("{plugin}-{name}")
}

/// The files of a pack, not read yet.
struct Files {
    /// Path inside the pack, file on disk, size.
    list: Vec<(String, PathBuf, u64)>,
    fingerprint: String,
}

/// Finds a pack's files: `path` itself when it is a `.zip`, else the media and `pack.toml` files
/// below it. No symlink may lead out of `plugin_dir`.
fn find(plugin_dir: &Path, path: &Path) -> Result<Files, String> {
    let io = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    let mut list = Vec::new();
    let mut hash = Sha256::new();
    let mut open = vec![(String::new(), path.to_path_buf(), 0)];
    while let Some((name, path, depth)) = open.pop() {
        let real = path.canonicalize().map_err(|e| io(&path, e))?;
        if !real.starts_with(plugin_dir) {
            return Err(format!("`{name}` leads outside the plugin"));
        }
        let meta = real.metadata().map_err(|e| io(&path, e))?;
        if meta.is_dir() {
            if depth > MAX_DEPTH {
                return Err(format!("`{name}` is nested too deeply"));
            }
            for entry in real.read_dir().map_err(|e| io(&path, e))? {
                let entry = entry.map_err(|e| io(&path, e))?;
                let file = entry.file_name().to_string_lossy().into_owned();
                if !file.starts_with('.') {
                    let inner = match name.is_empty() {
                        true => file,
                        false => format!("{name}/{file}"),
                    };
                    open.push((inner, entry.path(), depth + 1));
                }
            }
        } else if depth == 0 || pack::belongs(&name) {
            list.push((name, real, meta.len()));
            if list.len() > MAX_STICKERS * 2 {
                return Err("too many files".into());
            }
        }
    }
    list.sort();
    for (name, file, size) in &list {
        let changed = file.metadata().and_then(|m| m.modified());
        let changed = changed
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos());
        hash.update(format!("{name}\0{size}\0{changed}\0"));
    }
    Ok(Files {
        list,
        fingerprint: hash.finalize().iter().map(|b| format!("{b:02x}")).collect(),
    })
}

/// Reads and checks a pack; one without a `pack.toml` is named after its directory or file.
fn read(files: Files, path: &Path) -> Result<NewStickerPack, String> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let limit = match path.is_dir() {
        true => MAX_UNPACKED_BYTES,
        false => MAX_UPLOAD_BYTES as u64,
    };
    if files.list.iter().map(|f| f.2).sum::<u64>() > limit {
        return Err(format!("larger than {} MiB", limit / 1024 / 1024));
    }
    let mut entries = Vec::new();
    for (name, file, _) in files.list {
        let bytes = std::fs::read(&file).map_err(|e| format!("{name}: {e}"))?;
        entries.push(Entry { path: name, bytes });
    }
    if !path.is_dir() {
        let zip = entries.pop().ok_or("the file is gone")?;
        entries = pack::unzip(&zip.bytes)?;
    }
    pack::build(entries, &name)
}

impl StickerService {
    /// Brings the packs of an active plugin in line with its files. What is wrong with one goes
    /// to `warnings`, and an earlier version of it stays.
    pub async fn sync_plugin(
        &self,
        plugin: &Plugin,
        warnings: &mut Vec<String>,
    ) -> Result<(), StickerError> {
        // The built-in pack has its id before any plugin could take it.
        self.ensure_ready().await;
        let declared = &plugin.manifest.sticker_packs;
        let stored = self.plugin_packs(plugin.id()).await?;
        let mut seen = BTreeSet::new();
        for (rel, path) in declared.iter().zip(&plugin.sticker_packs) {
            let known = stored.iter().find(|s| s.path == *rel);
            let current = known.map(|k| k.fingerprint.clone());
            let (dir, path) = (plugin.dir.clone(), path.clone());
            let load = move || {
                let files = find(&dir, &path)?;
                if current.as_ref() == Some(&files.fingerprint) {
                    return Ok(None);
                }
                let fingerprint = files.fingerprint.clone();
                read(files, &path).map(|p| Some((p, fingerprint)))
            };
            let loaded = tokio::task::spawn_blocking(load)
                .await
                .map_err(|e| StickerError::Internal(e.to_string()))?;
            let problem = match loaded {
                Ok(None) => None,
                Ok(Some((pack, fingerprint))) => {
                    let source = PluginPack {
                        id: pack_id(plugin.id(), &pack.id),
                        plugin_id: plugin.id().into(),
                        path: rel.clone(),
                        fingerprint,
                    };
                    let twin = seen.contains(&source.id)
                        || stored.iter().any(|s| {
                            s.id == source.id && s.path != *rel && declared.contains(&s.path)
                        });
                    if !valid_id(&source.id) {
                        Some(format!("the pack id `{}` is too long", source.id))
                    } else if twin {
                        Some(format!("another pack has the id `{}` too", pack.id))
                    } else {
                        match self.store.put_plugin_sticker_pack(&source, pack).await {
                            Ok(()) => {
                                if let Some(old) = known.filter(|k| k.id != source.id) {
                                    self.store.delete_plugin_sticker_pack(&old.id).await?;
                                }
                                seen.insert(source.id);
                                None
                            }
                            Err(StoreError::Conflict(m)) => Some(m),
                            Err(e) => return Err(e.into()),
                        }
                    }
                }
                Err(e) => Some(e),
            };
            if let Some(p) = problem {
                warnings.push(format!("{}:{rel}: {p}", plugin.id()));
            }
        }
        for gone in self.plugin_packs(plugin.id()).await? {
            if !declared.contains(&gone.path) {
                self.store.delete_plugin_sticker_pack(&gone.id).await?;
            }
        }
        self.set_plugin_available(plugin.id(), true).await
    }

    async fn plugin_packs(&self, plugin: &str) -> Result<Vec<PluginPack>, StickerError> {
        let mut all = self.store.list_plugin_sticker_packs().await?;
        all.retain(|p| p.plugin_id == plugin);
        Ok(all)
    }

    /// The packs of a plugin that is off are out of the picker and the model's reach; messages
    /// that used them still show them.
    pub async fn set_plugin_available(
        &self,
        plugin: &str,
        available: bool,
    ) -> Result<(), StickerError> {
        self.store
            .set_plugin_stickers_available(plugin, available)
            .await?;
        self.invalidate();
        Ok(())
    }

    pub async fn drop_plugin(&self, plugin: &str) -> Result<(), StickerError> {
        for p in self.plugin_packs(plugin).await? {
            self.store.delete_plugin_sticker_pack(&p.id).await?;
        }
        self.invalidate();
        Ok(())
    }
}
