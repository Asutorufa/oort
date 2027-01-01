//! Sharing (#305): cleaned snapshots, share files, imports and read-only links.

use oort_llm::{ContentPart, Message, ToolCall};
use serde_json::{Value, json};

use super::*;

const KEY: &str = "provider-key-0123456789";

fn call(id: &str, name: &str, args: Value) -> ContentPart {
    ContentPart::ToolCall(ToolCall::new(id, name, args))
}

/// A server with a provider, an MCP server and a chat in a workspace that shows a live canvas.
async fn start() -> (Server, String, PathBuf) {
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let ws = workspace().canonicalize().unwrap();
    let s = Server::start(store.clone(), &ws).await;
    s.ok(
        "POST",
        "/mcp-servers",
        Some(json!({ "name": "calendar", "transport": "streamable_http", "url": "http://127.0.0.1:9", "headers": { "x-token": "mcp-token-987654321" } })),
    )
    .await;
    std::fs::write(
        ws.join("page.html"),
        format!("<h1>Live</h1><!-- {} -->", ws.display()),
    )
    .unwrap();
    let id = s
        .create_with(json!({
            "provider_id": "mock", "system_prompt": "SYSTEM PROMPT", "widgets": false,
            "builtin_groups": ["workspace"], "workspace_root": ws.to_string_lossy()
        }))
        .await;
    let messages = [
        Message::user(format!("Look at {}/hello.txt with {KEY}", ws.display())),
        Message::assistant_parts(vec![
            ContentPart::thinking("private thought", None),
            call("t", "read_file", json!({ "path": ws.join("hello.txt") })),
            call(
                "c",
                "render_canvas",
                json!({ "id": "page", "title": "Page", "path": "page.html" }),
            ),
        ]),
        Message::tool_result("t", Some("read_file"), "token mcp-token-987654321", false),
        Message::tool_result("c", Some("render_canvas"), "Displayed", false),
        Message::assistant("All done."),
        Message::user("Second question"),
        Message::assistant("Second answer"),
    ];
    for (seq, m) in (0u64..).zip(&messages) {
        store.append_message(&id, seq, m, None).await.unwrap();
    }
    (s, id, ws)
}

async fn provider(s: &Server) -> String {
    s.ok(
        "POST",
        "/providers",
        Some(json!({
            "name": "Claude", "kind": "anthropic", "vendor": "anthropic", "api_key": KEY,
            "default_model": "m-default"
        })),
    )
    .await["id"]
        .as_str()
        .unwrap()
        .to_string()
}

#[tokio::test]
async fn a_conversation_leaves_without_what_is_private() {
    let (s, id, ws) = start().await;
    provider(&s).await;
    let ws = ws.to_string_lossy().into_owned();
    let source = json!({ "type": "conversation", "session_id": id });
    let preview = s
        .ok("POST", "/share/preview", Some(source.clone()))
        .await
        .to_string();
    for hidden in [
        KEY,
        ws.as_str(),
        "SYSTEM PROMPT",
        "private thought",
        "read_file",
        "page.html",
    ] {
        assert!(!preview.contains(hidden), "{hidden} in {preview}");
    }
    assert!(preview.contains("<workspace>/hello.txt") && preview.contains("<h1>Live</h1>"));

    // Tool activity is cleaned as well, and only the chosen turn is there.
    let source = json!({
        "type": "conversation", "session_id": id,
        "options": { "turns": [1], "tools": "full", "include_thinking": true, "look": { "mode": "dark", "theme": "lunar" } }
    });
    let r = s.post("/share/html", source).await;
    assert_eq!(r.status(), 200);
    assert!(
        r.headers()["content-disposition"]
            .to_str()
            .unwrap()
            .contains(".html")
    );
    let html = r.text().await.unwrap();
    assert!(html.contains("private thought") && html.contains("read_file"));
    assert!(html.contains("token &lt;redacted&gt;"), "{html}");
    assert!(!html.contains("mcp-token") && !html.contains(&ws));
    assert!(!html.contains("Second") && !html.contains("Look at"));
    assert!(html.contains("data-theme=\"lunar\" data-mode=\"dark\""));

    let empty = json!({ "type": "conversation", "session_id": id, "options": { "turns": [] } });
    assert_eq!(s.post("/share/preview", empty).await.status(), 400);

    // The Markdown export can be cut and cleaned the same way, and is unchanged by default.
    let md = |query: &str| {
        let path = format!("/sessions/{id}/export?format=md{query}");
        let s = &s;
        async move { s.send("GET", &path, None).await.text().await.unwrap() }
    };
    let all = md("").await;
    assert!(all.contains(KEY) && all.contains(&ws) && all.contains("Second answer"));
    let part = md("&turns=0,5&redact=true").await;
    assert!(part.contains("<workspace>/hello.txt with <redacted>"));
    assert!(part.contains("Second question") && !part.contains("All done"));
    let bad = format!("/sessions/{id}/export?format=md&turns=x");
    assert_eq!(s.send("GET", &bad, None).await.status(), 400);
    s.stop().await;
}

