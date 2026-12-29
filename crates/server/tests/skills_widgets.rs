//! Skills (progressive disclosure) and Intelligent UI widgets, end to end.

mod common;

use std::sync::Arc;

use common::*;
use oort_storage::SqliteSessionStore;
use serde_json::{Value, json};

fn write_skill(dir: &std::path::Path, name: &str, text: &str) {
    std::fs::create_dir_all(dir.join(name)).unwrap();
    std::fs::write(dir.join(name).join("SKILL.md"), text).unwrap();
}

#[tokio::test]
async fn skills_crud_reload_and_file_skills_are_read_only() {
    let skills_dir = temp_dir("skills-a");
    write_skill(
        &skills_dir,
        "code-review",
        "---\nname: code-review\ndescription: Review a diff carefully\nallowed_tools: [read_file]\ntags: [dev]\n---\n# Steps\n1. Read every hunk.",
    );
    write_skill(&skills_dir, "broken", "no frontmatter here");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &temp_dir("ws-a"), vec![skills_dir.clone()]).await;

    let list = s.get("/skills").await;
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["id"], "file:code-review");
    assert_eq!(list[0]["editable"], false);
    assert_eq!(list[0]["source"]["kind"], "file");
    assert_eq!(list[0]["allowed_tools"], json!(["read_file"]));

    // File skills: edit the file instead.
    let r = s
        .send(
            "PUT",
            "/skills/file:code-review",
            Some(json!({ "body": "x" })),
        )
        .await;
    assert_eq!(r.status(), 409);
    assert_eq!(
        s.send("DELETE", "/skills/file:code-review", None)
            .await
            .status(),
        409
    );

    // DB skills: create / validate / update / delete.
    let k = s
        .ok("POST", "/skills", Some(json!({ "name": "release-notes", "description": "Write release notes", "body": "Use bullet points." })))
        .await;
    let kid = k["id"].as_str().unwrap().to_string();
    assert_eq!(k["editable"], true);
    for bad in [
        json!({ "name": "Bad Name", "description": "d" }),
        json!({ "name": "x" }),
    ] {
        assert_eq!(s.send("POST", "/skills", Some(bad)).await.status(), 400);
    }
    assert_eq!(
        s.send(
            "POST",
            "/skills",
            Some(json!({ "name": "release-notes", "description": "dup" }))
        )
        .await
        .status(),
        409
    );
    let k = s
        .ok(
            "PUT",
            &format!("/skills/{kid}"),
            Some(json!({ "body": "Use numbered points." })),
        )
        .await;
    assert_eq!(k["body"], "Use numbered points.");
    assert_eq!(k["description"], "Write release notes");

    // Reload picks up new files and reports broken ones.
    write_skill(
        &skills_dir,
        "triage",
        "---\ndescription: Triage an incident\n---\nCheck dashboards.",
    );
    let r = s.ok("POST", "/skills/reload", None).await;
    assert_eq!(r["file_skills"], 2);
    assert_eq!(r["warnings"].as_array().unwrap().len(), 1, "{r}");
    assert_eq!(s.get("/skills").await.as_array().unwrap().len(), 3);

    s.ok("DELETE", &format!("/skills/{kid}"), None).await;
    assert_eq!(s.get("/skills").await.as_array().unwrap().len(), 2);
    s.stop().await;
}

