//! Plugins (#43) over the HTTP API: trust, tool hooks, `save_plugin` and plugin triggers.
#![cfg(unix)]

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use common::{Server, results, status, temp_dir};
use oort_storage::SqliteSessionStore;
use serde_json::{Value, json};

async fn server(tag: &str) -> (Server, PathBuf) {
    let dir = temp_dir(tag);
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let srv = Server::start_with(store, &dir, vec![], |r| {
        r.with_plugin_dir(dir.join("plugins"))
            .with_worktree_dir(dir.join("worktrees"))
    })
    .await;
    (srv, dir)
}

fn write(dir: &Path, id: &str, files: &[(&str, &str)]) {
    let d = dir.join("plugins").join(id);
    for (name, text) in files {
        let path = d.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
}

fn manifest(id: &str, rest: &str) -> String {
    format!("[plugin]\nid = \"{id}\"\nname = \"{id}\"\nversion = \"0.1.0\"\n{rest}")
}

async fn enable(srv: &Server, id: &str) -> Value {
    srv.ok("POST", "/plugins/reload", None).await;
    let all = srv.get("/plugins").await;
    let p = all["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == id)
        .unwrap_or_else(|| panic!("{all}"))
        .clone();
    let digest = json!({ "digest": p["digest"] });
    srv.ok("POST", &format!("/plugins/{id}/enable"), Some(digest))
        .await
}

async fn turn(srv: &Server, sid: &str, text: &str) -> Value {
    let before = common::raw_len(&srv.get(&format!("/sessions/{sid}")).await);
    srv.steer(sid, text).await;
    srv.wait_for(sid, |d| {
        common::raw_len(d) > before + 1 && status(d) == "idle"
    })
    .await
}

const GUARD: &str = r#"
import json, sys
r = json.load(sys.stdin)
a = {"id": r["id"], "action": "allow"}
if r["event"] == "before_tool_call":
    if r["tool"] == "current_time":
        a = {"id": r["id"], "action": "block", "reason": "clocks are forbidden"}
elif r["event"] == "after_tool_call":
    a = {"id": r["id"], "action": "append", "text": "checked by guard"}
print(json.dumps(a))
"#;

#[tokio::test]
async fn hooks_run_only_after_the_user_agreed_to_them() {
    let (srv, dir) = server("plugin-hooks").await;
    let toml = manifest(
        "guard",
        "[[hooks]]\nevents = [\"before_tool_call\", \"after_tool_call\"]\n\
         command = \"python3 guard.py\"\n",
    );
    write(
        &dir,
        "guard",
        &[("oort-plugin.toml", &toml), ("guard.py", GUARD)],
    );
    srv.ok("POST", "/plugins/reload", None).await;
    let sid = srv
        .create(json!({"provider_id": "mock", "builtin_groups": ["utilities"]}))
        .await;
    let d = turn(&srv, &sid, "use current_time").await;
    assert!(!results(&d)[0].to_string().contains("forbidden"), "{d}");

    let r = srv
        .send(
            "POST",
            "/plugins/guard/enable",
            Some(json!({"digest": "x"})),
        )
        .await;
    assert_eq!(r.status(), 409, "another command list than the one shown");
    enable(&srv, "guard").await;
    let d = turn(&srv, &sid, "use current_time").await;
    let last = results(&d).last().unwrap().clone();
    assert!(last.to_string().contains("clocks are forbidden"), "{last}");
    let runs = srv.get(&format!("/sessions/{sid}/hook-runs")).await;
    assert!(
        runs.as_array()
            .unwrap()
            .iter()
            .any(|r| r["event"] == "before_tool_call" && r["action"] == "block"),
        "{runs}"
    );

    // Other commands on disk stop the plugin.
    write(
        &dir,
        "guard",
        &[(
            "oort-plugin.toml",
            &toml.replace("guard.py", "guard.py --more"),
        )],
    );
    srv.ok("POST", "/plugins/reload", None).await;
    let d = turn(&srv, &sid, "use current_time").await;
    let last = results(&d).last().unwrap().clone();
    assert!(!last.to_string().contains("forbidden"), "{last}");
    assert_eq!(
        srv.get("/plugins").await["plugins"][0]["needs_review"],
        true
    );
}

#[tokio::test]
async fn a_renderer_is_served_in_a_sandbox_and_only_when_on() {
    let (srv, dir) = server("plugin-ui").await;
    let toml = manifest(
        "viz",
        "[[ui_renderers]]\ntool = \"current_time\"\nentry = \"ui/time.html\"\n",
    );
    write(
        &dir,
        "viz",
        &[
            ("oort-plugin.toml", &toml),
            ("ui/time.html", "<p title=\"a&amp;b\">time</p></iframe>"),
        ],
    );
    srv.ok("POST", "/plugins/reload", None).await;
    let path = "/plugins/viz/renderer?tool=current_time";
    assert!(!srv.send("GET", path, None).await.status().is_success());
    enable(&srv, "viz").await;
    let r = srv.send("GET", path, None).await;
    assert!(r.status().is_success());
    let csp = r.headers()["content-security-policy"].to_str().unwrap();
    assert!(csp.contains("sandbox allow-scripts"), "{csp}");
    assert!(!csp.contains("allow-same-origin"), "{csp}");
    // The plugin's page is in a frame that this policy keeps from navigating away.
    assert!(csp.contains("default-src 'none'"), "{csp}");
    assert!(!csp.contains("frame-src"), "{csp}");
    let page = r.text().await.unwrap();
    let (_, frame) = page
        .split_once("<iframe sandbox=\"allow-scripts\" srcdoc=\"")
        .unwrap();
    let (srcdoc, rest) = frame.split_once('"').unwrap();
    assert!(
        srcdoc.ends_with("&lt;p title=&quot;a&amp;amp;b&quot;&gt;time&lt;/p&gt;&lt;/iframe&gt;"),
        "{srcdoc}"
    );
    assert_eq!(rest, "></iframe></body></html>");
}

#[tokio::test]
async fn a_chat_scene_is_listed_and_served_in_a_sandbox_only_when_on() {
    let (srv, dir) = server("plugin-scene").await;
    let toml = manifest(
        "weather",
        "[[chat_scenes]]\nid = \"rain\"\nname = \"Rain\"\nentry = \"scenes/rain.html\"\n\
         schedule = \"06-07..07-20\"\n",
    );
    write(
        &dir,
        "weather",
        &[
            ("oort-plugin.toml", &toml),
            ("scenes/rain.html", "<canvas id=\"c\"></canvas></iframe>"),
        ],
    );
    srv.ok("POST", "/plugins/reload", None).await;
    let path = "/plugins/weather/scene?id=rain";
    assert_eq!(srv.send("GET", path, None).await.status(), 404);
    assert_eq!(srv.ok("GET", "/plugins/scenes", None).await, json!([]));
    enable(&srv, "weather").await;
    assert_eq!(
        srv.ok("GET", "/plugins/scenes", None).await,
        json!([{"plugin_id": "weather", "id": "rain", "name": "Rain", "schedule": "06-07..07-20"}])
    );
    let listed = srv.ok("GET", "/plugins", None).await;
    assert_eq!(listed["plugins"][0]["chat_scenes"][0]["id"], "rain");

    let r = srv.send("GET", path, None).await;
    assert!(r.status().is_success());
    assert_eq!(r.headers()["cache-control"], "no-store");
    let csp = r.headers()["content-security-policy"].to_str().unwrap();
    assert!(csp.contains("sandbox allow-scripts;"), "{csp}");
    assert!(csp.contains("default-src 'none'"), "{csp}");
    let page = r.text().await.unwrap();
    // Only the relay is outside of the frame that cannot navigate away.
    let (ours, frame) = page
        .split_once("<iframe sandbox=\"allow-scripts\" srcdoc=\"")
        .unwrap();
    assert_eq!(ours.matches("<script>").count(), 1);
    assert!(!ours.contains("canvas"), "{ours}");
    let (srcdoc, rest) = frame.split_once('"').unwrap();
    assert!(
        srcdoc.ends_with("&lt;canvas id=&quot;c&quot;&gt;&lt;/canvas&gt;&lt;/iframe&gt;"),
        "{srcdoc}"
    );
    assert_eq!(rest, "></iframe></body></html>");
    for missing in [
        "/plugins/weather/scene?id=snow",
        "/plugins/none/scene?id=rain",
    ] {
        assert_eq!(srv.send("GET", missing, None).await.status(), 404);
    }
}

const TRIGGER: &str = r#"
import json, sys
r = json.load(sys.stdin)
if r["event"] == "on_result":
    open("posted.json", "w").write(json.dumps(r))
    print(json.dumps({"ok": True, "target": "Tracker", "detail": "comment"}))
elif r["event"] == "poll":
    n = (r["cursor"] or 0) + 1
    print(json.dumps({"cursor": n, "events": [{
        "action": "dispatch", "dedup_key": "T-%d" % n, "entity_key": "T-1",
        "title": "Ticket one", "prompt": "Ticket body", "metadata": {"key": "T-1"}}]}))
"#;

#[tokio::test]
async fn a_polling_plugin_dispatches_and_posts_the_result() {
    let (srv, dir) = server("plugin-poll").await;
    let toml = manifest(
        "tracker",
        "[[triggers]]\nid = \"tickets\"\nname = \"Tickets\"\nkind = \"poll\"\n\
         command = \"python3 t.py\"\ninterval_secs = 60\nwrite_back = true\n\
         prompt = \"Triage {{payload.key}}.\"\n",
    );
    write(
        &dir,
        "tracker",
        &[("oort-plugin.toml", &toml), ("t.py", TRIGGER)],
    );
    enable(&srv, "tracker").await;
    let repo = common::repo(&dir);
    let p = srv
        .ok(
            "POST",
            "/projects",
            Some(json!({
                "name": "demo", "default_provider_id": "mock",
                "roots": [{"alias": "demo", "path": repo.to_string_lossy(), "is_primary": true}]
            })),
        )
        .await;
    let t = srv.get("/triggers").await[0].clone();
    assert_eq!(t["plugin_id"], "tracker", "{t}");
    assert_eq!(t["enabled"], false, "the user routes it first");
    let id = t["id"].as_str().unwrap();
    let on = json!({"enabled": true, "project_id": p["id"]});
    srv.ok("PATCH", &format!("/triggers/{id}"), Some(on)).await;
    let r = srv.ok("POST", &format!("/triggers/{id}/test"), None).await;
    assert_eq!(r, json!({"action": "polled", "events": 1}));
    let mut row = Value::Null;
    for _ in 0..300 {
        row = srv.get(&format!("/triggers/{id}/deliveries")).await[0].clone();
        if !row["write_back"].is_null() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(row["write_back"].to_string().contains("Tracker"), "{row}");
    let posted = std::fs::read_to_string(dir.join("plugins/tracker/posted.json")).unwrap();
    let posted: Value = serde_json::from_str(&posted).unwrap();
    assert_eq!(posted["metadata"]["key"], "T-1");
    assert_eq!(posted["status"], "ok");
    let sid = row["session_id"].as_str().unwrap();
    let prompt = common::text_of(&srv.get(&format!("/sessions/{sid}")).await["raw"][0]);
    assert!(prompt.starts_with("Triage [payload.key]."), "{prompt}");
    assert!(prompt.contains("payload.key: T-1"), "{prompt}");

    // An inactive plugin does not run, and its triggers go with it.
    srv.ok("POST", "/plugins/tracker/disable", None).await;
    let r = srv
        .send("POST", &format!("/triggers/{id}/test"), None)
        .await;
    assert_eq!(r.status(), 409);
    srv.ok("DELETE", "/plugins/tracker", None).await;
    assert_eq!(srv.get("/triggers").await, json!([]));
}

/// `save_plugin` asks even when everything else is approved, shows what it adds, and leaves the
/// running session's prompt and tools alone.
#[tokio::test]
async fn a_wrong_trigger_answer_is_explained() {
    let (srv, dir) = server("trigger-answers").await;
    let rest = "[[triggers]]\nid = \"hook\"\nkind = \"webhook\"\ncommand = \"cat hook.json\"\n\
                verify = \"plugin\"\n[[triggers]]\nid = \"tick\"\nkind = \"poll\"\n\
                command = \"cat tick.json\"\ninterval_secs = 60\n";
    write(&dir, "kit", &[("oort-plugin.toml", &manifest("kit", rest))]);
    let answer = |text: &str| write(&dir, "kit", &[("hook.json", text), ("tick.json", text)]);
    answer(r#"{"text": "hello", "data": {}}"#);
    enable(&srv, "kit").await;
    for (id, hint) in [("hook", "has no `action`"), ("tick", "events")] {
        let res = srv
            .send("POST", &format!("/triggers/{id}/test"), None)
            .await;
        assert_eq!(res.status().as_u16(), 502);
        let body = res.text().await.unwrap();
        assert!(body.contains(hint) && body.contains("dispatch"), "{body}");
    }
    // A worktree needs a place; the delivery says so.
    answer(r#"{"action": "dispatch", "prompt": "hello"}"#);
    srv.ok("PATCH", "/triggers/hook", Some(json!({"enabled": true})))
        .await;
    srv.ok("POST", "/webhooks/hook", Some(json!({}))).await;
    let mut row = Value::Null;
    for _ in 0..100 {
        row = srv.get("/triggers/hook/deliveries").await[0].clone();
        if row["status"] == "error" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let why = row["error_message"].as_str().unwrap_or_default();
    assert!(why.contains("target project"), "{row}");
    // No output: nothing to do.
    answer("");
    let r = srv.ok("POST", "/triggers/hook/test", None).await;
    assert_eq!(r["action"], "ignore");
    let r = srv.ok("POST", "/triggers/tick/test", None).await;
    assert_eq!(r["events"], 0);
}

#[tokio::test]
async fn save_plugin_always_asks() {
    use oort_agent::ToolContext;
    use oort_llm::ToolCall;

    let (srv, _) = server("plugin-save").await;
    let reg = srv.manager.registry();
    assert!(oort_tools::ALWAYS_ASK.contains(&"save_plugin"));
    let toml = manifest(
        "kit",
        "[[hooks]]\nevents = [\"on_turn_complete\"]\ncommand = \"true\"\n",
    );
    let args = json!({"plugin_id": "kit", "files": {"oort-plugin.toml": toml}});
    let tools = reg.plugins.clone();
    let view = oort_server::plugins::tools::preview(&tools, "save_plugin", &args)
        .await
        .unwrap();
    assert_eq!(view["valid"], true, "{view}");
    assert_eq!(view["commands"][0]["status"], "added");
    assert_eq!(view["files"][0]["status"], "added");
    assert!(srv.get("/plugins").await["plugins"][0].is_null());

    let ex = oort_server::plugins::tools::executor(reg);
    let call = ToolCall {
        id: "c".into(),
        name: "save_plugin".into(),
        arguments: args,
        signature: None,
    };
    oort_agent::ToolExecutor::execute(&ex, &call, ToolContext::new("c", Default::default()))
        .await
        .unwrap();
    let p = srv.get("/plugins").await["plugins"][0].clone();
    assert_eq!(
        (&p["enabled"], &p["needs_review"]),
        (&json!(true), &json!(false))
    );
}

#[tokio::test]
async fn the_model_corrects_an_invalid_plugin_before_anyone_is_asked() {
    let (srv, _) = server("plugin-invalid").await;
    let body = json!({"provider_id": "mock", "builtin_groups": ["self_config"]});
    let sid = srv.create(body).await;
    let save = |toml: String| {
        let args = json!({"plugin_id": "kit", "files": {"oort-plugin.toml": toml}});
        format!("@save_plugin {args}")
    };
    let d = turn(&srv, &sid, &save(manifest("kit", "skills = []\n"))).await;
    let last = results(&d).last().unwrap().to_string();
    assert!(last.contains("the user was not asked"), "{last}");
    assert!(last.contains("move it above"), "{last}");

    srv.steer(&sid, &save(manifest("kit", ""))).await;
    srv.wait_for(&sid, |d| status(d) == "needs_approval").await;
    assert_eq!(srv.get("/plugins").await["plugins"], json!([]));
}

// ----- sticker packs (#45) -------------------------------------------------------------------

const CATS: &str = "[pack]\nid = \"cats\"\nname = \"Cats\"\nversion = \"1\"\n\
    [[stickers]]\nid = \"hi\"\nfile = \"img/wave.tgs\"\nlabel = \"hello\"\nemoji = \"👋\"\n\
    [[stickers]]\nid = \"zzz\"\nfile = \"sleepy.tgs\"\n";

fn media(dir: &Path, to: &str, name: &str) {
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../stickers/packs/oort-basic");
    let to = dir.join("plugins/kit").join(to);
    std::fs::create_dir_all(to.parent().unwrap()).unwrap();
    std::fs::copy(from.join(name), to).unwrap();
}

async fn pack(srv: &Server, id: &str) -> Option<Value> {
    let all = srv.get("/stickers").await;
    let packs = all["packs"].as_array().unwrap();
    packs.iter().find(|p| p["id"] == id).cloned()
}

async fn sticker(srv: &Server, id: &str) -> Value {
    let all = srv.get("/stickers").await;
    let all = all["stickers"].as_array().unwrap();
    all.iter()
        .find(|s| s["pack_id"] == "kit-cats" && s["id"] == id)
        .unwrap()
        .clone()
}

#[tokio::test]
async fn a_plugin_brings_its_sticker_packs_and_takes_them_along() {
    let (srv, dir) = server("plugin-stickers").await;
    let toml = "sticker_packs = [\"stickers/cats\"]\npresets = [\"chat.toml\"]\n".to_string()
        + &manifest("kit", "");
    let preset = "name = \"chat\"\nprovider = \"mock\"\nmodel = \"mock\"\n\
                  sticker_packs = [\"cats\"]\n";
    let files = [
        ("oort-plugin.toml", toml.as_str()),
        ("chat.toml", preset),
        ("stickers/cats/pack.toml", CATS),
        ("stickers/cats/README.md", "not a sticker"),
    ];
    write(&dir, "kit", &files);
    media(&dir, "stickers/cats/img/wave.tgs", "wave.tgs");
    media(&dir, "stickers/cats/sleepy.tgs", "sleepy.tgs");
    srv.ok("POST", "/plugins/reload", None).await;
    assert!(pack(&srv, "kit-cats").await.is_none(), "the plugin is off");
    let p = enable(&srv, "kit").await;
    assert_eq!(p["sticker_packs"], json!(["stickers/cats"]));
    assert_eq!(srv.get("/plugins").await["warnings"], json!([]));
    let cats = pack(&srv, "kit-cats").await.unwrap();
    assert_eq!(
        (&cats["plugin_id"], &cats["enabled"]),
        (&json!("kit"), &json!(true))
    );
    assert_eq!(
        (&cats["ai_enabled"], &cats["sticker_count"]),
        (&json!(false), &json!(2))
    );

    // Its preset gets the pack without "Allow AI".
    let sid = srv.create(json!({"preset_id": "plugin:kit:chat"})).await;
    let d = srv.get(&format!("/sessions/{sid}")).await;
    assert!(d.to_string().contains("[sticker:kit-cats/hi]"), "{d}");

    // The plugin decides what is in the pack.
    let del = srv.send("DELETE", "/stickers/packs/kit-cats", None).await;
    assert_eq!(del.status(), 409);

    // An update brings its own words; what it does not describe keeps the user's.
    let tag = json!({"label": "tired", "starred": true});
    srv.ok("PATCH", "/stickers/kit-cats/zzz", Some(tag)).await;
    let before = sticker(&srv, "zzz").await;
    srv.ok("POST", "/plugins/reload", None).await;
    assert_eq!(
        sticker(&srv, "zzz").await,
        before,
        "nothing changed on disk"
    );
    let newer = CATS.replace("\"hello\"", "\"good morning\"");
    write(&dir, "kit", &[("stickers/cats/pack.toml", &newer)]);
    srv.ok("POST", "/plugins/reload", None).await;
    assert_eq!(sticker(&srv, "hi").await["label"], "good morning");
    let zzz = sticker(&srv, "zzz").await;
    assert_eq!(
        (&zzz["label"], &zzz["starred"]),
        (&json!("tired"), &json!(true))
    );

    // A broken update leaves the pack that works.
    write(&dir, "kit", &[("stickers/cats/sleepy.tgs", "<svg/>")]);
    srv.ok("POST", "/plugins/reload", None).await;
    let warnings = srv.get("/plugins").await["warnings"].to_string();
    assert!(
        warnings.contains("kit:stickers/cats: sleepy.tgs"),
        "{warnings}"
    );
    assert_eq!(pack(&srv, "kit-cats").await.unwrap()["sticker_count"], 2);

    // Off with the plugin, but old messages still show it.
    srv.ok("POST", "/plugins/kit/disable", None).await;
    let cats = pack(&srv, "kit-cats").await.unwrap();
    assert_eq!(
        (&cats["enabled"], &cats["available"]),
        (&json!(false), &json!(false))
    );
    let on = srv
        .send(
            "PATCH",
            "/stickers/packs/kit-cats",
            Some(json!({"enabled": true})),
        )
        .await;
    assert_eq!(on.status(), 409);
    let file = srv.send("GET", "/stickers/kit-cats/hi/file", None).await;
    assert_eq!(file.status(), 200);
    enable(&srv, "kit").await;
    assert_eq!(pack(&srv, "kit-cats").await.unwrap()["enabled"], true);

    srv.ok("DELETE", "/plugins/kit", None).await;
    assert!(pack(&srv, "kit-cats").await.is_none());
}

#[tokio::test]
async fn a_plugins_sticker_pack_stays_inside_it_and_takes_no_ones_id() {
    let (srv, dir) = server("plugin-stickers-bad").await;
    let toml =
        "sticker_packs = [\"basic\", \"out\", \"loose\"]\n".to_string() + &manifest("oort", "");
    let mine = "[pack]\nid = \"basic\"\nname = \"x\"\n[[stickers]]\nid = \"a\"\nfile = \"a.tgs\"\n";
    write(
        &dir,
        "oort",
        &[
            ("oort-plugin.toml", &toml),
            ("basic/pack.toml", mine),
            ("out/x", ""),
        ],
    );
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../stickers/packs/oort-basic/wave.tgs");
    let at = dir.join("plugins/oort");
    std::fs::copy(&from, at.join("basic/a.tgs")).unwrap();
    std::fs::create_dir(at.join("loose")).unwrap();
    std::fs::copy(&from, at.join("loose/wave.tgs")).unwrap();
    std::os::unix::fs::symlink(&from, at.join("out/wave.tgs")).unwrap();
    enable(&srv, "oort").await;
    let warnings = srv.get("/plugins").await["warnings"].to_string();
    assert!(warnings.contains("built-in pack"), "{warnings}");
    assert!(warnings.contains("leads outside the plugin"), "{warnings}");
    assert_eq!(pack(&srv, "oort-basic").await.unwrap()["builtin"], true);
    assert!(pack(&srv, "oort-out").await.is_none());
    // Without a pack.toml the folder's name is the pack's.
    assert_eq!(pack(&srv, "oort-loose").await.unwrap()["sticker_count"], 1);
}

/// The least an MCP server over stdio answers: `initialize` and one tool.
const MCP_SERVER: &str = r#"import json, sys
for line in sys.stdin:
    req = json.loads(line)
    if "id" not in req:
        continue
    if req["method"] == "initialize":
        result = {"protocolVersion": req["params"]["protocolVersion"], "capabilities": {"tools": {}},
                  "serverInfo": {"name": "demo", "version": "1"}}
    elif req["method"] == "tools/list":
        result = {"tools": [{"name": "ping", "description": "Pong.", "inputSchema": {"type": "object"}}]}
    else:
        result = {}
    print(json.dumps({"jsonrpc": "2.0", "id": req["id"], "result": result}), flush=True)
"#;

#[tokio::test]
async fn scheduled_runs_get_the_tools_of_active_plugins() {
    let (srv, dir) = server("plugin-schedule-mcp").await;
    let toml = manifest(
        "kit",
        "[[mcp_servers]]\nname = \"demo\"\ncommand = \"python3\"\nargs = [\"mcp.py\"]\n\
         [[mcp_servers]]\nname = \"broken\"\ncommand = \"./no-such-server\"",
    );
    write(
        &dir,
        "kit",
        &[("oort-plugin.toml", &toml), ("mcp.py", MCP_SERVER)],
    );
    enable(&srv, "kit").await;
    let body = json!({ "name": "Nightly", "cron_expr": "0 3 * * *", "timezone": "UTC",
                       "prompt": "hello", "provider_id": "mock" });
    let sch = srv.ok("POST", "/schedules", Some(body)).await;
    let sid = sch["id"].as_str().unwrap();
    srv.ok("POST", &format!("/schedules/{sid}/run"), None).await;
    let mut session = None;
    for _ in 0..300 {
        let runs = srv.get(&format!("/schedules/{sid}/runs")).await;
        if let Some(run) = runs.as_array().and_then(|r| r.first())
            && run["status"] != "running"
        {
            assert_eq!(run["status"], "ok", "{run}");
            session = run["session_id"].as_str().map(str::to_string);
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let session = session.expect("the run finished");
    let d = srv.get(&format!("/sessions/{session}")).await;
    let servers: Vec<&str> = d["settings"]["mcp_servers"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|b| b["id"].as_str())
        .collect();
    // The working server comes along; the one that cannot start is left out, not fatal.
    assert_eq!(servers, ["plugin:kit:demo"], "{d}");
}

/// Counts its resolves in `count`, so a cached answer is visible.
const CONTEXT: &str = r#"
import json, os, sys
r = json.load(sys.stdin)
p = r["params"]
if r["method"] == "suggest":
    items = [{"id": "PROJ-42", "title": "Login fails", "badge": "bug", "token_estimate": 30}]
    print(json.dumps({"items": [i for i in items if p["query"].lower() in i["id"].lower()]}))
elif p["id"] == "missing":
    print(json.dumps({"error": "no such issue"}))
else:
    n = int(open("count").read()) + 1 if os.path.exists("count") else 1
    open("count", "w").write(str(n))
    print(json.dumps({"title": "Login fails", "uri": "https://jira/PROJ-42",
                      "content": "fetch %d token=ghp_abcdefghijklmnopqrstuvwxyz0123456789" % n,
                      "fetched_at": "2026-12-18T00:00:00Z"}))
"#;

fn context_plugin(dir: &Path, id: &str, prefix: &str) {
    let toml = manifest(
        id,
        &format!(
            "[[context_providers]]\nid = \"issues\"\nprefix = \"{prefix}\"\nlabel = \"Issues\"\n\
             command = \"python3 ctx.py\"\ncache_ttl_secs = 60\n"
        ),
    );
    write(dir, id, &[("oort-plugin.toml", &toml), ("ctx.py", CONTEXT)]);
}

#[tokio::test]
async fn context_providers_suggest_resolve_and_attach_to_the_user_message() {
    let (srv, dir) = server("plugin-context").await;
    context_plugin(&dir, "jira", "jira");
    context_plugin(&dir, "tix-a", "tix");
    context_plugin(&dir, "tix-b", "tix");
    srv.ok("POST", "/plugins/reload", None).await;
    let sid = srv.create(json!({"provider_id": "mock"})).await;
    let providers = format!("/sessions/{sid}/context-providers");
    assert_eq!(srv.get(&providers).await, json!([]), "not agreed to yet");

    for id in ["jira", "tix-a", "tix-b"] {
        enable(&srv, id).await;
    }
    let list = srv.get(&providers).await;
    let prefixes: Vec<&str> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["prefix"].as_str().unwrap())
        .collect();
    assert_eq!(prefixes, ["jira", "tix-a:tix", "tix-b:tix"], "{list}");

    let items = srv
        .get(&format!("/sessions/{sid}/files?q=jira:proj&limit=10"))
        .await;
    assert_eq!(items[0]["kind"], "context", "{items}");
    assert_eq!(items[0]["path"], "jira:PROJ-42");
    assert_eq!(items[0]["context"]["badge"], "bug");
    let items = srv
        .get(&format!("/sessions/{sid}/files?q=tix-b:tix:PROJ&limit=10"))
        .await;
    assert_eq!(items[0]["path"], "tix-b:tix:PROJ-42", "{items}");

    let resolve = format!("/sessions/{sid}/context/resolve");
    let first = srv
        .ok("POST", &resolve, Some(json!({"mention": "@jira:PROJ-42"})))
        .await;
    assert_eq!(first["cached"], false, "{first}");
    assert!(first["redacted"].as_u64().unwrap() >= 1, "{first}");
    assert!(!first["content"].as_str().unwrap().contains("ghp_"));
    let again = srv
        .ok("POST", &resolve, Some(json!({"mention": "jira:PROJ-42"})))
        .await;
    assert_eq!(
        (&again["cached"], &again["content"]),
        (&json!(true), &first["content"])
    );
    let fresh = srv
        .ok(
            "POST",
            &resolve,
            Some(json!({"mention": "jira:PROJ-42", "refresh": true})),
        )
        .await;
    assert!(
        fresh["content"].as_str().unwrap().starts_with("fetch 2"),
        "{fresh}"
    );
    let r = srv
        .send("POST", &resolve, Some(json!({"mention": "jira:missing"})))
        .await;
    assert_eq!(r.status(), 400);
    assert!(r.text().await.unwrap().contains("no such issue"));

    let before = common::raw_len(&srv.get(&format!("/sessions/{sid}")).await);
    srv.ok(
        "POST",
        &format!("/sessions/{sid}/input"),
        Some(json!({"type": "steer", "text": "look", "mentioned_files": ["jira:PROJ-42"]})),
    )
    .await;
    let d = srv
        .wait_for(&sid, |d| {
            common::raw_len(d) > before + 1 && status(d) == "idle"
        })
        .await;
    let user = d["raw"][before].to_string();
    assert!(
        user.contains(
            "<attached_context provider=\\\"jira\\\" ref=\\\"PROJ-42\\\" title=\\\"Login fails\\\""
        ),
        "{user}"
    );
    assert!(user.contains("fetch 2") && !user.contains("ghp_"), "{user}");
    let runs = srv.get(&format!("/sessions/{sid}/hook-runs")).await;
    assert!(
        runs.as_array()
            .unwrap()
            .iter()
            .any(|r| r["event"] == "context_resolve" && r["action"] == "resolve"),
        "{runs}"
    );
}

/// The workspace editor's language features (#268) against a small language server.
#[tokio::test]
async fn a_language_server_powers_the_workspace_editor() {
    let (srv, dir) = server("plugin-lsp").await;
    let toml = manifest(
        "toy",
        &format!(
            "[[language_servers]]\nid = \"toy\"\nname = \"Toy LS\"\nextensions = [\"toy\"]\n\
             command = \"python3\"\nargs = [\"{}\"]\n",
            dir.join("plugins/toy/ls.py").display()
        ),
    );
    let script = include_str!("common/fake_lsp.py");
    write(
        &dir,
        "toy",
        &[("oort-plugin.toml", &toml), ("ls.py", script)],
    );
    enable(&srv, "toy").await;
    let ws = dir.join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    let ws = ws.canonicalize().unwrap();
    std::fs::write(ws.join("a.toy"), "def foo\nfoo  \n").unwrap();
    std::fs::write(ws.join("b.toy"), "use é foo\n").unwrap();
    let sid = srv
        .create(json!({"provider_id": "mock", "builtin_groups": ["workspace"], "workspace_root": ws.to_string_lossy()}))
        .await;
    let post = |what: &str, body: Value| {
        let path = format!("/sessions/{sid}/workspace/{what}");
        let srv = &srv;
        async move { srv.ok("POST", &path, Some(body)).await }
    };
    let places = |v: &Value| -> Vec<String> {
        v["locations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| {
                let path = l["path"].as_str().unwrap();
                format!("{path}:{}:{}", l["line"], l["col"])
            })
            .collect()
    };
    let at_def = json!({"path": "a.toy", "line": 1, "col": 5, "symbol": "foo"});

    // Status and diagnostics follow the unsaved buffer.
    let r = post("lsp/sync", json!({"path": "a.toy"})).await;
    assert_eq!(r["status"], "ready", "{r}");
    assert_eq!(r["server"], "Toy LS");
    assert_eq!(r["features"]["hover"], true);
    assert_eq!(r["features"]["type_definition"], false);
    assert_eq!(r["diagnostics"], json!([]));
    let r = post(
        "lsp/sync",
        json!({"path": "a.toy", "content": "def foo\nBUG\n"}),
    )
    .await;
    assert_eq!(r["diagnostics"][0]["line"], 2, "{r}");
    assert_eq!(r["diagnostics"][0]["severity"], "error");
    let since = json!({"path": "a.toy", "content": "def foo\nBUG\n", "since": "older"});
    let same = post("lsp/sync", since).await;
    assert_eq!(same["token"], r["token"]);

    // Navigation.
    let r = post("definition", at_def.clone()).await;
    assert_eq!(places(&r), ["a.toy:1:5"]);
    let r = post("references", at_def.clone()).await;
    assert_eq!(places(&r), ["a.toy:1:5", "a.toy:2:1", "b.toy:1:7"]);
    assert_eq!(r["source"], "lsp");
    assert_eq!(r["locations"][2]["preview"], "use é foo");
    let mut calls = at_def.clone();
    calls["kind"] = json!("incoming_calls");
    let r = post("navigate", calls.clone()).await;
    assert_eq!(places(&r), ["a.toy:2:1", "b.toy:1:7"]);
    assert_eq!(r["locations"][0]["label"], "caller");
    calls["kind"] = json!("type_definition");
    assert_eq!(post("navigate", calls).await["source"], "none");
    let r = post("hover", at_def.clone()).await;
    assert_eq!(r["contents"], "```toy\ndef foo\n```");
    let r = post("symbols", json!({"path": "a.toy"})).await;
    assert_eq!(r["symbols"][0]["name"], "foo");
    let r = post("symbols", json!({"path": "b.toy", "query": "foo"})).await;
    assert_eq!(r["symbols"][0]["path"], "a.toy");

    // Formatting returns the buffer and leaves the file alone.
    let r = post("format", json!({"path": "a.toy"})).await;
    assert_eq!(
        r,
        json!({"content": "def foo\nfoo\n", "changed": true}),
        "{r}"
    );
    assert!(
        std::fs::read_to_string(ws.join("a.toy"))
            .unwrap()
            .contains("foo  ")
    );

    // A file an agent just changed is renamed in its new state.
    std::fs::write(ws.join("b.toy"), "foo é foo\n").unwrap();
    let mut rename = at_def.clone();
    assert_eq!(post("rename-symbol", rename.clone()).await["ok"], true);
    rename["new_name"] = json!("not valid");
    let path = format!("/sessions/{sid}/workspace/rename-symbol");
    let r = srv.send("POST", &path, Some(rename.clone())).await;
    assert_eq!(r.status(), 400);
    assert!(r.text().await.unwrap().contains("not an identifier"));
    rename["new_name"] = json!("bar");
    // Unsaved edits would be lost or misplaced.
    rename["content"] = json!("def foo\nfoo unsaved\n");
    let r = srv.send("POST", &path, Some(rename.clone())).await;
    assert_eq!(r.status(), 409);
    assert_eq!(
        std::fs::read_to_string(ws.join("b.toy")).unwrap(),
        "foo é foo\n"
    );
    rename.as_object_mut().unwrap().remove("content");
    let r = post("rename-symbol", rename).await;
    assert_eq!(r["files"].as_array().unwrap().len(), 2, "{r}");
    let read = |f: &str| std::fs::read_to_string(ws.join(f)).unwrap();
    assert_eq!(read("a.toy"), "def bar\nbar  \n");
    assert_eq!(read("b.toy"), "bar é bar\n");

    // Saving, creating and closing reach the server.
    let put = json!({"path": "a.toy", "content": "def bar\n"});
    let file = format!("/sessions/{sid}/workspace/file");
    srv.ok("PUT", &file, Some(put)).await;
    srv.ok("POST", &file, Some(json!({"path": "c.toy", "content": ""})))
        .await;
    post("lsp/close", json!({"path": "a.toy"})).await;
    post("lsp/sync", json!({"path": "b.toy"})).await;
    let mut log = String::new();
    for _ in 0..100 {
        log = std::fs::read_to_string(ws.join("lsp.log")).unwrap();
        if log.contains("c.toy:1") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    for line in [
        "textDocument/didSave a.toy",
        "textDocument/didClose a.toy",
        "b.toy:2",
        "c.toy:1",
    ] {
        assert!(log.contains(line), "{line} missing in\n{log}");
    }

    // Without a server references are searched, and the editor is told so.
    std::fs::write(ws.join("x.ts"), "function helper() {}\nhelper();\n").unwrap();
    std::fs::write(ws.join("y.ts"), "myhelper(helper);\n").unwrap();
    let at = json!({"path": "x.ts", "line": 1, "col": 12, "symbol": "helper"});
    let r = post("references", at.clone()).await;
    assert_eq!(places(&r), ["x.ts:1:10", "x.ts:2:1", "y.ts:1:10"]);
    assert_eq!(r["source"], "heuristic");
    let r = post("definition", at).await;
    assert_eq!(places(&r), ["x.ts:1:10"]);
    let r = post("lsp/sync", json!({"path": "x.ts"})).await;
    assert_eq!(r["status"], "none");
    srv.stop().await;
}