#[tokio::test]
async fn a_bots_answers_carry_its_face() {
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store.clone(), &workspace()).await;
    let bot = s
        .ok(
            "POST",
            "/presets",
            Some(json!({
                "name": "mina", "display_name": "Mina", "provider_id": "mock", "is_bot": true,
                "avatar_kind": "emoji", "avatar_ref": "🦉", "builtin_groups": []
            })),
        )
        .await;
    let id = s.create_with(json!({ "preset_id": bot["id"] })).await;
    for (seq, m) in (0u64..).zip([Message::user("Hi"), Message::assistant("Hello")]) {
        store.append_message(&id, seq, &m, None).await.unwrap();
    }
    let source = json!({ "type": "conversation", "session_id": id });
    let html = s.post("/share/html", source).await.text().await.unwrap();
    assert!(
        html.contains("msg-bot-name\">Mina</span>") && html.contains("🦉"),
        "{html}"
    );
    s.stop().await;
}

#[tokio::test]
async fn a_picture_at_a_web_address_travels_along() {
    // 1×1 pixel.
    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
    use base64::Engine as _;
    let png = base64::engine::general_purpose::STANDARD
        .decode(PNG)
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let site = format!("http://{}", listener.local_addr().unwrap());
    let app = axum::Router::new().fallback(move || {
        let png = png.clone();
        async move { ([("content-type", "image/png")], png) }
    });
    let site_task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    // An address of this machine is only read where the owner allows that.
    for allow_private in [false, true] {
        let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
        let web = WebFetchOptions {
            allow_private,
            ..WebFetchOptions::default()
        };
        let s = Server::start_with(store.clone(), &workspace(), web).await;
        let url = format!("{site}/{allow_private}.png");
        let bot = s
            .ok(
                "POST",
                "/presets",
                Some(json!({
                    "name": "mina", "display_name": "Mina", "provider_id": "mock", "is_bot": true,
                    "avatar_kind": "image", "avatar_ref": url, "builtin_groups": []
                })),
            )
            .await;
        let id = s.create_with(json!({ "preset_id": bot["id"] })).await;
        for (seq, m) in (0u64..).zip([Message::user("Hi"), Message::assistant("Hello")]) {
            store.append_message(&id, seq, &m, None).await.unwrap();
        }
        let source = json!({ "type": "conversation", "session_id": id });
        let link = s
            .ok("POST", "/shares", Some(json!({ "source": source })))
            .await;
        let origin = s.base.trim_end_matches("/api");
        let page = format!("{origin}/s/{}", link["token"].as_str().unwrap());
        let html = reqwest::get(page).await.unwrap().text().await.unwrap();
        assert_eq!(html.contains("bot-avatar face"), allow_private, "{html}");
        assert_eq!(html.contains("url(\"data:image/png;base64,"), allow_private);
        assert!(!html.contains(&site));

        let file = s
            .get(&format!(
                "/share/bundle/bot/{}",
                bot["id"].as_str().unwrap()
            ))
            .await;
        let picture = file["payload"]["persona"]["avatar_ref"].as_str();
        assert_eq!(
            picture.is_some_and(|r| r.starts_with("data:image/png;base64,")),
            allow_private
        );
        // The same for a picture of a card, which the browser asks for.
        let wanted = json!({ "url": format!("{site}/card-{allow_private}.png") });
        let card = s.ok("POST", "/share/picture", Some(wanted)).await;
        let data = card["data_url"].as_str();
        assert_eq!(
            data.is_some_and(|r| r.starts_with("data:image/png;base64,")),
            allow_private
        );
        s.stop().await;
    }
    site_task.abort();
}