#[tokio::test]
async fn skills_are_disclosed_progressively_without_touching_the_prefix() {
    let skills_dir = temp_dir("skills-b");
    write_skill(
        &skills_dir,
        "zeta-guide",
        "---\ndescription: Last alphabetically\n---\nZETA BODY",
    );
    write_skill(
        &skills_dir,
        "code-review",
        "---\ndescription: Review a diff\n---\nREVIEW BODY: read every hunk.",
    );
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &temp_dir("ws-b"), vec![skills_dir]).await;
    let db = s
        .ok("POST", "/skills", Some(json!({ "name": "alpha-db", "description": "From the database", "body": "ALPHA BODY" })))
        .await;

    let preset = s
        .ok(
            "POST",
            "/presets",
            Some(json!({
                "name": "with skills", "provider_id": "mock", "system_prompt": "Base prompt.",
                "builtin_tools": false,
                "skill_ids": ["file:zeta-guide", db["id"], "file:code-review"]
            })),
        )
        .await;
    assert_eq!(
        s.send(
            "POST",
            "/presets",
            Some(json!({ "name": "bad", "provider_id": "mock", "skill_ids": ["file:nope"] }))
        )
        .await
        .status(),
        400
    );
    let id = s
        .create(json!({ "preset_id": preset["id"], "widgets": false }))
        .await;
    let d = s.get(&format!("/sessions/{id}")).await;

    // Frozen prefix: the index (names + descriptions, sorted) only — never a body.
    let sp = d["system_prompt"].as_str().unwrap();
    assert!(sp.starts_with("Base prompt.\n\n<available_skills>"), "{sp}");
    let (a, c, z) = (
        sp.find("- alpha-db:").unwrap(),
        sp.find("- code-review:").unwrap(),
        sp.find("- zeta-guide:").unwrap(),
    );
    assert!(a < c && c < z, "sorted by name");
    assert!(!sp.contains("BODY"));
    assert_eq!(
        tool_names(&d),
        [
            "call_mcp_tool",
            "channel_react",
            "list_library_notebooks",
            "load_skill",
            "read_library_item",
            "read_tool_output",
            "save_library_item",
            "search_library",
            "search_mcp_tools",
            "search_skills"
        ]
    );
    // `load_skill` takes any name: it resolves against the live registry (#147).
    let load = d["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "load_skill")
        .unwrap();
    assert!(
        load["parameters"]["properties"]["name"]
            .get("enum")
            .is_none()
    );
    assert_eq!(d["settings"]["skills"].as_array().unwrap().len(), 3);

    // Turn 1: plain. Turn 2: load_skill → body arrives as a tool result.
    s.steer(&id, "hello").await;
    s.wait_for(&id, |d| status(d) == "idle" && raw_len(d) == 2)
        .await;
    s.steer(&id, "please use skill:code-review").await;
    let d = s
        .wait_for(&id, |d| status(d) == "idle" && raw_len(d) == 6)
        .await;
    let r = &results(&d)[0];
    assert_eq!(r["is_error"], false);
    assert!(
        r["content"].as_str().unwrap().contains("REVIEW BODY"),
        "{r}"
    );

    // Turn 3: `/name` appends the body at the tail as a user message.
    s.steer(&id, "/zeta-guide do it now").await;
    let d = s
        .wait_for(&id, |d| status(d) == "idle" && raw_len(d) == 8)
        .await;
    let user = d["raw"][6]["content"][0]["text"].as_str().unwrap();
    assert!(
        user.starts_with("<active_skill name=\"zeta-guide\">")
            && user.contains("ZETA BODY")
            && user.contains("Arguments: do it now"),
        "{user}"
    );
    assert_eq!(
        s.send(
            "POST",
            &format!("/sessions/{id}/input"),
            Some(json!({ "type": "steer", "text": "/no-such-skill hi" }))
        )
        .await
        .status(),
        400
    );

    // The system prompt and tool catalog never changed: identical prefix hashes on every call.
    assert_eq!(d["system_prompt"], sp);
    let turns = d["usage"]["per_turn"].as_array().unwrap();
    assert!(turns.len() >= 4);
    for t in turns {
        assert_eq!(
            t["request"]["hash"]["system"],
            turns[0]["request"]["hash"]["system"]
        );
        assert_eq!(
            t["request"]["hash"]["tools"],
            turns[0]["request"]["hash"]["tools"]
        );
    }
    assert!(turns.last().unwrap()["cache_hit_rate"].as_f64().unwrap() > 0.5);

    // Editing a skill later changes what load_skill returns, never the frozen index.
    let db_id = db["id"].as_str().unwrap();
    s.ok(
        "PUT",
        &format!("/skills/{db_id}"),
        Some(json!({ "description": "CHANGED", "body": "NEW ALPHA" })),
    )
    .await;
    s.steer(&id, "skill:alpha-db").await;
    let d = s
        .wait_for(&id, |d| status(d) == "idle" && raw_len(d) == 12)
        .await;
    assert_eq!(d["system_prompt"], sp, "index frozen");
    assert!(
        results(&d).last().unwrap()["content"]
            .as_str()
            .unwrap()
            .contains("NEW ALPHA")
    );

    // `/compact` is a command, not a message.
    s.steer(&id, "/compact").await;
    s.wait_for(&id, |d| !d["checkpoints"].as_array().unwrap().is_empty())
        .await;
    s.stop().await;
}

