//! Animated avatar packs of bots (#328).

use std::sync::Arc;

use oort_storage::SqliteSessionStore;
use serde_json::json;

use crate::common::{self, Server, temp_dir};

/// Animated avatar packs (#328): files in and out, and what the bot points at.
#[tokio::test]
async fn avatar_packs() {
    use base64::Engine;
    let dir = temp_dir("avatar-packs");
    let bots = dir.join("bots");
    let store = SqliteSessionStore::in_memory().await.unwrap();
    let store = Arc::new(store.with_bots_dir(&bots));
    let s = Server::start(store, &dir, vec![]).await;
    let http = reqwest::Client::new();
    let png = base64::engine::general_purpose::STANDARD
        .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==")
        .unwrap();
    let send = |method: reqwest::Method, path: String, body: Vec<u8>| {
        let req = http.request(method, format!("{}{path}", s.base)).body(body);
        async move {
            let res = req.send().await.unwrap();
            let status = res.status().as_u16();
            (status, res.json::<serde_json::Value>().await.unwrap())
        }
    };
    let put = |path: String, body: &[u8]| send(reqwest::Method::PUT, path, body.to_vec());

    let new = |name: &str, is_bot: bool| json!({ "name": name, "provider_id": "mock", "is_bot": is_bot, "avatar_kind": "emoji", "avatar_ref": "🌿" });
    let bot = s.ok("POST", "/presets", Some(new("mia", true))).await;
    let id = bot["id"].as_str().unwrap().to_string();
    let plain = s.ok("POST", "/presets", Some(new("plain", false))).await;
    let plain = plain["id"].as_str().unwrap();
    let base = format!("/bots/{id}/avatar");
    let files = bots.join(&id).join("avatar");

    // Only bots, only known slots, the anchor first, and nothing a browser could run.
    assert_eq!(
        put(format!("/bots/{plain}/avatar/anchor"), &png).await.0,
        400
    );
    assert_eq!(put("/bots/nobody/avatar/anchor".into(), &png).await.0, 404);
    assert_eq!(put(format!("{base}/face"), &png).await.0, 400);
    assert_eq!(put(format!("{base}/idle"), &png).await.0, 400);
    assert_eq!(put(format!("{base}/anchor"), b"<svg/>").await.0, 400);
    let big = [png.clone(), vec![0; 4 * 1024 * 1024]].concat();
    assert_eq!(put(format!("{base}/anchor"), &big).await.0, 400);
    assert!(!files.exists());
    assert_eq!(
        s.send("GET", &format!("{base}/manifest"), None)
            .await
            .status(),
        404
    );

    let (_, first) = put(format!("{base}/anchor"), &png).await;
    let (code, now) = put(format!("{base}/idle"), &png).await;
    assert_eq!(code, 200, "{now}");
    let version = now["avatar_pack_version"].as_str().unwrap();
    assert_ne!(first["avatar_pack_version"], version);
    assert_eq!(now["avatar_kind"], "image");
    let anchor = format!("/api{base}/anchor?v={version}");
    assert_eq!(now["avatar_ref"], anchor.as_str());
    let manifest = s.get(&format!("{base}/manifest")).await;
    assert_eq!(manifest["states"]["idle"]["mime"], "image/png");

    // Served whole, in ranges, and not again when it is known.
    let get = |path: &str, h: &'static str, v: String| {
        http.get(format!("{}{path}", s.origin)).header(h, v).send()
    };
    let res = get(&anchor, "accept", "*/*".into()).await.unwrap();
    let head = |r: &reqwest::Response, n: &str| r.headers()[n].to_str().unwrap().to_string();
    assert_eq!(head(&res, "content-type"), "image/png");
    assert!(head(&res, "cache-control").contains("immutable"));
    let etag = head(&res, "etag");
    assert_eq!(res.bytes().await.unwrap(), png);
    let idle = format!("/api{base}/idle.png");
    let res = get(&idle, "range", "bytes=0-1".into()).await.unwrap();
    assert_eq!(res.status(), 206);
    assert_eq!(
        head(&res, "content-range"),
        format!("bytes 0-1/{}", png.len())
    );
    assert_eq!(&res.bytes().await.unwrap()[..], &png[..2]);
    let res = get(&idle, "range", "bytes=9999-".into()).await.unwrap();
    assert_eq!(res.status(), 416);
    let res = get(&idle, "if-none-match", etag).await.unwrap();
    assert_eq!(res.status(), 304);
    for missing in ["done.png", "manifest.json", "..%2Fmanifest.json"] {
        let res = s.send("GET", &format!("{base}/{missing}"), None).await;
        assert_eq!(res.status(), 404, "{missing}");
    }

    // A chat shows it, and a form with an older address does not bring that back.
    let sid = s.create(json!({ "preset_id": id })).await;
    let chat = s.get(&format!("/sessions/{sid}")).await;
    assert_eq!(chat["bot"]["avatar_pack_version"], version);
    let path = format!("/presets/{id}");
    let old = json!({ "bio": "hi", "avatar_kind": "image", "avatar_ref": first["avatar_ref"] });
    let saved = s.ok("PUT", &path, Some(old)).await;
    assert_eq!(saved["avatar_ref"], anchor.as_str());

    let look_at = format!(r#"@view_image {{"bot_id": "{id}"}}"#);
    let viewer = s
        .create(json!({
            "provider_id": "mock",
            "builtin_groups": ["utilities"],
            "approval_policy": "auto_all",
            "widgets": false,
            "message": look_at,
        }))
        .await;
    let d = s
        .wait_for(&viewer, |d| {
            common::status(d) == "idle" && !common::results(d).is_empty()
        })
        .await;
    let res = &common::results(&d)[0];
    assert_eq!(res["images"].as_array().map(|a| a.len()), Some(1), "{res}");

    // An export has the picture in itself, and points at no pack.
    let bundle = s.get("/config/export").await;
    let presets = bundle["presets"].as_array().unwrap();
    let mia = presets.iter().find(|p| p["id"] == id.as_str()).unwrap();
    assert!(
        mia["avatar_ref"]
            .as_str()
            .unwrap()
            .starts_with("data:image/")
    );
    assert!(mia["avatar_pack_version"].is_null());

    // Another avatar leaves the files; the pack can be used again.
    let emoji = json!({ "avatar_kind": "emoji", "avatar_ref": "🌿" });
    let saved = s.ok("PUT", &path, Some(emoji)).await;
    assert!(saved["avatar_pack_version"].is_null());
    let look = format!("{base}/manifest");
    let saved = s
        .ok("PATCH", &look, Some(json!({ "background": "solid" })))
        .await;
    assert_eq!(saved["avatar_kind"], "emoji");
    for bad in [
        json!({ "background": "url(x)" }),
        json!({ "active": false }),
    ] {
        assert_eq!(s.send("PATCH", &look, Some(bad)).await.status(), 400);
    }
    let saved = s.ok("PATCH", &look, Some(json!({ "active": true }))).await;
    assert_eq!(saved["avatar_kind"], "image");
    assert_eq!(s.get(&look).await["background"], "solid");

    // A clip can go, the anchor only with the pack.
    let del = |path: String| send(reqwest::Method::DELETE, path, vec![]);
    assert_eq!(del(format!("{base}/anchor")).await.0, 400);
    assert_eq!(del(format!("{base}/idle")).await.0, 200);
    assert!(!files.join("idle.png").exists());
    assert_eq!(del(format!("{base}/idle")).await.0, 404);
    let (_, cleared) = del(base.clone()).await;
    assert!(cleared["avatar_kind"].is_null() && cleared["avatar_pack_version"].is_null());
    assert!(!files.exists());

    // A zip replaces it all; deleting the bot takes its files along.
    let zip = oort_stickers::pack::export_zip(
        "",
        &[
            ("anchor.png".into(), png.clone()),
            ("done.png".into(), png.clone()),
        ],
    )
    .unwrap();
    put(format!("{base}/anchor"), &png).await;
    put(format!("{base}/idle"), &png).await;
    let (code, now) = send(reqwest::Method::POST, format!("{base}/import"), zip).await;
    assert_eq!(code, 200, "{now}");
    let states = s.get(&look).await["states"].clone();
    assert_eq!(
        states.as_object().unwrap().keys().collect::<Vec<_>>(),
        ["done"]
    );
    assert!(!files.join("idle.png").exists());
    assert_eq!(s.send("DELETE", &path, None).await.status(), 204);
    assert!(!bots.join(&id).exists());
    std::fs::remove_dir_all(dir).ok();
}

