//! Named Bots (#256): persona fields round-trip on `/api/presets`, and a bot's allowlists cap
//! every session made from it, whatever the request asks for.

mod common;

use std::sync::Arc;

use common::{Server, temp_dir, tool_names};
use oort_storage::SqliteSessionStore;
use serde_json::json;

#[tokio::test]
async fn bot_presets_freeze_persona_and_cap_tools() {
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let ws = temp_dir("bots");
    let s = Server::start(store, &ws, vec![]).await;

    let bot = s
        .ok(
            "POST",
            "/presets",
            Some(json!({
                "name": "mia",
                "provider_id": "mock",
                "system_prompt": "Be brief.",
                "builtin_groups": ["memory", "utilities"],
                "is_bot": true,
                "display_name": "Mia · Life Steward",
                "avatar_kind": "emoji",
                "avatar_ref": "🌿",
                "bio": "keeps your days calm",
                "memory_scope": "bot_only",
                "allowed_tools": ["memory"],
                "sort_order": 1,
            })),
        )
        .await;
    let id = bot["id"].as_str().unwrap().to_string();
    assert_eq!(bot["is_bot"], true);
    assert_eq!(bot["display_name"], "Mia · Life Steward");
    assert_eq!(bot["memory_scope"], "bot_only");
    assert_eq!(bot["allowed_tools"], json!(["memory"]));
    assert!(bot["allowed_mcp_servers"].is_null());

    // A bad avatar kind or tool group is refused; `null` lifts a cap; absent fields stay.
    let bad = s
        .send(
            "PUT",
            &format!("/presets/{id}"),
            Some(json!({ "avatar_kind": "gif" })),
        )
        .await;
    assert_eq!(bad.status(), 400);
    let bad = s
        .send(
            "PUT",
            &format!("/presets/{id}"),
            Some(json!({ "allowed_tools": ["nope"] })),
        )
        .await;
    assert_eq!(bad.status(), 400);
    // Image avatars (#256): raster data URLs and web URLs only, and never too large.
    for (avatar_ref, ok) in [
        ("data:image/webp;base64,UklGRg==", true),
        ("https://example.com/mia.png", true),
        ("data:image/svg+xml;base64,PHN2Zz4=", false),
        ("javascript:alert(1)", false),
    ] {
        let res = s
            .send(
                "PUT",
                &format!("/presets/{id}"),
                Some(json!({ "avatar_kind": "image", "avatar_ref": avatar_ref })),
            )
            .await;
        assert_eq!(res.status().is_success(), ok, "{avatar_ref}");
    }
    let huge = format!("data:image/png;base64,{}", "A".repeat(200 * 1024));
    let bad = s
        .send(
            "PUT",
            &format!("/presets/{id}"),
            Some(json!({ "avatar_kind": "image", "avatar_ref": huge })),
        )
        .await;
    assert_eq!(bad.status(), 400);
    let kept = s
        .ok(
            "PUT",
            &format!("/presets/{id}"),
            Some(json!({ "bio": "calm days", "avatar_kind": "emoji", "avatar_ref": "🌿", "accent": "terracotta", "chat_scene": "plugin:oort-rainy-day/rain" })),
        )
        .await;
    assert_eq!(kept["allowed_tools"], json!(["memory"]));
    assert_eq!(kept["display_name"], "Mia · Life Steward");
    // Only a look there can be; one of a plugin that is off is kept.
    for bad in [
        json!({ "accent": "violet" }),
        json!({ "chat_scene": "plugin:../x" }),
    ] {
        let res = s.send("PUT", &format!("/presets/{id}"), Some(bad)).await;
        assert_eq!(res.status(), 400);
    }

    // The request asks for more than the bot allows: the session gets the bot's cap.
    let sid = s
        .create(json!({ "preset_id": id, "builtin_groups": ["memory", "utilities", "session_control"] }))
        .await;
    let d = s.get(&format!("/sessions/{sid}")).await;
    // The session keeps the bot's face and name, in its detail and in the list.
    let face = json!({ "id": id, "name": "mia", "display_name": "Mia · Life Steward", "avatar_kind": "emoji", "avatar_ref": "🌿", "accent": "terracotta", "chat_scene": "plugin:oort-rainy-day/rain" });
    assert_eq!(d["bot"], face);
    let listed = s.get("/sessions").await;
    let row = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == sid.as_str())
        .unwrap();
    assert_eq!(row["bot"], face);
    // A new look reaches a running chat; `null` is that of the app again.
    s.ok(
        "PUT",
        &format!("/presets/{id}"),
        Some(json!({ "accent": null, "chat_scene": "winter-snow" })),
    )
    .await;
    let bot = s.get(&format!("/sessions/{sid}")).await["bot"].clone();
    assert!(bot.get("accent").is_none(), "{bot}");
    assert_eq!(bot["chat_scene"], "winter-snow");
    let tools = tool_names(&d);
    assert!(tools.iter().any(|t| t == "memory_save"), "{tools:?}");
    assert!(!tools.iter().any(|t| t == "create_session"), "{tools:?}");
    assert!(!tools.iter().any(|t| t == "web_fetch"), "{tools:?}");
    let sp = d["system_prompt"].as_str().unwrap();
    assert!(
        sp.starts_with("You are Mia · Life Steward, calm days.\n\nBe brief."),
        "{sp}"
    );

    // A bot that may not touch files cannot open a folder.
    let res = s
        .send(
            "POST",
            "/sessions",
            Some(json!({ "preset_id": id, "builtin_groups": ["workspace"], "workspace_root": ws })),
        )
        .await;
    assert!(res.status().is_success());
    let wid = res.json::<serde_json::Value>().await.unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let d = s.get(&format!("/sessions/{wid}")).await;
    let tools = tool_names(&d);
    assert!(!tools.iter().any(|t| t == "run_command"), "{tools:?}");

    // Lifting the cap gives the request its groups back.
    s.ok(
        "PUT",
        &format!("/presets/{id}"),
        Some(json!({ "allowed_tools": null })),
    )
    .await;
    let sid = s
        .create(json!({ "preset_id": id, "builtin_groups": ["memory", "utilities"] }))
        .await;
    let d = s.get(&format!("/sessions/{sid}")).await;
    assert!(tool_names(&d).iter().any(|t| t == "web_fetch"));

    // A plain session has no bot, and a deleted bot drops out of its sessions.
    let plain = s.create(json!({ "provider_id": "mock" })).await;
    assert!(
        s.get(&format!("/sessions/{plain}"))
            .await
            .get("bot")
            .is_none()
    );
    s.ok("DELETE", &format!("/presets/{id}"), None).await;
    assert!(
        s.get(&format!("/sessions/{sid}"))
            .await
            .get("bot")
            .is_none()
    );

    s.stop().await;
}