fn widget_calls(d: &Value) -> Vec<Value> {
    d["raw"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|m| m["content"].as_array().unwrap().clone())
        .filter(|p| p["kind"] == "tool_call" && p["name"] == "render_widget")
        .collect()
}

#[tokio::test]
async fn widgets_render_persist_and_feed_back_through_the_tail() {
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let ws = temp_dir("ws-c");
    let s = Server::start(store.clone(), &ws, vec![]).await;
    let id = s
        .create(json!({ "provider_id": "mock", "builtin_tools": false }))
        .await;
    assert_eq!(
        tool_names(&s.get(&format!("/sessions/{id}")).await),
        [
            "read_canvas",
            "read_tool_output",
            "render_canvas",
            "render_widget"
        ]
    );

    let events = reqwest::get(format!("{}/sessions/{id}/events", s.base))
        .await
        .unwrap();
    s.steer(&id, "show widget:metrics_chart and widget:interactive_form")
        .await;
    let ev = read_sse(events, |ev| {
        ev.iter().filter(|e| e["kind"] == "widget").count() >= 2
    })
    .await;
    let w: Vec<&Value> = ev.iter().filter(|e| e["kind"] == "widget").collect();
    assert_eq!(w[0]["widget"]["widget_type"], "metrics_chart");
    assert_eq!(w[1]["widget"]["widget_type"], "interactive_form");
    let form_id = w[1]["call_id"].as_str().unwrap().to_string();

    let d = s
        .wait_for(&id, |d| status(d) == "idle" && raw_len(d) == 5)
        .await;
    let rs = results(&d);
    assert!(rs.iter().all(|r| r["is_error"] == false), "{rs:?}");
    assert!(
        rs[1]["content"]
            .as_str()
            .unwrap()
            .contains(&format!("[widget_response id={form_id}"))
    );

    // A form submission is an ordinary appended user message.
    let reply = format!(
        "[widget_response id={form_id} type=interactive_form]\n{{\"city\":\"Kyoto\",\"days\":3}}"
    );
    s.steer(&id, &reply).await;
    let d = s
        .wait_for(&id, |d| status(d) == "idle" && raw_len(d) == 7)
        .await;
    assert_eq!(d["raw"][5]["content"][0]["text"], reply.as_str());

    // Resubmitting / interacting with the same widget id appends another response.
    let reply2 = format!(
        "[widget_response id={form_id} type=interactive_form]\n{{\"city\":\"Osaka\",\"days\":5}}"
    );
    s.steer(&id, &reply2).await;
    let d = s
        .wait_for(&id, |d| status(d) == "idle" && raw_len(d) == 9)
        .await;
    assert_eq!(d["raw"][7]["content"][0]["text"], reply2.as_str());

    // Invalid payloads come back to the model as errors it can fix.
    s.steer(&id, "widget:pie_chart").await;
    let d = s
        .wait_for(&id, |d| status(d) == "idle" && raw_len(d) == 13)
        .await;
    let last = results(&d).last().unwrap().clone();
    assert_eq!(last["is_error"], true);
    assert!(
        last["content"]
            .as_str()
            .unwrap()
            .contains("unknown widget_type")
    );

    // Restart: widgets are restored from the history exactly as declared.
    let before = widget_calls(&d);
    s.stop().await;
    let s = Server::start(store, &ws, vec![]).await;
    let d = s.get(&format!("/sessions/{id}")).await;
    assert_eq!(widget_calls(&d), before);
    assert_eq!(
        widget_calls(&d)[0]["arguments"]["data"]["kpis"][0]["label"],
        "Requests"
    );
    s.stop().await;
}

