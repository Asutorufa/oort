//! `manifest.json` of an avatar pack, and packs made from a `.zip`.

use std::collections::BTreeMap;

use oort_stickers::pack::{Entry, unzip_within};
use serde::{Deserialize, Serialize};

use super::media::{self, Media};

pub const MANIFEST: &str = "manifest.json";
/// Largest file of a pack.
pub const MAX_FILE_BYTES: usize = 4 * 1024 * 1024;
/// Largest sum of a pack's files.
pub const MAX_PACK_BYTES: u64 = 16 * 1024 * 1024;
const VERSION: u32 = 1;
const MAX_ENTRIES: usize = 64;

/// What a pack has a file for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    /// The still picture: small avatars, reduced motion, sharing.
    Anchor,
    Idle,
    Thinking,
    Working,
    Done,
}

impl Slot {
    pub const ALL: [Self; 5] = [
        Self::Anchor,
        Self::Idle,
        Self::Thinking,
        Self::Working,
        Self::Done,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Anchor => "anchor",
            Self::Idle => "idle",
            Self::Thinking => "thinking",
            Self::Working => "working",
            Self::Done => "done",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|slot| slot.as_str() == s)
    }

    pub fn file(self, media: &Media) -> String {
        format!("{}.{}", self.as_str(), media.ext)
    }
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    /// A file next to the manifest.
    pub media: String,
    /// Always that of the bytes: what an imported manifest says does not count.
    #[serde(default)]
    pub mime: String,
    #[serde(default = "yes", rename = "loop")]
    pub repeat: bool,
    #[serde(default)]
    pub duration_ms: Option<u64>,
    /// Shown instead when `media` does not play.
    #[serde(default)]
    pub fallback: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub version: u32,
    pub anchor: String,
    /// `transparent`, `solid` or a hex color.
    #[serde(default = "transparent")]
    pub background: String,
    /// `light` or `dark`: the surfaces it was made for.
    #[serde(default)]
    pub theme_hint: Option<String>,
    /// By [`Slot`] name. Others are of a later version and not used.
    #[serde(default)]
    pub states: BTreeMap<String, State>,
    /// It is the one in the binary, which cannot be cleared. Never read from a file.
    #[serde(
        default,
        skip_deserializing,
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub builtin: bool,
}

fn transparent() -> String {
    "transparent".into()
}

/// A file name that stays in its directory.
fn flat(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('.')
        && !name.contains(['/', '\\', ':'])
        && !name.contains(char::is_control)
}

impl Manifest {
    pub fn new(anchor: String) -> Self {
        Self {
            version: VERSION,
            anchor,
            background: transparent(),
            theme_hint: None,
            states: BTreeMap::new(),
            builtin: false,
        }
    }

    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        let m: Self = serde_json::from_slice(bytes).map_err(|e| format!("{MANIFEST}: {e}"))?;
        m.check().map_err(|e| format!("{MANIFEST}: {e}"))?;
        Ok(m)
    }

    pub fn check(&self) -> Result<(), String> {
        if self.version != VERSION {
            return Err(format!("version {} is not supported", self.version));
        }
        if let Some(bad) = self.files().find(|f| !flat(f)) {
            return Err(format!("`{bad}` is not a plain file name"));
        }
        let hex = self
            .background
            .strip_prefix('#')
            .is_some_and(|h| matches!(h.len(), 3 | 6) && h.bytes().all(|b| b.is_ascii_hexdigit()));
        if !hex && !matches!(self.background.as_str(), "transparent" | "solid") {
            return Err("`background` must be `transparent`, `solid` or a hex color".into());
        }
        if !matches!(self.theme_hint.as_deref(), None | Some("light" | "dark")) {
            return Err("`theme_hint` must be `light`, `dark` or null".into());
        }
        Ok(())
    }

    /// The files of the slots there are.
    pub fn files(&self) -> impl Iterator<Item = &str> {
        Slot::ALL.into_iter().filter_map(|s| self.file(s))
    }

    pub fn file(&self, slot: Slot) -> Option<&str> {
        match slot {
            Slot::Anchor => Some(&self.anchor),
            state => self.states.get(state.as_str()).map(|s| s.media.as_str()),
        }
    }

    /// Puts a checked file into a slot; what else a state said (whether it loops) is kept.
    pub fn set(&mut self, slot: Slot, media: &Media) {
        let file = slot.file(media);
        if slot == Slot::Anchor {
            for s in self.states.values_mut() {
                s.fallback = Some(file.clone());
            }
            self.anchor = file;
            return;
        }
        let repeat = self.states.get(slot.as_str()).is_none_or(|s| s.repeat);
        let state = State {
            media: file,
            mime: media.mime.into(),
            repeat,
            duration_ms: media.duration_ms,
            fallback: Some(self.anchor.clone()),
        };
        self.states.insert(slot.as_str().into(), state);
    }

    pub fn to_json(&self) -> Vec<u8> {
        serde_json::to_vec_pretty(self).unwrap_or_default()
    }
}