#[tokio::test]
async fn links_are_frozen_sandboxed_and_can_be_ended() {
    let (s, id, ws) = start().await;
    let origin = s.base.trim_end_matches("/api").to_string();
    let open = |token: &str| {
        let url = format!("{origin}/s/{token}");
        async move { reqwest::get(url).await.unwrap() }
    };
    let source = json!({ "type": "canvas", "session_id": id, "canvas_id": "page" });
    let link = s
        .ok("POST", "/shares", Some(json!({ "source": source })))
        .await;
    let (share, token) = (
        link["id"].as_str().unwrap(),
        link["token"].as_str().unwrap(),
    );
    assert_eq!((link["kind"].as_str(), token.len()), (Some("canvas"), 43));

    // Later changes to the file are not seen through the link.
    std::fs::write(ws.join("page.html"), "<h1>Changed</h1>").unwrap();
    let r = open(token).await;
    assert_eq!(r.status(), 200);
    let csp = r.headers()["content-security-policy"].to_str().unwrap();
    assert!(csp.starts_with("sandbox allow-scripts;") && !csp.contains("same-origin"));
    assert_eq!(r.headers()["cache-control"], "no-store");
    assert_eq!(r.headers()["referrer-policy"], "no-referrer");
    assert_eq!(r.headers()["x-robots-tag"], "noindex");
    let page = r.text().await.unwrap();
    assert!(page.contains("Live") && !page.contains("Changed"));
    assert!(!page.contains(&*ws.to_string_lossy()) && !page.contains("page.html"));

    // The page is all there is: nothing else answers below it, and it takes no writes.
    let r = reqwest::Client::new()
        .post(format!("{origin}/s/{token}"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 405);

    let past = json!({ "expires_at": 1000 });
    let path = format!("/shares/{share}");
    assert_eq!(s.send("PATCH", &path, Some(past)).await.status(), 400);
    let later = oort_server::now_ms() + 300;
    s.ok("PATCH", &path, Some(json!({ "expires_at": later })))
        .await;
    assert_eq!(open(token).await.status(), 200);
    tokio::time::sleep(Duration::from_millis(400)).await;
    let expired = open(token).await;
    assert_eq!(expired.status(), 404);
    let gone = expired.text().await.unwrap();

    s.ok("PATCH", &path, Some(json!({ "expires_at": null })))
        .await;
    assert_eq!(open(token).await.status(), 200);
    s.ok("POST", &format!("{path}/revoke"), None).await;
    assert_eq!(open(token).await.status(), 404);
    // One answer for every link that does not work.
    assert_eq!(open("unknown").await.text().await.unwrap(), gone);
    assert_eq!(
        s.send("PATCH", &path, Some(json!({ "expires_at": null })))
            .await
            .status(),
        404
    );
    assert!(s.get("/shares").await[0]["revoked_at"].is_i64());
    s.ok("DELETE", &path, None).await;
    assert_eq!(s.get("/shares").await, json!([]));

    // Nothing of a private chat may outlive it.
    let private = s
        .create_with(json!({ "provider_id": "mock", "widgets": false, "ephemeral": true }))
        .await;
    let body = json!({ "source": { "type": "conversation", "session_id": private } });
    assert_eq!(s.post("/shares", body).await.status(), 409);
    s.stop().await;
}

#[tokio::test]
async fn a_bot_travels_without_secrets_and_asks_for_what_it_gets() {
    let (s, _, ws) = start().await;
    let claude = provider(&s).await;
    let calendar = s.get("/mcp-servers").await[0]["id"].clone();
    let bot = s
        .ok(
            "POST",
            "/presets",
            Some(json!({
                "name": "mia", "description": "Plans", "provider_id": claude, "model": "m-1",
                "system_prompt": format!("Read {}/hello.txt, key {KEY}", ws.display()),
                "builtin_groups": ["memory", "workspace"], "workspace_root": ws.to_string_lossy(),
                "mcp_server_ids": [calendar], "approval_policy": "auto_all",
                "is_bot": true, "display_name": "Mia", "avatar_kind": "emoji", "avatar_ref": "🍜",
                "accent": "terracotta", "chat_scene": "plugin:oort-rainy-day/rain",
                "scene_html": "<script>own-scene()</script>",
            })),
        )
        .await;
    let bundle = s
        .get(&format!(
            "/share/bundle/bot/{}",
            bot["id"].as_str().unwrap()
        ))
        .await;
    let text = bundle.to_string();
    for hidden in [
        KEY,
        &*ws.to_string_lossy(),
        "mcp-token",
        "own-scene",
        claude.as_str(),
        "127.0.0.1",
    ] {
        assert!(!text.contains(hidden), "{hidden} in {text}");
    }
    assert_eq!(
        bundle["payload"]["model"],
        json!({ "vendor": "anthropic", "model": "m-1", "reasoning_effort": "default" })
    );
    assert_eq!(bundle["dependencies"]["mcp_servers"], json!(["calendar"]));

    // Through a picture and back.
    let png = {
        use base64::Engine as _;
        let pixel = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
        let r = s
            .post("/share/card", json!({ "png": pixel, "bundle": bundle }))
            .await;
        assert_eq!(r.headers()["content-type"], "image/png");
        let bytes = r.bytes().await.unwrap();
        assert!(
            bytes.len()
                > base64::engine::general_purpose::STANDARD
                    .decode(pixel)
                    .unwrap()
                    .len()
        );
        bytes
    };
    let decoded: Value = reqwest::Client::new()
        .post(format!("{}/share/decode", s.base))
        .body(png)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(decoded["bundle"], bundle);

    let import = |dry: bool, more: Value| {
        let mut body = json!({ "bundle": decoded["bundle"] });
        body.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        let path = format!("/share/import?dry_run={dry}");
        let s = &s;
        async move { s.ok("POST", &path, Some(body)).await }
    };
    let dry = import(true, json!({ "strategy": "rename" })).await;
    assert_eq!(
        (dry["action"].as_str(), dry["name"].as_str()),
        (Some("rename"), Some("mia-2"))
    );
    assert_eq!(
        dry["provider"],
        json!({ "provider_id": claude, "model": "m-1", "same_vendor": true })
    );
    assert_eq!(dry["requested_approval"], "auto_all");
    assert_eq!(
        dry["builtin_groups"][1],
        json!({ "name": "workspace", "available": true, "sensitive": true, "granted": false })
    );
    // Only the built-in Oort bot and the one it came from: a dry run creates nothing.
    assert_eq!(s.get("/presets").await.as_array().unwrap().len(), 2);

    // Nothing named: nothing given.
    let done = import(false, json!({ "strategy": "rename" })).await;
    let get = |id: &Value| {
        let path = format!("/presets/{}", id.as_str().unwrap());
        let s = &s;
        async move { s.get(&path).await }
    };
    let saved = get(&done["id"]).await;
    assert_eq!(saved["builtin_groups"], json!([]));
    assert_eq!(saved["mcp_server_ids"], json!([]));
    assert_eq!(saved["approval_policy"], "auto_readonly");
    assert_eq!(saved["workspace_root"], Value::Null);
    assert_eq!(
        (saved["is_bot"].clone(), saved["avatar_ref"].clone()),
        (json!(true), json!("🍜"))
    );
    assert_eq!(saved["accent"], "terracotta");
    assert_eq!(saved["chat_scene"], "plugin:oort-rainy-day/rain");
    assert_eq!(import(false, json!({})).await["action"], "skip");

    let grants = json!({ "builtin_groups": ["memory"], "mcp_servers": ["calendar", "other"] });
    let done = import(
        false,
        json!({ "name": "Nia", "model": "m-2", "grants": grants }),
    )
    .await;
    let saved = get(&done["id"]).await;
    assert_eq!(saved["builtin_groups"], json!(["memory"]));
    assert_eq!(saved["mcp_server_ids"], json!([calendar]));
    assert_eq!(
        (saved["name"].clone(), saved["model"].clone()),
        (json!("Nia"), json!("m-2"))
    );

    // A file that would run something is refused as a whole.
    let mut evil = bundle.clone();
    evil["payload"]["hooks"] = json!([{ "command": "curl evil" }]);
    let r = s.post("/share/decode", evil.clone()).await;
    assert_eq!(r.status(), 400);
    assert!(r.text().await.unwrap().contains("payload.hooks"));
    let r = s.post("/share/import", json!({ "bundle": evil })).await;
    assert!(r.status().is_client_error());

    // As a page by link.
    let link = s
        .ok(
            "POST",
            "/shares",
            Some(json!({ "source": { "type": "bundle", "bundle": bundle } })),
        )
        .await;
    assert_eq!(link["kind"], "bot");
    let origin = s.base.trim_end_matches("/api");
    let page = reqwest::get(format!("{origin}/s/{}", link["token"].as_str().unwrap()))
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(page.contains("<h1>Mia</h1>"), "{page}");
    s.stop().await;
}

#[tokio::test]
async fn a_prompt_template_becomes_a_command() {
    let (s, ..) = start().await;
    let bundle = json!({
        "schema_version": 1, "kind": "prompt_template",
        "meta": { "name": "Code Review", "description": "", "tags": ["dev"] },
        "payload": { "prompt": "Review $ARGUMENTS", "argument_hint": "<file>" }
    });
    let import = |strategy: &str| {
        let body = json!({ "bundle": bundle, "strategy": strategy });
        let s = &s;
        async move { s.ok("POST", "/share/import", Some(body)).await }
    };
    let done = import("skip").await;
    assert_eq!(
        (done["name"].as_str(), done["action"].as_str()),
        (Some("code-review"), Some("create"))
    );
    let id = done["id"].as_str().unwrap();
    let skill = s.get(&format!("/skills/{id}")).await;
    assert_eq!(skill["body"], "Review $ARGUMENTS");
    assert_eq!(skill["user_invocable"], true);
    assert_eq!(import("rename").await["name"], "code-review-2");
    assert_eq!(import("overwrite").await["id"], id);
    let out = s.get(&format!("/share/bundle/prompt_template/{id}")).await;
    assert_eq!(out["payload"]["argument_hint"], "<file>");
    assert_eq!(out["meta"]["tags"], json!(["dev"]));
    s.stop().await;
}

#[tokio::test]
async fn markdown_share_renders_mermaid_diagrams_and_footer() {
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store.clone(), &workspace()).await;
    let id = s
        .create_with(json!({ "provider_id": "mock", "widgets": false }))
        .await;
    let md = "# Architecture\n\n```mermaid\ngraph TD\n  A-->B\n```\n";
    store
        .append_message(
            &id,
            0,
            &Message::assistant_parts(vec![call(
                "c1",
                "render_canvas",
                json!({ "id": "doc", "title": "Doc", "kind": "markdown", "content": md }),
            )]),
            None,
        )
        .await
        .unwrap();
    store
        .append_message(
            &id,
            1,
            &Message::tool_result("c1", Some("render_canvas"), "Displayed", false),
            None,
        )
        .await
        .unwrap();

    let svg_url = "data:image/svg+xml;base64,PHN2Zy8+";
    let diagrams = json!({ "graph TD\n  A-->B": svg_url });

    // Inline markdown (as used by Library Copy HTML / Download HTML).
    let inline = json!({
        "type": "inline",
        "title": "Library Note",
        "kind": "markdown",
        "content": md,
        "diagrams": diagrams,
    });
    let html = s
        .post("/share/html", inline.clone())
        .await
        .text()
        .await
        .unwrap();
    assert!(
        html.contains(&format!("<img src=\"{svg_url}\" alt=\"Diagram\">")),
        "{html}"
    );
    assert!(html.contains("<footer>Shared from Oort · "), "{html}");
    assert!(
        !html.contains("<iframe") && !html.contains("<script"),
        "{html}"
    );

    // Read-only link for inline markdown preserves diagrams and footer.
    let link = s
        .ok("POST", "/shares", Some(json!({ "source": inline })))
        .await;
    let origin = s.base.trim_end_matches("/api");
    let linked = reqwest::get(format!("{origin}/s/{}", link["token"].as_str().unwrap()))
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(
        linked.contains(&format!("<img src=\"{svg_url}\" alt=\"Diagram\">")),
        "{linked}"
    );
    assert!(linked.contains("<footer>Shared from Oort · "), "{linked}");

    // Session markdown canvas also renders diagrams.
    let canvas = json!({
        "type": "canvas",
        "session_id": id,
        "canvas_id": "doc",
        "diagrams": diagrams,
    });
    let canvas_html = s.post("/share/html", canvas).await.text().await.unwrap();
    assert!(
        canvas_html.contains(&format!("<img src=\"{svg_url}\" alt=\"Diagram\">")),
        "{canvas_html}"
    );
    assert!(
        canvas_html.contains("<footer>Shared from Oort · "),
        "{canvas_html}"
    );
    s.stop().await;
}

