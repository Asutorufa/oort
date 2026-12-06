//! The built-in pack, compiled into the binary (`crates/server/stickers/oort-basic`, made by
//! `gen_oort_basic.py`). Only its rows (switches, edits, stars) go to the database.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use oort_storage::stickers::NewStickerPack;

use super::pack::{self, Entry};

pub const PACK_ID: &str = "oort-basic";

macro_rules! files {
    ($($name:literal),* $(,)?) => {
        &[$(($name, include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/stickers/oort-basic/", $name)) as &[u8])),*]
    };
}

const MANIFEST: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/stickers/oort-basic/pack.toml"
));

static FILES: &[(&str, &[u8])] = files![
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
];

pub struct Builtin {
    pub pack: NewStickerPack,
    /// Stored file name → bytes.
    pub files: BTreeMap<String, &'static [u8]>,
}

/// The parsed built-in pack (validated like any import; a broken one is a build bug).
pub fn get() -> &'static Builtin {
    static PACK: OnceLock<Builtin> = OnceLock::new();
    PACK.get_or_init(|| {
        let mut entries = vec![Entry {
            path: "pack.toml".into(),
            bytes: MANIFEST.as_bytes().to_vec(),
        }];
        entries.extend(FILES.iter().map(|(name, bytes)| Entry {
            path: (*name).to_string(),
            bytes: bytes.to_vec(),
        }));
        let mut pack = pack::build(entries, PACK_ID).expect("the built-in sticker pack is valid");
        assert_eq!(pack.id, PACK_ID);
        pack.builtin = true;
        let mut files = BTreeMap::new();
        for s in &mut pack.stickers {
            // The generator names every file `<id>.tgs`, which is also the stored name.
            let source = FILES
                .iter()
                .find(|(name, _)| *name == s.file)
                .map(|(_, b)| *b)
                .expect("built-in sticker files are named `<id>.<format>`");
            files.insert(s.file.clone(), source);
            s.bytes = None;
        }
        Builtin { pack, files }
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn builtin_pack_is_valid_and_tagged() {
        let b = super::get();
        assert_eq!(b.pack.stickers.len(), super::FILES.len());
        assert!(
            b.pack
                .stickers
                .iter()
                .all(|s| s.tagged && !s.emoji.is_empty() && s.format == "tgs")
        );
        assert!(
            b.pack
                .stickers
                .iter()
                .all(|s| b.files.contains_key(&s.file))
        );
    }
}