#[tokio::test]
async fn approval_diff_always_asks_and_maps_to_approval() {
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &temp_dir("ws-d"), vec![]).await;
    // Even with auto_all, the approval card waits for a human.
    let id = s
        .create(
            json!({ "provider_id": "mock", "builtin_tools": false, "approval_policy": "auto_all" }),
        )
        .await;
    s.steer(&id, "widget:approval_diff").await;
    let d = s.wait_for(&id, |d| status(d) == "needs_approval").await;
    let call = &d["pending_approvals"][0]["call"];
    assert_eq!(call["arguments"]["widget_type"], "approval_diff");
    assert!(
        call["arguments"]["data"]["diff"]
            .as_str()
            .unwrap()
            .contains("+fn bar()")
    );
    s.ok(
        "POST",
        &format!("/sessions/{id}/input"),
        Some(json!({ "type": "approval", "call_id": call["id"], "decision": "approve" })),
    )
    .await;
    let d = s.wait_for(&id, |d| status(d) == "idle").await;
    assert!(
        results(&d)[0]["content"]
            .as_str()
            .unwrap()
            .contains("approved")
    );

    // Cancel → error result with the reason.
    s.steer(&id, "widget:approval_diff").await;
    let d = s.wait_for(&id, |d| status(d) == "needs_approval").await;
    let call_id = d["pending_approvals"][0]["call"]["id"].clone();
    s.ok(
        "POST",
        &format!("/sessions/{id}/input"),
        Some(json!({ "type": "approval", "call_id": call_id, "decision": "deny", "reason": "not now" })),
    )
    .await;
    let d = s
        .wait_for(&id, |d| status(d) == "idle" && results(d).len() == 2)
        .await;
    let r = &results(&d)[1];
    assert_eq!(r["is_error"], true);
    assert!(r["content"].as_str().unwrap().contains("not now"));
    s.stop().await;
}

#[tokio::test]
async fn widget_arguments_stream_before_the_call_is_committed() {
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &temp_dir("ws-stream"), vec![]).await;
    let id = s
        .create(json!({ "provider_id": "mock", "builtin_tools": false }))
        .await;
    let events = reqwest::get(format!("{}/sessions/{id}/events", s.base))
        .await
        .unwrap();
    s.steer(&id, "widget:interactive_form").await;
    let ev = read_sse(events, |ev| ev.iter().any(|e| e["kind"] == "widget")).await;
    let committed = ev
        .iter()
        .position(|e| e["event"]["event"] == "assistant_message")
        .unwrap();
    let deltas: Vec<&Value> = ev[..committed]
        .iter()
        .filter(|e| e["event"]["event"] == "tool_args_delta")
        .collect();
    assert!(deltas.len() > 1, "the arguments arrive in pieces: {ev:?}");
    let streamed: String = deltas
        .iter()
        .map(|e| e["event"]["delta"].as_str().unwrap())
        .collect();
    let call = &ev.iter().find(|e| e["kind"] == "widget").unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&streamed).unwrap(),
        call["widget"]
    );
    assert_eq!(deltas[0]["event"]["call_id"], call["call_id"]);
    s.stop().await;
}

#[tokio::test]
async fn the_visual_preference_is_frozen_into_new_sessions() {
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &temp_dir("ws-visuals"), vec![]).await;
    let session = async |extra: Value| {
        let mut req = json!({ "provider_id": "mock", "builtin_tools": false });
        for (k, v) in extra.as_object().unwrap() {
            req[k] = v.clone();
        }
        let id = s.create(req).await;
        s.get(&format!("/sessions/{id}")).await
    };

    let auto = session(json!({ "system_prompt": "Base." })).await;
    let prompt = auto["system_prompt"].as_str().unwrap();
    assert!(prompt.starts_with("Base.\n\n## Interactive UI and visuals"));
    assert!(prompt.contains("interactive_diagram"), "{prompt}");

    let minimal = session(json!({ "visuals": "minimal" })).await;
    assert!(
        minimal["system_prompt"]
            .as_str()
            .unwrap()
            .contains("only when the user asks")
    );

    // `off` wins over the core_ux group, which otherwise brings the widgets.
    let off = session(json!({ "visuals": "off", "builtin_groups": ["core_ux"] })).await;
    assert_eq!(off["system_prompt"], "");
    assert!(!tool_names(&off).iter().any(|i| i == "render_widget"));

    // A preset carries the preference to its sessions.
    let preset = s
        .ok(
            "POST",
            "/presets",
            Some(json!({ "name": "quiet", "provider_id": "mock", "visuals": "off", "builtin_tools": false })),
        )
        .await;
    assert_eq!(preset["visuals"], "off");
    let id = s.create(json!({ "preset_id": preset["id"] })).await;
    let d = s.get(&format!("/sessions/{id}")).await;
    assert!(tool_names(&d).is_empty(), "{:?}", tool_names(&d));
    s.stop().await;
}