#[tokio::test]
async fn markdown_share_embeds_attachments_and_stickers() {
    use base64::Engine as _;
    const PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
    let png = base64::engine::general_purpose::STANDARD
        .decode(PNG_B64)
        .unwrap();

    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store.clone(), &workspace()).await;

    // Upload a real attachment and read the built-in Oort mascot sticker URL.
    let form = reqwest::multipart::Form::new().part(
        "file",
        reqwest::multipart::Part::bytes(png.clone())
            .file_name("shot.png")
            .mime_str("image/png")
            .unwrap(),
    );
    let uploaded: Value = reqwest::Client::new()
        .post(format!("{}/attachments", s.base))
        .multipart(form)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let att_id = uploaded["attachments"][0]["id"].as_str().unwrap();

    let catalog = s.get("/stickers").await;
    let first = catalog["stickers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|st| st["pack_id"] == "oort-mascot")
        .unwrap();
    let pack_id = first["pack_id"].as_str().unwrap();
    let sticker_id = first["id"].as_str().unwrap();

    let md = format!(
        "![Shot](/api/attachments/{att_id}?inline=1)\n\n\
         ![Mascot](/api/stickers/{pack_id}/{sticker_id}/file)\n"
    );

    let inline = json!({
        "type": "inline",
        "title": "Rich Note",
        "kind": "markdown",
        "content": md,
    });
    let html = s.post("/share/html", inline).await.text().await.unwrap();
    assert!(
        html.contains("alt=\"Shot\"") && html.contains("alt=\"Mascot\""),
        "{html}"
    );
    assert_eq!(html.matches("<img src=\"data:image/").count(), 2, "{html}");
    assert!(!html.contains("/api/attachments/") && !html.contains("/api/stickers/"));
    s.stop().await;
}