/// A checked pack: its manifest and files.
#[derive(Debug)]
pub struct Pack {
    pub manifest: Manifest,
    pub files: Vec<(String, Vec<u8>)>,
}

/// Reads a `.zip` with a `manifest.json`, or with files named after their slots. They may be in a
/// folder. Files are named anew, after what they are.
pub fn from_zip(bytes: &[u8]) -> Result<Pack, String> {
    let entries = unzip_within(bytes, MAX_ENTRIES, MAX_PACK_BYTES, |_| MAX_FILE_BYTES)?;
    let split = |e: &Entry| match e.path.rsplit_once('/') {
        Some((dir, name)) => (dir.to_string(), name.to_string()),
        None => (String::new(), e.path.clone()),
    };
    let mut manifests = entries.iter().filter(|e| split(e).1 == MANIFEST);
    let given = match (manifests.next(), manifests.next()) {
        (Some(_), Some(_)) => return Err(format!("the zip has more than one {MANIFEST}")),
        (Some(e), None) => Some((split(e).0, Manifest::parse(&e.bytes)?)),
        (None, _) => None,
    };
    let find = |slot: Slot| -> Result<Option<&Entry>, String> {
        if let Some((dir, m)) = &given {
            let Some(name) = m.file(slot) else {
                return Ok(None);
            };
            let wanted = (dir.clone(), name.to_string());
            let found = entries.iter().find(|e| split(e) == wanted);
            return found
                .map(Some)
                .ok_or_else(|| format!("{MANIFEST} names `{name}`, which is not in the zip"));
        }
        let mut found = entries.iter().filter(|e| {
            let name = split(e).1.to_ascii_lowercase();
            name.rsplit_once('.')
                .is_some_and(|(s, _)| s == slot.as_str())
        });
        match (found.next(), found.next()) {
            (_, Some(_)) => Err(format!("the zip has more than one `{}`", slot.as_str())),
            (one, None) => Ok(one),
        }
    };
    let mut manifest = Manifest::new(String::new());
    if let Some((_, m)) = &given {
        manifest.background = m.background.clone();
        manifest.theme_hint = m.theme_hint.clone();
    }
    let mut files = Vec::new();
    for slot in Slot::ALL {
        let Some(entry) = find(slot)? else {
            if slot == Slot::Anchor {
                return Err("the zip has no `anchor` picture".into());
            }
            continue;
        };
        let media = media::check(&entry.bytes, slot == Slot::Anchor)
            .map_err(|e| format!("{}: {e}", entry.path))?;
        manifest.set(slot, &media);
        if let Some(said) = given
            .as_ref()
            .and_then(|(_, m)| m.states.get(slot.as_str()))
            && let Some(state) = manifest.states.get_mut(slot.as_str())
        {
            state.repeat = said.repeat;
            state.duration_ms = state.duration_ms.or(said.duration_ms);
        }
        files.push((slot.file(&media), entry.bytes.clone()));
    }
    Ok(Pack { manifest, files })
}