async fn execute(
    ex: &oort_agent::LocalToolExecutor,
    name: &str,
    args: serde_json::Value,
) -> serde_json::Value {
    let call = oort_llm::ToolCall {
        id: "c".into(),
        name: name.into(),
        arguments: args,
        signature: None,
    };
    let out = oort_agent::ToolExecutor::execute(
        ex,
        &call,
        oort_agent::ToolContext::new("c", Default::default()),
    )
    .await
    .unwrap();
    serde_json::from_str(&out.content).unwrap()
}

#[tokio::test]
async fn save_bot_previews_diffs_and_stages_bridge_proposals() {
    use oort_server::bots::tools;

    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let ws = temp_dir("bot-tools");
    let s = Server::start(store, &ws, vec![]).await;
    let reg = s.manager.registry();
    assert!(oort_tools::ALWAYS_ASK.contains(&"save_bot"));

    let bot = s
        .ok(
            "POST",
            "/presets",
            Some(json!({
                "name": "mia", "provider_id": "mock", "system_prompt": "Be brief.\nUse lists.",
                "is_bot": true, "display_name": "Mia", "memory_scope": "bot_only",
                "allowed_tools": ["memory"], "builtin_groups": ["memory"],
            })),
        )
        .await;
    let id = bot["id"].as_str().unwrap().to_string();

    // The card shows the prompt diff and every widened permission.
    let args = json!({
        "bot_id": id, "system_prompt": "Be warm.\nUse lists.",
        "allowed_tools": ["memory", "utilities"], "memory_scope": "global",
        "accent": "lunar",
    });
    let view = tools::preview(reg, "save_bot", &args).await.unwrap();
    assert_eq!(view["kind"], "bot");
    assert_eq!(view["exists"], true);
    let diff = view["prompt_diff"].as_str().unwrap();
    assert!(
        diff.contains("-Be brief.") && diff.contains("+Be warm."),
        "{diff}"
    );
    assert_eq!(view["widened"], json!(["tool:utilities", "memory:global"]));
    // A call that cannot succeed is not shown at all.
    assert!(
        tools::preview(reg, "save_bot", &json!({ "bot_id": "nope" }))
            .await
            .is_none()
    );
    // The avatar can be an emoji, a built-in icon or a picture's web address, one at a time.
    for (arg, value, kind) in [
        ("avatar_emoji", "🦊", "emoji"),
        ("avatar_icon", "calendar", "icon"),
        ("avatar_url", "https://example.com/mia.webp", "image"),
    ] {
        let view = tools::preview(reg, "save_bot", &json!({ "bot_id": id, arg: value }))
            .await
            .unwrap();
        assert_eq!(view["avatar_kind"], kind, "{arg}");
        assert_eq!(view["avatar_ref"], value, "{arg}");
    }
    for bad in [
        json!({ "bot_id": id, "avatar_icon": "rocket" }),
        json!({ "bot_id": id, "avatar_url": "data:image/svg+xml;base64,PHN2Zz4=" }),
        json!({ "bot_id": id, "avatar_url": "javascript:alert(1)" }),
        json!({ "bot_id": id, "avatar_emoji": "🦊", "avatar_icon": "sun" }),
    ] {
        assert!(
            tools::preview(reg, "save_bot", &bad).await.is_none(),
            "{bad}"
        );
    }

    // Its look can be set, too, and goes back to that of the app with `default`.
    let args_look = json!({ "bot_id": id, "accent": "terracotta", "chat_scene": "autumn-leaves" });
    let view = tools::preview(reg, "save_bot", &args_look).await.unwrap();
    assert_eq!(view["accent"], "terracotta");
    assert_eq!(view["chat_scene"], "autumn-leaves");
    assert!(view["old_accent"].is_null() && view["old_chat_scene"].is_null());
    assert_eq!(view["widened"], json!([]));
    let native = tools::executor(reg);
    execute(&native, "save_bot", args_look).await;
    let back = json!({ "bot_id": id, "accent": "default" });
    let view = tools::preview(reg, "save_bot", &back).await.unwrap();
    assert_eq!(view["old_accent"], "terracotta");
    assert!(view["accent"].is_null(), "{view}");
    execute(&native, "save_bot", back).await;
    let got = execute(&native, "get_bot", json!({ "bot_id": id })).await;
    assert!(got["accent"].is_null(), "{got}");
    assert_eq!(got["chat_scene"], "autumn-leaves");
    // The model hears of a color or scene that is not there.
    for bad in [
        json!({ "bot_id": id, "accent": "violet" }),
        json!({ "bot_id": id, "chat_scene": "plugin:gone/rain" }),
        json!({ "bot_id": id, "chat_scene": 3 }),
        json!({ "bot_id": id, "scene_html": "rain" }),
    ] {
        assert!(
            tools::preview(reg, "save_bot", &bad).await.is_none(),
            "{bad}"
        );
    }

    // A bot can make its own scene. The user sees the page first; saving it also turns it on.
    let url = format!("{}/presets/{id}/scene", s.base);
    assert_eq!(reqwest::get(&url).await.unwrap().status(), 404);
    let html = "<script>parent.postMessage({type:\"ready\"},\"*\")</script>";
    let own = json!({ "bot_id": id, "scene_html": html });
    let view = tools::preview(reg, "save_bot", &own).await.unwrap();
    assert_eq!(view["scene_html"], html);
    assert_eq!(view["chat_scene"], "own");
    execute(&native, "save_bot", own).await;
    let page = reqwest::get(&url).await.unwrap();
    let csp = page.headers()["content-security-policy"].to_str().unwrap();
    assert!(csp.starts_with("sandbox allow-scripts; default-src 'none'"));
    // In a frame of its own, so that it cannot navigate away.
    let page = page.text().await.unwrap();
    assert!(page.contains("&lt;script&gt;parent.postMessage"), "{page}");
    let sid = s.create(json!({ "preset_id": id })).await;
    let shown = s.get(&format!("/sessions/{sid}")).await["bot"].clone();
    assert!(shown["scene_page"].is_i64() && shown.get("scene_html").is_none());
    let got = execute(&native, "get_bot", json!({ "bot_id": id })).await;
    assert!(got["scene_html"].as_str().unwrap().contains("bytes"));
    let whole = json!({ "bot_id": id, "include_scene": true });
    let got = execute(&native, "get_bot", whole).await;
    assert_eq!(got["scene_html"], html);
    let gone = json!({ "bot_id": id, "scene_html": "" });
    let view = tools::preview(reg, "save_bot", &gone).await.unwrap();
    assert!(view["scene_html"].is_null() && view["scene_removed"] == true);
    execute(&native, "save_bot", gone).await;
    assert_eq!(reqwest::get(&url).await.unwrap().status(), 404);

    // Through the internal MCP bridge the change is only staged.
    let bridge = tools::add_unreviewed(oort_agent::LocalToolExecutor::new(), reg);
    let out = execute(&bridge, "save_bot", args.clone()).await;
    assert_eq!(out["status"], "pending_review");
    let p = s.get(&format!("/presets/{id}")).await;
    assert_eq!(p["allowed_tools"], json!(["memory"]));
    assert_eq!(p["system_prompt"], "Be brief.\nUse lists.");
    assert_eq!(p["pending_review"]["system_prompt"], "Be warm.\nUse lists.");
    assert_eq!(p["pending_review"]["accent"], "lunar");
    assert!(p["accent"].is_null(), "{p}");
    let listed = execute(&bridge, "list_bots", json!({})).await;
    assert_eq!(listed["bots"][0]["status"], "pending_review");
    // A new bot from the bridge starts with nothing granted.
    let staged = execute(
        &bridge,
        "save_bot",
        json!({ "display_name": "Leo", "allowed_tools": ["utilities"], "system_prompt": "x" }),
    )
    .await;
    let leo = s
        .get(&format!("/presets/{}", staged["staged"].as_str().unwrap()))
        .await;
    assert_eq!(leo["allowed_tools"], json!([]));
    assert_eq!(leo["system_prompt"], "");
    assert_eq!(leo["pending_review"]["allowed_tools"], json!(["utilities"]));
    // People cannot write proposals over REST, only settle them.
    let res = s
        .send(
            "PUT",
            &format!("/presets/{id}"),
            Some(json!({ "pending_review": { "bio": "x" } })),
        )
        .await;
    assert_eq!(res.status(), 400);
    s.ok(
        "PUT",
        &format!("/presets/{id}"),
        Some(json!({ "pending_review": null })),
    )
    .await;
    assert!(s.get(&format!("/presets/{id}")).await["pending_review"].is_null());

    // Behind the native card it is applied at once.
    let out = execute(&native, "save_bot", args).await;
    assert_eq!(out["saved"], id.as_str());
    let p = s.get(&format!("/presets/{id}")).await;
    assert_eq!(p["allowed_tools"], json!(["memory", "utilities"]));
    assert_eq!(p["memory_scope"], "global");
    let got = execute(&native, "get_bot", json!({ "bot_id": id })).await;
    assert_eq!(got["system_prompt"], "Be warm.\nUse lists.");

    s.stop().await;
}