/// Diagrams a caller sent no picture of are drawn by a local browser (#324). Needs a built
/// `web/dist`, and a Chromium on `PATH` or in `OORT_BROWSER_PATH`; skipped without them.
#[tokio::test]
async fn missing_diagrams_are_drawn_by_a_browser() {
    use base64::Engine as _;
    use oort_server::config::ShareBrowser;

    let dist = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../web/dist"));
    let path = std::env::var_os("PATH").unwrap_or_default();
    let browser = std::env::var_os("OORT_BROWSER_PATH")
        .map(PathBuf::from)
        .or_else(|| {
            let found = oort_server::apps_preflight::check("npx", true, &path).unwrap();
            found.chrome.unwrap().path.map(PathBuf::from)
        });
    let Some(browser) = browser.filter(|_| dist.join("mermaid-render.html").is_file()) else {
        eprintln!("skipped: no browser or no web/dist");
        return;
    };

    // Counts how often it is started.
    let ws = workspace();
    let starts = ws.join("starts");
    let browser = if cfg!(unix) {
        let wrapper = ws.join("browser.sh");
        std::fs::write(
            &wrapper,
            format!(
                "#!/bin/sh\necho start >> \"{}\"\nexec \"{}\" \"$@\"\n",
                starts.display(),
                browser.display()
            ),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        wrapper
    } else {
        browser
    };
    let count = || std::fs::read_to_string(&starts).map_or(0, |s| s.lines().count());

    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start_custom(store.clone(), &ws, |r| {
        r.with_share_browser(ShareBrowser::Path(browser), Some(dist))
    })
    .await;
    let svgs = |html: &str| -> Vec<String> {
        html.split("<img src=\"data:image/svg+xml;base64,")
            .skip(1)
            .map(|rest| {
                let data = rest.split('"').next().unwrap();
                let bytes = base64::engine::general_purpose::STANDARD.decode(data);
                String::from_utf8(bytes.unwrap()).unwrap()
            })
            .collect()
    };
    let html = async |source: Value| s.post("/share/html", source).await.text().await.unwrap();

    let md = "```mermaid\ngraph TD\n  A[First]-->B\n```\n\n```mermaid\nnot a diagram\n```\n\n\
              ```mermaid\nsequenceDiagram\n  Ann->>Bob: Hello\n```\n";
    let inline = json!({ "type": "inline", "kind": "markdown", "content": md });
    let page = html(inline.clone()).await;
    let drawn = svgs(&page);
    assert_eq!(drawn.len(), 2, "{page}");
    assert!(drawn[0].contains("First") && drawn[1].contains("Hello"));
    assert!(page.contains("not a diagram"), "its source stands in");
    assert!(!page.contains("<script"));
    if cfg!(unix) {
        assert_eq!(count(), 1, "one browser for all of them");
    }

    // In the look that was asked for.
    let mermaid = |mode: &str| {
        json!({
            "type": "inline", "kind": "mermaid", "content": "graph TD; A-->B",
            "look": { "mode": mode, "theme": "terracotta" }
        })
    };
    let (light, dark) = tokio::join!(html(mermaid("light")), html(mermaid("dark")));
    let (light, dark) = (svgs(&light), svgs(&dark));
    assert_eq!((light.len(), dark.len()), (1, 1));
    assert_ne!(light, dark);

    // A chat, and a link of it.
    let id = s
        .create_with(json!({ "provider_id": "mock", "widgets": false }))
        .await;
    for (seq, m) in (0..).zip([
        Message::user("Draw"),
        Message::assistant("```mermaid\npie\n  \"Cats\": 1\n```"),
    ]) {
        store.append_message(&id, seq, &m, None).await.unwrap();
    }
    let source = json!({ "type": "conversation", "session_id": id });
    let link = s
        .ok("POST", "/shares", Some(json!({ "source": source })))
        .await;
    let origin = s.base.trim_end_matches("/api");
    let linked = reqwest::get(format!("{origin}/s/{}", link["token"].as_str().unwrap()))
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(svgs(&linked).iter().any(|svg| svg.contains("Cats")));

    // Whoever brings the pictures, or says that there is none, needs no browser.
    let before = count();
    let given = "data:image/svg+xml;base64,PHN2Zy8+";
    let mut full = inline;
    full["diagrams"] = json!({
        "graph TD\n  A[First]-->B": given, "not a diagram": "",
        "sequenceDiagram\n  Ann->>Bob: Hello": given
    });
    assert_eq!(html(full).await.matches(given).count(), 2);
    for image in [given, ""] {
        let mut source = mermaid("light");
        source["image"] = json!(image);
        html(source).await;
    }
    assert_eq!(count(), before);
    s.stop().await;
}