/// Steers a `save_skill` call and returns its approval card, or its result if nobody was asked.
async fn propose_skill(s: &Server, id: &str, args: Value) -> Result<Value, String> {
    let before = results(&s.get(&format!("/sessions/{id}")).await).len();
    s.steer(id, &format!("@save_skill {args}")).await;
    let d = s
        .wait_for(id, |d| {
            status(d) == "needs_approval" || (status(d) == "idle" && results(d).len() > before)
        })
        .await;
    match d["pending_approvals"].get(0) {
        Some(p) => Ok(p.clone()),
        None => Err(results(&d).last().unwrap()["content"].to_string()),
    }
}

async fn approve_skill(s: &Server, id: &str, card: &Value) -> Value {
    let input = json!({ "type": "approval", "call_id": card["call"]["id"], "decision": "approve" });
    s.ok("POST", &format!("/sessions/{id}/input"), Some(input))
        .await;
    let d = s.wait_for(id, |d| status(d) == "idle").await;
    results(&d).last().unwrap().clone()
}

#[tokio::test]
async fn skills_are_improved_in_chat_with_a_history_to_go_back_to() {
    let skills_dir = temp_dir("skills-improve");
    write_skill(
        &skills_dir,
        "from-file",
        "---\ndescription: On disk\n---\nFILE BODY",
    );
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &temp_dir("ws-improve"), vec![skills_dir]).await;
    let k = s
        .ok("POST", "/skills", Some(json!({ "name": "release", "description": "Release it", "body": "1. bump\n2. tag", "allowed_tools": ["read_file"] })))
        .await;
    let kid = k["id"].as_str().unwrap().to_string();
    let versions = format!("/skills/{kid}/versions");
    let id = s
        .create(json!({ "provider_id": "mock", "builtin_groups": ["self_config"], "approval_policy": "auto_all" }))
        .await;

    // The model learns the version it has to name from load_skill.
    s.steer(&id, r#"@load_skill {"name":"release"}"#).await;
    let d = s
        .wait_for(&id, |d| status(d) == "idle" && !results(d).is_empty())
        .await;
    assert!(
        results(&d)[0]["content"]
            .as_str()
            .unwrap()
            .starts_with("<skill name=\"release\" version=\"1\">")
    );

    // What cannot be saved goes back to the model without asking the user.
    let edit = |old: &str, new: &str| json!([{ "old_text": old, "new_text": new }]);
    for (args, why) in [
        (
            json!({ "name": "release", "body": "all new" }),
            "is at version 1",
        ),
        (
            json!({ "name": "release", "base_version": 1, "edits": edit("push", "x") }),
            "is not in the skill",
        ),
        (
            json!({ "name": "from-file", "edits": edit("FILE", "x") }),
            "no app skill named",
        ),
    ] {
        let e = propose_skill(&s, &id, args).await.unwrap_err();
        assert!(e.contains(why), "{e}");
    }

    let args = json!({
        "name": "release", "base_version": 1, "edits": edit("2. tag", "2. test\n3. tag"),
        "allowed_tools": ["read_file", "run_command"],
    });
    let card = propose_skill(&s, &id, args.clone()).await.unwrap();
    let p = &card["preview"];
    let diff = p["diff"].as_str().unwrap();
    assert!(
        diff.contains("+2. test") && diff.contains("-2. tag"),
        "{diff}"
    );
    assert_eq!(p["tools_added"], json!(["run_command"]));
    assert_eq!(p["description"], "Release it", "kept");
    assert_eq!(approve_skill(&s, &id, &card).await["is_error"], false);
    let v = s.get(&versions).await;
    assert_eq!(v.as_array().unwrap().len(), 2);
    assert_eq!(
        (&v[0]["version"], &v[0]["current"]),
        (&json!(2), &json!(true))
    );
    assert_eq!(
        (&v[0]["author"], &v[0]["session_id"]),
        (&json!("agent"), &json!(id))
    );
    assert_eq!(
        (&v[1]["author"], &v[1]["diff"]),
        (&json!("user"), &Value::Null)
    );

    // Edited by the user while the card was open: approving it changes nothing.
    let args = json!({ "name": "release", "base_version": 2, "body": "stale" });
    let card = propose_skill(&s, &id, args).await.unwrap();
    let body = json!({ "body": "mine" });
    s.ok("PUT", &format!("/skills/{kid}"), Some(body)).await;
    assert_eq!(approve_skill(&s, &id, &card).await["is_error"], true);
    assert_eq!(s.get(&format!("/skills/{kid}")).await["body"], "mine");

    // Restoring is a new version; saving the same again is none.
    let restore = |v: i64| format!("/skills/{kid}/versions/{v}/restore");
    let r = s.ok("POST", &restore(1), None).await;
    assert_eq!(
        (&r["body"], &r["version"]),
        (&json!("1. bump\n2. tag"), &json!(4))
    );
    let same = json!({ "body": "1. bump\n2. tag" });
    let r = s.ok("PUT", &format!("/skills/{kid}"), Some(same)).await;
    assert_eq!(r["version"], 4);
    assert_eq!(s.send("POST", &restore(99), None).await.status(), 404);

    // So is an import that overwrites it.
    let mut bundle = s.get("/config/export").await;
    bundle["skills"][0]["body"] = "imported".into();
    s.ok("POST", "/config/import?strategy=overwrite", Some(bundle))
        .await;
    let v = s.get(&versions).await;
    assert_eq!(v[0]["version"], 5, "{v}");
    assert!(v[0]["diff"].as_str().unwrap().contains("+imported"));

    // An app skill that would hide a file skill says so.
    let args = json!({ "name": "from-file", "description": "Mine", "body": "x" });
    let card = propose_skill(&s, &id, args).await.unwrap();
    let hidden = card["preview"]["overrides_file"].as_str().unwrap();
    assert!(hidden.ends_with("SKILL.md"), "{hidden}");
    s.stop().await;
}

