//! The pack of the built-in Oort bot: the only one in the binary. Those of users never are.
//!
//! It holds as long as the bot has no pack of its own on disk. The first change of it makes one,
//! a copy, and clearing that brings the built-in one back.

use std::sync::LazyLock;

use super::manifest::Pack;
use super::{Manifest, Slot, media};

/// Id of the built-in bot (migration 0081).
pub(crate) const OORT_BOT: &str = "oort";

/// The revision of the files below, which browsers keep for good: new files need a new one, and a
/// migration like 0086 that gives it to the bot.
pub const VERSION: &str = "builtin1";

macro_rules! file {
    ($name:literal) => {
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/oort-avatar/",
            $name
        ))
    };
}

/// Made by `assets/oort-avatar/gen_oort_avatar.py`.
const FILES: [(Slot, &[u8]); 5] = [
    (Slot::Anchor, file!("anchor.webp")),
    (Slot::Idle, file!("idle.webp")),
    (Slot::Thinking, file!("thinking.webp")),
    (Slot::Working, file!("working.webp")),
    (Slot::Done, file!("done.webp")),
];

static PACK: LazyLock<Pack> = LazyLock::new(|| {
    let mut manifest = Manifest::new(String::new());
    let mut files = Vec::new();
    for (slot, bytes) in FILES {
        let media = media::check(bytes, slot == Slot::Anchor).expect("a built-in file is valid");
        manifest.set(slot, &media);
        files.push((slot.file(&media), bytes.to_vec()));
    }
    manifest.builtin = true;
    Pack { manifest, files }
});

pub fn pack(id: &str) -> Option<&'static Pack> {
    (id == OORT_BOT).then(|| &*PACK)
}

#[cfg(test)]
mod tests {
    use sha2::{Digest, Sha256};

    #[test]
    fn the_files_are_those_of_the_version() {
        let pack = super::pack(super::OORT_BOT).unwrap();
        assert_eq!(pack.manifest.states.len(), 4);
        assert!(super::pack("mia").is_none());
        let mut hash = Sha256::new();
        for (_, bytes) in &pack.files {
            hash.update(bytes);
        }
        let hex: String = hash.finalize()[..8]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        // Changed files: a new `VERSION`, a migration, and their hash here.
        assert_eq!(
            (super::VERSION, hex.as_str()),
            ("builtin1", "98ecaf6669e0db8b")
        );
    }
}
