//! Built-in sticker packs compiled into the binary:
//! - `oort-basic` (`crates/stickers/packs/oort-basic`, made by `gen_oort_basic.py`)
//! - `oort-mascot` (`crates/stickers/packs/oort-mascot`, sliced by `slice_mascot_sheet.py`)
//!
//! Only their metadata rows (switches, edits, stars) go to the database.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use oort_storage::stickers::NewStickerPack;

use super::pack::{self, Entry};

pub const PACK_ID: &str = "oort-basic";
pub const MASCOT_PACK_ID: &str = "oort-mascot";

macro_rules! pack_files {
    ($dir:literal, $($name:literal),* $(,)?) => {
        &[$(($name, include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/packs/", $dir, "/", $name)) as &[u8])),*]
    };
}

const BASIC_MANIFEST: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/packs/oort-basic/pack.toml"
));

static BASIC_FILES: &[(&str, &[u8])] = pack_files!(
    "oort-basic",
    "wave.tgs",
    "happy.tgs",
    "laugh.tgs",
    "side_eye.tgs",
    "thinking.tgs",
    "done.tgs",
    "sorry.tgs",
    "celebrate.tgs",
    "love.tgs",
    "cry.tgs",
    "surprised.tgs",
    "angry.tgs",
    "sleepy.tgs",
    "coffee.tgs",
    "oops.tgs",
    "fire.tgs",
    "heart.tgs",
    "eyes.tgs",
    "huh.tgs",
    "rocket.tgs",
);

const MASCOT_MANIFEST: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/packs/oort-mascot/pack.toml"
));

/// To add more expressions later: slice a new sheet with `slice_mascot_sheet.py`,
/// append `[[stickers]]` entries to `packs/oort-mascot/pack.toml`, and add the filenames here.
static MASCOT_FILES: &[(&str, &[u8])] = pack_files!(
    "oort-mascot",
    "idle.webp",
    "happy.webp",
    "surprised.webp",
    "thinking.webp",
    "curious.webp",
    "sleepy.webp",
);

pub struct Builtin {
    pub pack: NewStickerPack,
    /// Stored file name → bytes.
    pub files: BTreeMap<String, &'static [u8]>,
}

fn build(pack_id: &str, manifest: &str, source_files: &[(&str, &'static [u8])]) -> Builtin {
    let mut entries = vec![Entry {
        path: "pack.toml".into(),
        bytes: manifest.as_bytes().to_vec(),
    }];
    entries.extend(source_files.iter().map(|(name, bytes)| Entry {
        path: (*name).to_string(),
        bytes: bytes.to_vec(),
    }));
    let mut pack = pack::build(entries, pack_id).expect("built-in sticker pack is valid");
    assert_eq!(pack.id, pack_id);
    pack.builtin = true;
    let mut files = BTreeMap::new();
    for s in &mut pack.stickers {
        let source = source_files
            .iter()
            .find(|(name, _)| *name == s.file)
            .map(|(_, b)| *b)
            .expect("built-in sticker files are named `<id>.<format>`");
        files.insert(s.file.clone(), source);
        s.bytes = None;
    }
    Builtin { pack, files }
}

/// All built-in packs (validated like any import; a broken one is a build bug).
pub fn all() -> &'static [Builtin] {
    static PACKS: OnceLock<Vec<Builtin>> = OnceLock::new();
    PACKS.get_or_init(|| {
        vec![
            build(PACK_ID, BASIC_MANIFEST, BASIC_FILES),
            build(MASCOT_PACK_ID, MASCOT_MANIFEST, MASCOT_FILES),
        ]
    })
}

/// Look up a built-in pack by id.
pub fn by_pack(id: &str) -> Option<&'static Builtin> {
    all().iter().find(|b| b.pack.id == id)
}

/// The primary built-in pack (`oort-basic`).
pub fn get() -> &'static Builtin {
    &all()[0]
}

#[cfg(test)]
mod tests {
    #[test]
    fn builtin_packs_are_valid_and_tagged() {
        let all = super::all();
        assert_eq!(all.len(), 2);

        let basic = super::get();
        assert_eq!(basic.pack.id, super::PACK_ID);
        assert_eq!(basic.pack.stickers.len(), super::BASIC_FILES.len());
        assert!(
            basic
                .pack
                .stickers
                .iter()
                .all(|s| s.tagged && !s.emoji.is_empty() && s.format == "tgs")
        );
        assert!(
            basic
                .pack
                .stickers
                .iter()
                .all(|s| basic.files.contains_key(&s.file))
        );

        let mascot = super::by_pack(super::MASCOT_PACK_ID).expect("oort-mascot pack exists");
        assert_eq!(mascot.pack.stickers.len(), super::MASCOT_FILES.len());
        assert!(
            mascot
                .pack
                .stickers
                .iter()
                .all(|s| s.tagged && !s.emoji.is_empty() && s.format == "webp")
        );
        assert!(
            mascot
                .pack
                .stickers
                .iter()
                .all(|s| mascot.files.contains_key(&s.file))
        );
    }
}
