//! Loading plugin directories.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use serde_json::Value;

use crate::manifest::{Manifest, PresetFile};
use crate::{PluginError, valid_id};

pub const MANIFEST: &str = "oort-plugin.toml";

/// A usable plugin: its manifest is valid and the files it names exist inside its directory.
#[derive(Debug, Clone, PartialEq)]
pub struct Plugin {
    pub manifest: Manifest,
    /// Canonical.
    pub dir: PathBuf,
    /// The manifest's `skills`, in order.
    pub skill_files: Vec<PathBuf>,
    pub presets: Vec<PresetFile>,
    /// The manifest's `sticker_packs`, in order: directories or `.zip` files.
    pub sticker_packs: Vec<PathBuf>,
    /// The `config_schema` of each `[[channels]]` kind that names one.
    pub channel_schemas: BTreeMap<String, Value>,
}

impl Plugin {
    pub fn id(&self) -> &str {
        &self.manifest.plugin.id
    }
}

/// A directory that looks like a plugin but cannot be loaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrokenPlugin {
    pub id: String,
    pub dir: PathBuf,
    pub error: String,
}

/// `relative` inside `dir`: only plain components, and no symlink that leads out.
pub fn confined(dir: &Path, relative: &str) -> Result<PathBuf, PluginError> {
    let rel = Path::new(relative);
    let plain = !relative.is_empty() && rel.components().all(|c| matches!(c, Component::Normal(_)));
    if !plain {
        return Err(PluginError::Invalid(format!(
            "`{relative}` is not a path inside the plugin"
        )));
    }
    let path = dir.join(rel);
    let real = path.canonicalize().map_err(|e| PluginError::io(&path, e))?;
    let root = dir.canonicalize().map_err(|e| PluginError::io(dir, e))?;
    if !real.starts_with(&root) {
        return Err(PluginError::Invalid(format!(
            "`{relative}` leads outside the plugin"
        )));
    }
    Ok(real)
}

pub fn load(dir: &Path) -> Result<Plugin, PluginError> {
    let path = dir.join(MANIFEST);
    let text = std::fs::read_to_string(&path).map_err(|e| PluginError::io(&path, e))?;
    let manifest = Manifest::parse(&text)?;
    let dir = dir.canonicalize().map_err(|e| PluginError::io(dir, e))?;
    let file = |rel: &String| {
        confined(&dir, rel).and_then(|p| {
            if p.is_file() {
                Ok(p)
            } else {
                Err(PluginError::Invalid(format!("`{rel}` is not a file")))
            }
        })
    };
    let skill_files = manifest
        .skills
        .iter()
        .map(file)
        .collect::<Result<Vec<_>, _>>()?;
    let mut presets: Vec<PresetFile> = Vec::new();
    for rel in &manifest.presets {
        let path = file(rel)?;
        let text = std::fs::read_to_string(&path).map_err(|e| PluginError::io(&path, e))?;
        let preset: PresetFile =
            toml::from_str(&text).map_err(|e| PluginError::Invalid(format!("{rel}: {e}")))?;
        if !valid_id(&preset.name) {
            return Err(PluginError::Invalid(format!(
                "{rel}: invalid preset name `{}` (lowercase letters, digits and -)",
                preset.name
            )));
        }
        if presets.iter().any(|p| p.name == preset.name) {
            return Err(PluginError::Invalid(format!(
                "preset `{}` is declared twice",
                preset.name
            )));
        }
        presets.push(preset);
    }
    for r in &manifest.ui_renderers {
        file(&r.entry)?;
    }
    for s in &manifest.chat_scenes {
        file(&s.entry)?;
    }
    let sticker_packs = manifest
        .sticker_packs
        .iter()
        .map(|rel| {
            let path = confined(&dir, rel)?;
            let zip = path.is_file() && path.extension().is_some_and(|e| e == "zip");
            if path.is_dir() || zip {
                Ok(path)
            } else {
                Err(PluginError::Invalid(format!(
                    "`{rel}` is neither a directory nor a .zip file"
                )))
            }
        })
        .collect::<Result<Vec<_>, PluginError>>()?;
    let mut channel_schemas = BTreeMap::new();
    for c in &manifest.channels {
        if let Some(rel) = &c.config_schema {
            let path = file(rel)?;
            let text = std::fs::read_to_string(&path).map_err(|e| PluginError::io(&path, e))?;
            let schema =
                channel_schema(&text).map_err(|e| PluginError::Invalid(format!("{rel}: {e}")))?;
            channel_schemas.insert(c.kind.clone(), schema);
        }
    }
    Ok(Plugin {
        manifest,
        dir,
        skill_files,
        presets,
        sticker_packs,
        channel_schemas,
    })
}

/// A channel's `config_schema`: a JSON Schema of an object, whose `properties` are schemas too.
fn channel_schema(text: &str) -> Result<Value, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("not JSON: {e}"))?;
    let Some(obj) = v.as_object() else {
        return Err("a JSON Schema is an object".into());
    };
    if obj.get("type").is_some_and(|t| t != "object") {
        return Err("the configuration is an object: `type` must be \"object\"".into());
    }
    match obj.get("properties") {
        None => {}
        Some(Value::Object(props)) => {
            if let Some((name, _)) = props.iter().find(|(_, p)| !p.is_object()) {
                return Err(format!("property `{name}` is not a schema"));
            }
        }
        Some(_) => return Err("`properties` must be an object".into()),
    }
    if obj.get("required").is_some_and(|r| !r.is_array()) {
        return Err("`required` must be a list".into());
    }
    Ok(v)
}

/// Every plugin below `root` (one directory each, named after the plugin) and in `links`.
pub fn scan(root: &Path, links: &[(String, PathBuf)]) -> (Vec<Plugin>, Vec<BrokenPlugin>) {
    let mut dirs: Vec<(String, PathBuf)> = std::fs::read_dir(root)
        .map(|entries| {
            entries
                .flatten()
                .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
                // Dot directories are installs in progress.
                .filter(|(name, path)| !name.starts_with('.') && path.join(MANIFEST).is_file())
                .collect()
        })
        .unwrap_or_default();
    dirs.sort();
    dirs.extend(links.iter().cloned());
    let (mut good, mut broken) = (Vec::<Plugin>::new(), Vec::new());
    for (id, dir) in dirs {
        let error = match load(&dir) {
            Ok(p) if p.id() != id => format!(
                "the manifest's id is `{}`, but the plugin is registered as `{id}`",
                p.id()
            ),
            Ok(p) if good.iter().any(|g| g.id() == p.id()) => {
                format!("another plugin is already called `{id}`")
            }
            Ok(p) => {
                good.push(p);
                continue;
            }
            Err(e) => e.to_string(),
        };
        tracing::warn!(plugin = %id, %error, "plugin skipped");
        broken.push(BrokenPlugin { id, dir, error });
    }
    good.sort_by(|a, b| a.id().cmp(b.id()));
    (good, broken)
}