#[tokio::test]
async fn save_bot_always_asks_even_when_everything_is_approved() {
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let ws = temp_dir("bot-ask");
    let s = Server::start(store, &ws, vec![]).await;
    let sid = s
        .create(json!({
            "provider_id": "mock", "builtin_groups": ["self_config"], "approval_policy": "auto_all",
        }))
        .await;
    // An invalid call goes back to the model without asking.
    s.steer(&sid, r#"@save_bot {"bot_id": "missing"}"#).await;
    let d = s
        .wait_for(&sid, |d| {
            common::status(d) == "idle" && common::results(d).len() == 1
        })
        .await;
    let first = common::results(&d)[0].to_string();
    assert!(first.contains("the user was not asked"), "{first}");
    // A valid one waits for the person, whatever the policy.
    s.steer(&sid, r#"@save_bot {"display_name": "Mia"}"#).await;
    let d = s
        .wait_for(&sid, |d| common::status(d) == "needs_approval")
        .await;
    assert_eq!(d["pending_approvals"][0]["preview"]["kind"], "bot");
    s.stop().await;
}

#[tokio::test]
async fn bot_folders_mount_as_named_roots() {
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let ws = temp_dir("bot-roots");
    let notes = ws.join("Notes");
    let docs = ws.join("docs");
    std::fs::create_dir_all(&notes).unwrap();
    std::fs::create_dir_all(&docs).unwrap();
    std::fs::write(notes.join("todo.md"), "x").unwrap();
    std::fs::write(docs.join("guide.md"), "y").unwrap();
    let s = Server::start(store, &ws, vec![]).await;
    let (notes_s, docs_s) = (notes.display().to_string(), docs.display().to_string());

    let bot = s
        .ok(
            "POST",
            "/presets",
            Some(json!({
                "name": "keeper",
                "provider_id": "mock",
                "builtin_groups": ["workspace"],
                "is_bot": true,
                "allowed_tools": ["workspace"],
                "workspace_roots": [
                    { "path": format!("{notes_s}/") },
                    { "path": docs_s, "is_primary": true, "read_only": true },
                ],
            })),
        )
        .await;
    let id = bot["id"].as_str().unwrap().to_string();
    // One primary, trailing slashes trimmed, and `workspace_root` follows the primary.
    assert_eq!(bot["workspace_root"], docs_s.as_str());
    assert_eq!(bot["workspace_roots"][0]["path"], notes_s.as_str());
    assert_eq!(bot["workspace_roots"][0]["is_primary"], false);
    assert_eq!(bot["workspace_roots"][1]["is_primary"], true);

    // Repeated or relative folders are refused.
    for roots in [
        json!([{ "path": notes_s }, { "path": notes_s }]),
        json!([{ "path": "relative/dir" }]),
        json!([{ "path": "" }]),
    ] {
        let res = s
            .send(
                "PUT",
                &format!("/presets/{id}"),
                Some(json!({ "workspace_roots": roots })),
            )
            .await;
        assert_eq!(res.status(), 400, "{roots}");
    }

    // A session mounts both folders: the primary is the default root, the other by alias.
    let sid = s.create(json!({ "preset_id": id })).await;
    let d = s.get(&format!("/sessions/{sid}")).await;
    assert!(tool_names(&d).iter().any(|t| t == "run_command"));
    let sp = d["system_prompt"].as_str().unwrap();
    assert!(
        sp.contains("- `docs`:") && sp.contains("primary, default for run_command, read-only"),
        "{sp}"
    );
    assert!(sp.contains("- `notes`:"), "{sp}");
    let files = s.get(&format!("/sessions/{sid}/files?q=md")).await;
    let roots: Vec<_> = files
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["root"].as_str().map(str::to_string))
        .collect();
    assert!(
        roots.iter().any(|r| r == "notes") && roots.iter().any(|r| r == "docs"),
        "{files}"
    );

    // An editor that only knows `workspace_root`: unchanged keeps the folders, another path
    // goes back to one folder.
    let same = s
        .ok(
            "PUT",
            &format!("/presets/{id}"),
            Some(json!({ "workspace_root": docs_s, "name": "keeper" })),
        )
        .await;
    assert_eq!(
        same["workspace_roots"].as_array().map(Vec::len),
        Some(2),
        "{same}"
    );
    let one = s
        .ok(
            "PUT",
            &format!("/presets/{id}"),
            Some(json!({ "workspace_root": notes_s })),
        )
        .await;
    assert!(one.get("workspace_roots").is_none(), "{one}");
    assert_eq!(one["workspace_root"], notes_s.as_str());
    let sid = s.create(json!({ "preset_id": id })).await;
    let sp = s.get(&format!("/sessions/{sid}")).await["system_prompt"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(!sp.contains("several workspace folders"), "{sp}");

    s.stop().await;
}

/// "Refresh tools & prompt": a bot edited after a chat started reaches the chat on request,
/// the history stays, and a rebuild with nothing new changes nothing.
#[tokio::test]
async fn refresh_brings_a_bots_latest_prompt_and_tools_to_its_chat() {
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let ws = temp_dir("bots-refresh");
    let s = Server::start(store.clone(), &ws, vec![]).await;
    let bot = s
        .ok(
            "POST",
            "/presets",
            Some(json!({
                "name": "leo",
                "provider_id": "mock",
                "system_prompt": "Be brief.",
                "builtin_groups": ["memory"],
                "is_bot": true,
            })),
        )
        .await;
    let bot_id = bot["id"].as_str().unwrap().to_string();
    let sid = s
        .create(json!({ "preset_id": bot_id, "message": "hello" }))
        .await;
    let before = s
        .wait_for(&sid, |d| {
            d["status"] == "idle" && d["raw"].as_array().is_some_and(|m| m.len() >= 2)
        })
        .await;
    let refresh = format!("/sessions/{sid}/refresh-prefix");
    let frozen = || async {
        let (prompt, tools): (String, String) =
            sqlx::query_as("SELECT system_prompt, frozen_tools FROM sessions WHERE id = ?")
                .bind(&sid)
                .fetch_one(store.pool())
                .await
                .unwrap();
        (prompt, tools)
    };

    // Nothing new: nothing is written, so the prompt cache stays.
    let r = s.ok("POST", &refresh, None).await;
    assert_eq!(r["changed"], false, "{r}");
    assert_eq!(r["added_tools"], json!([]));
    let unchanged = frozen().await;
    assert_eq!(unchanged.0, before["system_prompt"].as_str().unwrap());

    // The bot learns a new instruction and a tool group.
    s.ok(
        "PUT",
        &format!("/presets/{bot_id}"),
        Some(json!({ "system_prompt": "Be kind.", "builtin_groups": ["memory", "utilities"] })),
    )
    .await;
    let r = s.ok("POST", &refresh, None).await;
    assert_eq!(r["changed"], true, "{r}");
    assert_eq!(r["prompt_changed"], true);
    let added: Vec<&str> = r["added_tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t.as_str().unwrap())
        .collect();
    assert!(added.contains(&"web_fetch"), "{added:?}");
    assert_eq!(r["removed_tools"], json!([]));
    let d = &r["detail"];
    assert!(
        d["system_prompt"].as_str().unwrap().contains("Be kind."),
        "{}",
        d["system_prompt"]
    );
    assert!(tool_names(d).iter().any(|t| t == "web_fetch"));
    assert_eq!(d["raw"], before["raw"], "the history is untouched");

    // Stored canonically, and rebuilt byte for byte: a second refresh finds nothing.
    let (prompt, tools) = frozen().await;
    let stored = oort_agent::SessionStore::load_state(store.as_ref(), &sid)
        .await
        .unwrap();
    assert_eq!(
        tools,
        oort_agent::store::canonical_tools_json(stored.state.tool_snapshot().unwrap())
    );
    let r = s.ok("POST", &refresh, None).await;
    assert_eq!(r["changed"], false, "{r}");
    assert_eq!(frozen().await, (prompt, tools));

    // The chat goes on with the new prefix.
    s.steer(&sid, "again").await;
    let d = s
        .wait_for(&sid, |d| {
            d["status"] == "idle" && d["raw"].as_array().is_some_and(|m| m.len() >= 4)
        })
        .await;
    assert!(d["system_prompt"].as_str().unwrap().contains("Be kind."));

    // Unknown sessions are not found.
    let res = s.send("POST", "/sessions/nope/refresh-prefix", None).await;
    assert_eq!(res.status(), 404);
    s.stop().await;
}

#[tokio::test]
async fn bot_can_view_its_own_avatar_via_view_image() {
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;

    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let ws = temp_dir("bot-avatar-view");
    let s = Server::start(store, &ws, vec![]).await;

    let png_bytes = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR";
    let data_url = format!("data:image/png;base64,{}", STANDARD.encode(png_bytes));

    let bot = s
        .ok(
            "POST",
            "/presets",
            Some(json!({
                "name": "mira",
                "provider_id": "mock",
                "is_bot": true,
                "display_name": "Mira",
                "avatar_kind": "image",
                "avatar_ref": data_url,
                "allowed_tools": ["utilities"],
                "builtin_groups": ["utilities"],
                "widgets": false,
            })),
        )
        .await;
    let bot_id = bot["id"].as_str().unwrap().to_string();

    // `get_bot` replaces the raw base64 data URL with a short hint pointing to `view_image`.
    let native = oort_server::bots::tools::executor(s.manager.registry());
    let got = execute(&native, "get_bot", json!({ "bot_id": bot_id })).await;
    let avatar_ref = got["avatar_ref"].as_str().unwrap();
    assert!(avatar_ref.contains("view_image"), "{avatar_ref}");
    assert!(avatar_ref.contains(&bot_id), "{avatar_ref}");
    assert!(!avatar_ref.contains("base64,"), "{avatar_ref}");

    // Even without `self_config`, the bot can inspect its own avatar with `view_image(bot_id: "self")`.
    let sid = s
        .create(json!({
            "preset_id": bot_id,
            "approval_policy": "auto_all",
            "message": r#"@view_image {"bot_id": "self"}"#,
        }))
        .await;
    let d = s
        .wait_for(&sid, |d| {
            common::status(d) == "idle" && !common::results(d).is_empty()
        })
        .await;
    let res = &common::results(&d)[0];
    assert_eq!(res["is_error"], false, "{res}");
    assert!(
        res["content"]
            .as_str()
            .unwrap()
            .contains("bot avatar (Mira)"),
        "{res}"
    );
    assert_eq!(
        res["images"].as_array().map(|a| a.len()),
        Some(1),
        "expected avatar image attachment: {res}"
    );

    // Non-bot sessions get a clear error for `bot_id: "self"`, and can still view by explicit `bot_id`.
    let plain = s
        .create(json!({
            "provider_id": "mock",
            "builtin_groups": ["utilities"],
            "approval_policy": "auto_all",
            "widgets": false,
            "message": r#"@view_image {"bot_id": "self"}"#,
        }))
        .await;
    let d_plain = s
        .wait_for(&plain, |d| {
            common::status(d) == "idle" && !common::results(d).is_empty()
        })
        .await;
    assert_eq!(common::results(&d_plain)[0]["is_error"], true, "{d_plain}");

    s.steer(&plain, &format!(r#"@view_image {{"bot_id": "{bot_id}"}}"#))
        .await;
    let d_plain = s
        .wait_for(&plain, |d| {
            common::status(d) == "idle" && common::results(d).len() == 2
        })
        .await;
    assert_eq!(common::results(&d_plain)[1]["is_error"], false);
    assert_eq!(
        common::results(&d_plain)[1]["images"]
            .as_array()
            .map(|a| a.len()),
        Some(1)
    );

    // Built-in `/api/stickers/...` avatars work via both `bot_id` and `url`.
    s.steer(&plain, r#"@view_image {"bot_id": "oort"}"#).await;
    let d_plain = s
        .wait_for(&plain, |d| {
            common::status(d) == "idle" && common::results(d).len() == 3
        })
        .await;
    assert_eq!(common::results(&d_plain)[2]["is_error"], false, "{d_plain}");
    assert_eq!(
        common::results(&d_plain)[2]["images"]
            .as_array()
            .map(|a| a.len()),
        Some(1)
    );

    s.steer(
        &plain,
        r#"@view_image {"url": "/api/stickers/oort-mascot/idle/file"}"#,
    )
    .await;
    let d_plain = s
        .wait_for(&plain, |d| {
            common::status(d) == "idle" && common::results(d).len() == 4
        })
        .await;
    assert_eq!(common::results(&d_plain)[3]["is_error"], false, "{d_plain}");
    assert_eq!(
        common::results(&d_plain)[3]["images"]
            .as_array()
            .map(|a| a.len()),
        Some(1)
    );

    s.stop().await;
}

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