/// The built-in bot has a pack in the binary: a change makes a copy, clearing brings it back.
#[tokio::test]
async fn the_builtin_bot_has_a_pack() {
    let dir = temp_dir("builtin-avatar");
    let bots = dir.join("bots");
    let store = SqliteSessionStore::in_memory().await.unwrap();
    let store = Arc::new(store.with_bots_dir(&bots));
    let s = Server::start(store, &dir, vec![]).await;
    let (base, look) = ("/bots/oort/avatar", "/bots/oort/avatar/manifest");
    let version = async || s.get("/presets/oort").await["avatar_pack_version"].clone();

    assert_eq!(version().await, "builtin1");
    let m = s.get(look).await;
    assert_eq!(
        (&m["builtin"], &m["anchor"]),
        (&json!(true), &json!("anchor.webp"))
    );
    assert_eq!(m["states"].as_object().unwrap().len(), 4);
    for file in ["anchor", "idle.webp", "done.webp"] {
        let res = s.send("GET", &format!("{base}/{file}"), None).await;
        assert_eq!(res.headers()["content-type"], "image/webp", "{file}");
    }
    assert_eq!(s.send("DELETE", base, None).await.status(), 400);

    // Another avatar and back: still the one in the binary.
    let emoji = json!({ "avatar_kind": "emoji", "avatar_ref": "🌿" });
    s.ok("PUT", "/presets/oort", Some(emoji)).await;
    assert!(version().await.is_null());
    s.ok("PATCH", look, Some(json!({ "active": true }))).await;
    assert_eq!(version().await, "builtin1");
    assert!(!bots.join("oort").exists());

    // It survives a backup, in which it is not a file.
    let bundle = s.get("/config/export").await;
    let sent = bundle["presets"].as_array().unwrap().iter();
    let oort = sent.into_iter().find(|p| p["id"] == "oort").unwrap();
    assert!(
        oort["avatar_ref"]
            .as_str()
            .unwrap()
            .starts_with("/api/bots/oort/")
    );
    s.ok("POST", "/config/import?strategy=overwrite", Some(bundle))
        .await;
    assert_eq!(version().await, "builtin1");

    // Metadata edits write only manifest.json (never copying binary clips onto disk), and
    // reverting to the built-in defaults restores the pure built-in state.
    s.ok("PATCH", look, Some(json!({ "background": "solid" })))
        .await;
    assert_ne!(version().await, "builtin1");
    assert!(!bots.join("oort/avatar/idle.webp").exists());
    assert_eq!(
        s.send("GET", &format!("{base}/idle.webp"), None)
            .await
            .status(),
        200
    );
    s.ok("PATCH", look, Some(json!({ "background": "transparent" })))
        .await;
    assert_eq!(version().await, "builtin1");
    assert_eq!(s.get(look).await["builtin"], true);

    // Removing a slot stores only the updated manifest; unmodified clips stay in the binary.
    s.ok("DELETE", &format!("{base}/done"), None).await;
    assert_ne!(version().await, "builtin1");
    let m = s.get(look).await;
    assert!(m["builtin"].is_null() && m["states"]["done"].is_null());
    assert!(!bots.join("oort/avatar/idle.webp").exists());
    assert_eq!(
        s.send("GET", &format!("{base}/idle.webp"), None)
            .await
            .status(),
        200
    );
    assert_eq!(
        s.send("GET", &format!("{base}/done.webp"), None)
            .await
            .status(),
        404
    );
    s.ok("DELETE", base, None).await;
    assert_eq!(version().await, "builtin1");
    assert_eq!(s.get(look).await["builtin"], true);
    std::fs::remove_dir_all(dir).ok();
}