#[tokio::test]
async fn only_chats_someone_can_answer_are_told_to_improve_skills() {
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &temp_dir("ws-policy"), vec![]).await;
    let told = async |id: &str| {
        let d = s.get(&format!("/sessions/{id}")).await;
        let prompt = d["system_prompt"].as_str().unwrap().to_string();
        prompt.contains("## Improving skills")
    };
    let chat = async |groups: Value| {
        s.create(json!({ "provider_id": "mock", "builtin_groups": groups }))
            .await
    };
    let on = chat(json!(["self_config"])).await;
    assert!(told(&on).await);
    assert!(!told(&chat(json!(["memory"])).await).await, "no save_skill");

    // A schedule's run has the tool, but nobody to approve.
    let preset = json!({ "name": "p", "provider_id": "mock", "model": "mock", "builtin_groups": ["self_config"] });
    let preset = s.ok("POST", "/presets", Some(preset)).await;
    let schedule = json!({
        "name": "n", "cron_expr": "30 8 * * 1-5", "timezone": "Asia/Tokyo", "prompt": "hello",
        "preset_id": preset["id"],
    });
    let schedule = s.ok("POST", "/schedules", Some(schedule)).await;
    let path = format!("/schedules/{}", schedule["id"].as_str().unwrap());
    s.ok("POST", &format!("{path}/run"), None).await;
    let mut run = Value::Null;
    for _ in 0..300 {
        run = s.get(&format!("{path}/runs")).await[0].clone();
        if run["session_id"].is_string() && run["status"] != "running" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let sid = run["session_id"].as_str().unwrap();
    let d = s.get(&format!("/sessions/{sid}")).await;
    assert!(tool_names(&d).iter().any(|n| n == "save_skill"), "{d}");
    assert!(!told(sid).await);

    // Off: new chats are not told; one that was keeps its frozen prompt.
    assert_eq!(s.get("/skills/settings").await["suggest_updates"], true);
    let off = json!({ "suggest_updates": false });
    s.ok("PUT", "/skills/settings", Some(off)).await;
    assert!(!told(&chat(json!(["self_config"])).await).await);
    assert!(told(&on).await);
    s.stop().await;
}
