use image::ImageFormat;
use oort_agent::BotProfile;
use oort_stickers::pack::export_zip;

use super::manifest::{Manifest, from_zip};
use super::media::tests::{mp4, picture};
use super::{Slot, anchor_bot, settle, uses_pack};

fn zip(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let files: Vec<_> = files
        .iter()
        .map(|(n, b)| (n.to_string(), b.clone()))
        .collect();
    export_zip("", &files).unwrap()
}

#[test]
fn another_avatar_stops_using_the_pack() {
    let bot = |kind: &str, r: &str| BotProfile {
        avatar_kind: Some(kind.into()),
        avatar_ref: Some(r.into()),
        avatar_pack_version: Some("new".into()),
        ..Default::default()
    };
    // A form saved with an older address does not bring it back.
    let mut stale = bot("image", "/api/bots/mia/avatar/anchor?v=old");
    settle("mia", &mut stale);
    assert_eq!(
        stale.avatar_ref.as_deref(),
        Some("/api/bots/mia/avatar/anchor?v=new")
    );
    assert_eq!(stale.avatar_pack_version.as_deref(), Some("new"));
    for (kind, r) in [
        ("emoji", "🌿"),
        ("image", "https://example.com/a.png"),
        ("image", "/api/bots/other/avatar/anchor?v=new"),
    ] {
        let mut b = bot(kind, r);
        settle("mia", &mut b);
        assert_eq!(b.avatar_pack_version, None, "{r}");
        assert_eq!(b.avatar_ref.as_deref(), Some(r));
        assert!(!uses_pack("mia", &b));
    }
    assert_eq!(anchor_bot("/api/bots/mia/avatar/anchor"), Some("mia"));
    assert_eq!(anchor_bot("/api/bots/../x/avatar/anchor"), None);
    assert_eq!(anchor_bot("/api/bots/mia/avatar/idle.webp"), None);
}

#[test]
fn packs_from_a_zip() {
    let png = || picture(ImageFormat::Png);
    // Without a manifest: by name, in a folder, whatever the extension says.
    let pack = from_zip(&zip(&[
        ("mia/Anchor.PNG", png()),
        ("mia/idle.webm", mp4(b"vide", 2)),
        ("mia/readme.txt", b"hello".to_vec()),
    ]))
    .unwrap();
    assert_eq!(pack.manifest.anchor, "anchor.png");
    let idle = &pack.manifest.states["idle"];
    assert_eq!(
        (idle.media.as_str(), idle.duration_ms),
        ("idle.mp4", Some(2000))
    );
    assert_eq!(pack.files.len(), 2);

    // With one: its names, look and loops; the type is that of the file.
    let manifest = br##"{"version": 1, "anchor": "face.png", "background": "#fff",
        "states": {"done": {"media": "yay.gif", "mime": "text/html", "loop": false, "duration_ms": 900},
                   "sleeping": {"media": "zzz.gif"}}}"##;
    let files = [
        ("manifest.json", manifest.to_vec()),
        ("face.png", png()),
        ("yay.gif", picture(ImageFormat::Gif)),
    ];
    let pack = from_zip(&zip(&files)).unwrap();
    let done = &pack.manifest.states["done"];
    assert_eq!(pack.manifest.background, "#fff");
    assert_eq!(
        (done.media.as_str(), done.mime.as_str()),
        ("done.gif", "image/gif")
    );
    assert_eq!((done.repeat, done.duration_ms), (false, Some(900)));
    assert_eq!(done.fallback.as_deref(), Some("anchor.png"));
    assert!(!pack.manifest.states.contains_key("sleeping"));
    let read = Manifest::parse(&pack.manifest.to_json()).unwrap();
    assert_eq!(read, pack.manifest);

    for (bad, why) in [
        (zip(&[("idle.png", png())]), "no `anchor`"),
        (zip(&[("anchor.gif", picture(ImageFormat::Gif))]), "still"),
        (
            zip(&[("anchor.png", png()), ("a/anchor.jpg", png())]),
            "more than one",
        ),
        (zip(&[("anchor.png", b"<svg/>".to_vec())]), "not a PNG"),
        (zip(&files[..2]), "not in the zip"),
        (b"nope".to_vec(), "not a valid zip"),
    ] {
        let e = from_zip(&bad).unwrap_err();
        assert!(e.contains(why), "{e}");
    }
}

#[test]
fn manifests_name_plain_files_only() {
    let with = |anchor: &str| {
        let mut m = Manifest::new(anchor.into());
        m.version = 1;
        Manifest::parse(&m.to_json())
    };
    assert!(with("anchor.png").is_ok());
    for bad in [
        "", "../a.png", "a/b.png", "a\\b.png", "C:a.png", ".hidden", "a\0.png",
    ] {
        assert!(with(bad).is_err(), "{bad:?}");
    }
    assert!(Manifest::parse(br#"{"version": 2, "anchor": "a.png"}"#).is_err());
    assert!(Slot::parse("manifest").is_none());
}
