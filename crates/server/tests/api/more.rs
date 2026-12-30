use serde_json::{Value, json};

use super::*;

#[tokio::test]
async fn mcp_crud_discovery_and_playground() {
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &workspace()).await;
    let mock = McpMock::default();
    mock.set_tools(&["echo", "fail", "write", "boom"]);
    let url = mock.start().await;

    // Header values may reference the environment.
    // SAFETY: the variable is unique to this test and only read through `std::env::var`.
    unsafe { std::env::set_var("OORT_TEST_MCP_TOKEN", "t0ken-from-env") };
    let m = s
        .ok(
            "POST",
            "/mcp-servers",
            Some(json!({
                "name": "remote", "transport": "streamable_http", "url": url,
                "headers": { "x-token": "env:OORT_TEST_MCP_TOKEN", "authorization": "Bearer abcdefghijklmnop" }
            })),
        )
        .await;
    let mid = m["id"].as_str().unwrap().to_string();
    assert_eq!(m["headers"]["x-token"], "env:OORT_TEST_MCP_TOKEN");
    assert_eq!(m["headers"]["authorization"], "Bear…mnop");

    let t = s
        .ok("POST", &format!("/mcp-servers/{mid}/test"), None)
        .await;
    assert_eq!(t["ok"], true, "{t}");
    assert_eq!(t["server_info"]["name"], "http-mock");
    assert_eq!(t["server_info"]["version"], "1.2.3");
    let tools: Vec<(&str, bool)> = t["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| {
            (
                t["name"].as_str().unwrap(),
                t["read_only"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        tools,
        [
            ("boom", true),
            ("echo", true),
            ("fail", true),
            ("write", false)
        ],
        "sorted, readOnlyHint mapped"
    );
    assert_eq!(t["tools"][1]["input_schema"]["type"], "object");
    let seen = mock.seen_tokens.lock().unwrap().clone();
    assert!(!seen.is_empty() && seen.iter().all(|t| t == "t0ken-from-env"));

    // Playground: direct calls, no LLM.
    let call_path = format!("/mcp-servers/{mid}/tools/call");
    let call = |name: &str, args: Value| {
        let body = json!({ "tool_name": name, "arguments": args });
        s.ok("POST", &call_path, Some(body))
    };
    let r = call("echo", json!({ "text": "hi" })).await;
    assert_eq!(r["ok"], true);
    assert_eq!(r["is_error"], false);
    assert_eq!(r["text"], "echo: hi");
    assert_eq!(r["content"][0]["type"], "text");
    assert_eq!(r["structured_content"]["echo"], "hi");
    assert!(r["latency_ms"].is_u64());
    let r = call("fail", json!({})).await;
    assert_eq!(r["ok"], true);
    assert_eq!(r["is_error"], true);
    assert_eq!(r["text"], "it broke");
    let r = call("boom", json!({})).await;
    assert_eq!(r["ok"], false);
    assert!(
        r["error"].as_str().unwrap().contains("bad arguments"),
        "{r}"
    );

    // Unreachable server: the test reports it instead of failing the request.
    let dead = add_mcp(&s, "dead", "http://127.0.0.1:9/mcp").await;
    let t = s
        .ok("POST", &format!("/mcp-servers/{dead}/test"), None)
        .await;
    assert_eq!(t["ok"], false);
    assert!(t["error"].is_string());

    // Unsaved test + validation.
    let t = s
        .ok(
            "POST",
            "/mcp-servers/test",
            Some(json!({ "name": "tmp", "transport": "streamable_http", "url": url })),
        )
        .await;
    assert_eq!(t["ok"], true);
    for bad in [
        json!({ "name": "has space", "transport": "stdio", "command": "x" }),
        json!({ "name": "nourl", "transport": "streamable_http" }),
    ] {
        assert_eq!(s.post("/mcp-servers", bad).await.status(), 400);
    }

    // Edit keeps masked secrets; delete removes.
    let m = s
        .ok(
            "PUT",
            &format!("/mcp-servers/{mid}"),
            Some(json!({ "headers": m["headers"], "is_enabled": false })),
        )
        .await;
    assert_eq!(m["is_enabled"], false);
    assert_eq!(m["headers"]["authorization"], "Bear…mnop");
    s.ok("DELETE", &format!("/mcp-servers/{mid}"), None).await;
    assert_eq!(s.get("/mcp-servers").await.as_array().unwrap().len(), 1);
    s.stop().await;
}

#[tokio::test]
async fn frozen_tools_are_unaffected_by_mcp_changes() {
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store.clone(), &workspace()).await;
    let mock = McpMock::default();
    mock.set_tools(&["echo", "fail"]);
    let url = mock.start().await;
    let mid = add_mcp(&s, "remote", &url).await;

    let id = s
        .create_with(json!({
            "provider_id": "mock", "mcp_server_ids": [mid], "builtin_tools": false, "widgets": false,
            // A vanished tool is scheduled as non-read-only (it would need approval otherwise).
            "approval_policy": "auto_all",
        }))
        .await;
    let d = s.get(&format!("/sessions/{id}")).await;
    assert_eq!(
        tool_names(&d),
        [
            "call_mcp_tool",
            "channel_react",
            "list_library_notebooks",
            "load_skill",
            "read_library_item",
            "read_tool_output",
            "remote__echo",
            "remote__fail",
            "save_library_item",
            "search_library",
            "search_mcp_tools",
            "search_skills"
        ]
    );
    // MCP schemas are attributed to their server, before any call was made.
    let b = &d["context_breakdown"];
    // (`mcp_proxy` is the two live discovery meta tools.)
    assert_eq!(b["mcp_servers"][0]["name"], "mcp_proxy", "{b}");
    assert_eq!(b["mcp_servers"][1]["name"], "remote", "{b}");
    assert_eq!(b["mcp_servers"][1]["count"], 2, "{b}");
    assert_eq!(b["estimated"], true);
    let frozen = || async {
        let row: (String,) = sqlx::query_as("SELECT frozen_tools FROM sessions WHERE id = ?")
            .bind(&id)
            .fetch_one(store.pool())
            .await
            .unwrap();
        row.0
    };
    let before = frozen().await;

    // The server changes its tools, is renamed and re-discovered.
    mock.set_tools(&["echo", "new_tool"]);
    s.ok(
        "PUT",
        &format!("/mcp-servers/{mid}"),
        Some(json!({ "name": "renamed" })),
    )
    .await;
    let t = s
        .ok("POST", &format!("/mcp-servers/{mid}/test"), None)
        .await;
    assert_eq!(t["tools"].as_array().unwrap().len(), 2);
    assert_eq!(frozen().await, before, "frozen_tools byte-identical");

    // The running session keeps its connection (old catalog). After a restart of its loop it
    // is served by the new connection: echo works, the vanished tool answers with an error.
    s.manager.cancel(&id).await.unwrap();
    s.wait_for(&id, |d| d["active"] == false).await;
    s.steer(&id, "use remote__echo and remote__fail please")
        .await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && d["raw"].as_array().unwrap().len() >= 4
        })
        .await;
    assert_eq!(
        tool_names(&d),
        [
            "call_mcp_tool",
            "channel_react",
            "list_library_notebooks",
            "load_skill",
            "read_library_item",
            "read_tool_output",
            "remote__echo",
            "remote__fail",
            "save_library_item",
            "search_library",
            "search_mcp_tools",
            "search_skills"
        ]
    );
    let results: Vec<&Value> = d["raw"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "tool")
        .flat_map(|m| m["content"].as_array().unwrap())
        .collect();
    assert_eq!(results.len(), 2, "{results:?}");
    assert_eq!(results[0]["is_error"], false);
    assert!(results[0]["content"].as_str().unwrap().starts_with("echo:"));
    assert_eq!(results[1]["is_error"], true);
    assert!(
        results[1]["content"]
            .as_str()
            .unwrap()
            .contains("no longer available")
    );
    // The tools part of every request is the same.
    let turns = d["usage"]["per_turn"].as_array().unwrap();
    assert!(turns.len() >= 2);
    assert!(
        turns
            .iter()
            .all(|t| t["request"]["hash"]["tools"] == turns[0]["request"]["hash"]["tools"])
    );

    // New sessions see the new catalog under the new name.
    let id2 = s
        .create_with(
            json!({ "provider_id": "mock", "mcp_server_ids": [mid], "builtin_tools": false, "widgets": false }),
        )
        .await;
    assert_eq!(
        tool_names(&s.get(&format!("/sessions/{id2}")).await),
        [
            "call_mcp_tool",
            "channel_react",
            "list_library_notebooks",
            "load_skill",
            "read_library_item",
            "read_tool_output",
            "renamed__echo",
            "renamed__new_tool",
            "save_library_item",
            "search_library",
            "search_mcp_tools",
            "search_skills"
        ]
    );

    // Deleting the server entirely: the old session still loads and resumes.
    s.manager.cancel(&id).await.unwrap();
    s.wait_for(&id, |d| d["active"] == false).await;
    s.ok("DELETE", &format!("/mcp-servers/{mid}"), None).await;
    assert_eq!(frozen().await, before);
    let n = d["raw"].as_array().unwrap().len();
    s.steer(&id, "use remote__echo").await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && d["raw"].as_array().unwrap().len() > n + 1
        })
        .await;
    let last_tool = d["raw"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|m| m["role"] == "tool")
        .unwrap();
    assert_eq!(last_tool["content"][0]["is_error"], true);
    s.stop().await;
}

// ----- presets -------------------------------------------------------------------------------

#[tokio::test]
async fn presets_crud_and_start_session() {
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &workspace()).await;
    let mock = McpMock::default();
    mock.set_tools(&["echo"]);
    let url = mock.start().await;
    let mid = add_mcp(&s, "remote", &url).await;

    let p = s
        .ok(
            "POST",
            "/presets",
            Some(json!({
                "name": "Echo agent", "description": "d", "provider_id": "mock",
                "system_prompt": "be terse", "mcp_server_ids": [mid],
                "builtin_tools": false, "widgets": false, "approval_policy": "always_ask"
            })),
        )
        .await;
    let pid = p["id"].as_str().unwrap().to_string();
    assert_eq!(p["model"], "");
    // Beside the built-in Oort bot.
    assert_eq!(s.get("/presets").await.as_array().unwrap().len(), 2);

    // Referenced records cannot be deleted while the preset exists.
    assert_eq!(
        s.send("DELETE", &format!("/mcp-servers/{mid}"), None)
            .await
            .status(),
        409
    );
    assert_eq!(
        s.send("DELETE", "/providers/mock", None).await.status(),
        409
    );
    // Unknown references are rejected.
    assert_eq!(
        s.send(
            "PUT",
            &format!("/presets/{pid}"),
            Some(json!({ "mcp_server_ids": ["nope"] }))
        )
        .await
        .status(),
        400
    );

    // One click: a session from the preset (model falls back to the provider default).
    let id = s
        .create_with(json!({ "widgets": false, "preset_id": pid, "message": "call remote__echo" }))
        .await;
    let d = s.wait_for(&id, |d| status(d) == "needs_approval").await;
    assert_eq!(d["title"], "Echo agent");
    assert_eq!(d["system_prompt"], "be terse");
    assert_eq!(d["settings"]["model"], "mock");
    assert_eq!(d["approval_policy"], "always_ask");
    assert_eq!(
        tool_names(&d),
        [
            "call_mcp_tool",
            "channel_react",
            "list_library_notebooks",
            "load_skill",
            "read_library_item",
            "read_tool_output",
            "remote__echo",
            "save_library_item",
            "search_library",
            "search_mcp_tools",
            "search_skills"
        ]
    );

    // Explicit fields override the preset.
    let id2 = s
        .create_with(json!({ "widgets": false, "preset_id": pid, "builtin_tools": true, "approval_policy": "auto_all", "title": "t2" }))
        .await;
    let d = s.get(&format!("/sessions/{id2}")).await;
    assert_eq!(tool_names(&d).len(), 15);
    assert_eq!(d["approval_policy"], "auto_all");
    assert_eq!(d["title"], "t2");

    let p = s
        .ok(
            "PUT",
            &format!("/presets/{pid}"),
            Some(json!({ "name": "Renamed" })),
        )
        .await;
    assert_eq!(p["name"], "Renamed");
    assert_eq!(p["system_prompt"], "be terse");
    s.ok("DELETE", &format!("/presets/{pid}"), None).await;
    let left = s.get("/presets").await;
    assert_eq!(left.as_array().unwrap().len(), 1);
    assert_eq!(left[0]["id"], "oort");
    s.stop().await;
}

#[tokio::test]
async fn oversized_tool_output_is_truncated_cached_and_served_in_full() {
    let dir = workspace();
    let rows: Vec<Value> = (0..400)
        .map(|i| json!({ "id": i, "body": "b".repeat(100) }))
        .collect();
    std::fs::write(dir.join("big.json"), json!({ "items": rows }).to_string()).unwrap();
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &dir).await;

    let id = s.create("read big.json").await;
    let d = s.wait_for(&id, |d| status(d) == "idle").await;
    let result = d["raw"][2]["content"][0]["content"].as_str().unwrap();
    assert!(result.len() <= 32 * 1024);
    assert!(result.contains("Schema outline:"), "{result}");
    assert!(result.contains(".items: array[400] of object"), "{result}");

    let start = result.find("id=\"").unwrap() + 4;
    let output_id = &result[start..start + result[start..].find('"').unwrap()];
    let full = s
        .get(&format!("/sessions/{id}/tool-outputs/{output_id}"))
        .await;
    assert!(full["content"].as_str().unwrap().len() > 40_000);

    // Another session cannot read it.
    let other = s.create("hello").await;
    s.wait_for(&other, |d| status(d) == "idle").await;
    let denied = reqwest::get(format!(
        "{}/sessions/{other}/tool-outputs/{output_id}",
        s.base
    ))
    .await
    .unwrap();
    assert_eq!(denied.status(), 404);
}

#[tokio::test]
async fn forks_read_outputs_cached_by_their_source() {
    let dir = workspace();
    std::fs::write(dir.join("big.txt"), "line\n".repeat(10_000)).unwrap();
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &dir).await;

    let source = s.create("read big.txt").await;
    let d = s.wait_for(&source, |d| status(d) == "idle").await;
    let result = d["raw"][2]["content"][0]["content"].as_str().unwrap();
    let start = result.find("id=\"").unwrap() + 4;
    let output_id = result[start..start + result[start..].find('"').unwrap()].to_string();

    let fork = |id: String| {
        let s = &s;
        async move {
            s.ok("POST", &format!("/sessions/{id}/fork"), Some(json!({})))
                .await["id"]
                .as_str()
                .unwrap()
                .to_string()
        }
    };
    let child = fork(source.clone()).await;
    let grandchild = fork(child.clone()).await;
    let read = |id: &str| {
        let url = format!("{}/sessions/{id}/tool-outputs/{output_id}", s.base);
        async move { reqwest::get(url).await.unwrap().status().as_u16() }
    };
    assert_eq!(read(&child).await, 200);
    assert_eq!(read(&grandchild).await, 200);

    // Deleting the session in between does not cut the chain.
    s.manager.delete(&child).await.unwrap();
    assert_eq!(read(&grandchild).await, 200);

    // The output goes with the session that cached it.
    s.manager.delete(&source).await.unwrap();
    assert_eq!(read(&grandchild).await, 404);
}

// ----- on-demand MCP tools -------------------------------------------------------------------

/// Sends one `@<tool> {json}` line (the mock model calls exactly that) and returns the detail
/// once the turn stops, either finished or waiting for approval.
async fn call_line(s: &Server, id: &str, tool: &str, args: Value) -> Value {
    let results = |d: &Value| tool_results(d).len();
    let before = results(&s.get(&format!("/sessions/{id}")).await);
    s.steer(id, &format!("@{tool} {args}")).await;
    s.wait_for(id, |d| {
        status(d) == "needs_approval" || (status(d) == "idle" && results(d) > before)
    })
    .await
}

fn tool_results(d: &Value) -> Vec<Value> {
    d["raw"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "tool")
        .flat_map(|m| m["content"].as_array().unwrap().clone())
        .collect()
}

async fn proxied(s: &Server, id: &str, server: &str, tool: &str, arguments: Value) -> Value {
    call_line(
        s,
        id,
        "call_mcp_tool",
        json!({ "server": server, "tool_name": tool, "arguments": arguments }),
    )
    .await
}

fn last_result(d: &Value) -> (bool, String) {
    let r = tool_results(d).pop().unwrap();
    (
        r["is_error"].as_bool().unwrap(),
        r["content"].as_str().unwrap().to_string(),
    )
}

#[tokio::test]
async fn large_mcp_servers_are_reached_through_meta_tools() {
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let ws = workspace();
    let s = Server::start(store.clone(), &ws).await;
    // One more tool than the default threshold of 10.
    let big = McpMock::default();
    big.set_tools(&[
        "echo",
        "write",
        "list_issues",
        "get_issue",
        "list_branches",
        "t1",
        "t2",
        "t3",
        "t4",
        "t5",
        "t6",
    ]);
    let big_id = add_mcp(&s, "big", &big.start().await).await;
    // Exactly at the threshold: listed directly.
    let small = McpMock::default();
    small.set_tools(&["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"]);
    let small_id = add_mcp(&s, "small", &small.start().await).await;
    let detached = McpMock::default();
    detached.set_tools(&["echo"]);
    add_mcp(&s, "detached", &detached.start().await).await;

    let id = s
        .create_with(json!({
            "provider_id": "mock", "system_prompt": "Base.", "builtin_tools": false,
            "widgets": false, "mcp_server_ids": [big_id, small_id],
        }))
        .await;
    let d = s.get(&format!("/sessions/{id}")).await;
    let mut expected = vec!["call_mcp_tool".to_string(), "read_tool_output".into()];
    expected.extend([
        "search_mcp_tools".into(),
        "load_skill".into(),
        "channel_react".into(),
        "search_skills".into(),
        "list_library_notebooks".into(),
        "read_library_item".into(),
        "save_library_item".into(),
        "search_library".into(),
    ]);
    expected.extend("abcdefghij".chars().map(|c| format!("small__{c}")));
    expected.sort();
    let mut names = tool_names(&d);
    names.sort();
    assert_eq!(names, expected);
    let prompt = d["system_prompt"].as_str().unwrap();
    assert!(
        prompt.starts_with("Base.\n\n## Additional MCP Tools (On-Demand)"),
        "{prompt}"
    );
    assert!(prompt.contains("- `big` (11 tools) — "), "{prompt}");
    assert!(!prompt.contains("`small`"), "{prompt}");
    let mut mcp: Vec<(&str, u64)> = d["context_breakdown"]["mcp_servers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| (m["name"].as_str().unwrap(), m["count"].as_u64().unwrap()))
        .collect();
    mcp.sort();
    assert_eq!(mcp, [("mcp_proxy", 2), ("small", 10)]);

    // Search is local, ranked and carries the schema.
    let d = call_line(
        &s,
        &id,
        "search_mcp_tools",
        json!({ "query": "list issues" }),
    )
    .await;
    let (is_error, content) = last_result(&d);
    assert!(!is_error, "{content}");
    let found: Value = serde_json::from_str(&content).unwrap();
    assert_eq!(found["tools"][0]["server"], "big");
    assert_eq!(found["tools"][0]["tool_name"], "list_issues");
    assert_eq!(found["tools"][0]["inputSchema"]["type"], "object");
    assert!(found["tools"].as_array().unwrap().len() <= 5);
    // Directly listed servers are not searched (they are called by their own names).
    assert!(
        found["tools"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["server"] == "big")
    );
    // Enabled servers the session was not created with are found live (#147).
    let d = call_line(
        &s,
        &id,
        "search_mcp_tools",
        json!({ "query": "echo", "server": "detached" }),
    )
    .await;
    let (is_error, content) = last_result(&d);
    assert!(!is_error, "{content}");
    let found: Value = serde_json::from_str(&content).unwrap();
    assert_eq!(found["tools"][0]["server"], "detached");
    assert_eq!(found["tools"][0]["tool_name"], "echo");
    let d = proxied(&s, &id, "detached", "echo", json!({ "text": "yo" })).await;
    assert_eq!(last_result(&d), (false, "echo: yo".to_string()));

    // Mismatching arguments, unknown tools and unknown servers are rejected without asking.
    for (server, tool, args, expected) in [
        (
            "big",
            "echo",
            json!({ "text": 5 }),
            "do not match the inputSchema",
        ),
        (
            "big",
            "write",
            json!({ "text": 5 }),
            "do not match the inputSchema",
        ),
        ("big", "nope", json!({}), "has no tool `nope`"),
        ("ghost", "echo", json!({}), "unknown MCP server `ghost`"),
    ] {
        let d = proxied(&s, &id, server, tool, args).await;
        assert_eq!(status(&d), "idle", "{server}/{tool}");
        let (is_error, content) = last_result(&d);
        assert!(is_error && content.contains(expected), "{content}");
    }

    // The read-only target runs at once under auto_readonly.
    let d = proxied(&s, &id, "big", "echo", json!({ "text": "hi" })).await;
    assert_eq!(status(&d), "idle");
    assert_eq!(last_result(&d), (false, "echo: hi".to_string()));

    // Leaving `arguments` out is the same as `{}`.
    let d = call_line(
        &s,
        &id,
        "call_mcp_tool",
        json!({ "server": "big", "tool_name": "echo" }),
    )
    .await;
    assert_eq!(last_result(&d), (false, "echo: ".to_string()));

    // A writing target waits for approval, judged and described as that tool.
    let d = proxied(&s, &id, "big", "write", json!({ "text": "x" })).await;
    assert_eq!(status(&d), "needs_approval");
    let pending = &d["pending_approvals"][0];
    assert_eq!(pending["call"]["name"], "call_mcp_tool");
    assert!(
        pending["reason"].as_str().unwrap().contains("`big__write`"),
        "{pending}"
    );
    let call_id = pending["call"]["id"].as_str().unwrap().to_string();
    let before = tool_results(&d).len();
    s.post(
        &format!("/sessions/{id}/input"),
        json!({ "type": "approval", "call_id": call_id, "decision": "approve" }),
    )
    .await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && tool_results(d).len() > before
        })
        .await;
    assert_eq!(last_result(&d), (false, "write: x".to_string()));

    // Calls are booked on the target tool.
    let booked: Vec<(String, String)> = sqlx::query_as(
        "SELECT DISTINCT tool_name, tool_kind FROM tool_usage_ledger WHERE tool_name LIKE 'big__%' \
         ORDER BY tool_name",
    )
    .fetch_all(store.pool())
    .await
    .unwrap();
    assert_eq!(
        booked,
        [
            ("big__echo".to_string(), "mcp".to_string()),
            ("big__write".to_string(), "mcp".to_string())
        ]
    );

    // The tools part of every request stayed the same.
    let turns = d["usage"]["per_turn"].as_array().unwrap();
    assert!(
        turns
            .iter()
            .all(|t| t["request"]["hash"]["tools"] == turns[0]["request"]["hash"]["tools"])
    );

    // Disabled while the session runs: refused.
    s.ok(
        "PUT",
        &format!("/mcp-servers/{big_id}"),
        Some(json!({ "is_enabled": false })),
    )
    .await;
    let d = proxied(&s, &id, "big", "echo", json!({ "text": "hi" })).await;
    let (is_error, content) = last_result(&d);
    assert!(is_error && content.contains("disabled"), "{content}");
    // And still refused once the session is rebuilt.
    s.manager.cancel(&id).await.unwrap();
    s.wait_for(&id, |d| d["active"] == false).await;
    let d = proxied(&s, &id, "big", "echo", json!({ "text": "hi" })).await;
    let (is_error, content) = last_result(&d);
    assert!(is_error && content.contains("not available"), "{content}");
    s.stop().await;
}

/// #147: skills and MCP servers added mid-session are usable in that session, while its
/// system prompt and frozen catalog stay byte-identical.
#[tokio::test]
async fn skills_and_mcp_servers_added_mid_session_are_usable_at_once() {
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store.clone(), &workspace()).await;
    let id = s
        .create_with(json!({
            "provider_id": "mock", "system_prompt": "Base.", "widgets": false,
            "approval_policy": "auto_readonly",
        }))
        .await;
    let d = s.get(&format!("/sessions/{id}")).await;
    for tool in [
        "search_skills",
        "load_skill",
        "search_mcp_tools",
        "call_mcp_tool",
    ] {
        assert!(tool_names(&d).iter().any(|n| n == tool), "{tool}");
    }
    let prefix = || async {
        let row: (String, String) =
            sqlx::query_as("SELECT system_prompt, frozen_tools FROM sessions WHERE id = ?")
                .bind(&id)
                .fetch_one(store.pool())
                .await
                .unwrap();
        row
    };
    let before = prefix().await;

    // A skill saved after the session started is found and loaded live.
    s.ok(
        "POST",
        "/skills",
        Some(
            json!({ "name": "deploy", "description": "Deploy safely", "body": "1. test\n2. ship" }),
        ),
    )
    .await;
    let d = call_line(&s, &id, "search_skills", json!({ "query": "deploy" })).await;
    let (is_error, content) = last_result(&d);
    assert!(!is_error, "{content}");
    let found: Value = serde_json::from_str(&content).unwrap();
    assert_eq!(found["skills"][0]["name"], "deploy");
    let d = call_line(&s, &id, "load_skill", json!({ "name": "deploy" })).await;
    let (is_error, content) = last_result(&d);
    assert!(!is_error && content.contains("2. ship"), "{content}");
    let d = call_line(&s, &id, "load_skill", json!({ "name": "nope" })).await;
    let (is_error, content) = last_result(&d);
    assert!(
        is_error && content.contains("no skill named `nope`"),
        "{content}"
    );

    // An MCP server registered after the session started is searched and called live.
    let mock = McpMock::default();
    mock.set_tools(&["echo", "write"]);
    let mid = add_mcp(&s, "late", &mock.start().await).await;
    let d = call_line(&s, &id, "search_mcp_tools", json!({ "query": "echo" })).await;
    let (is_error, content) = last_result(&d);
    assert!(!is_error, "{content}");
    let found: Value = serde_json::from_str(&content).unwrap();
    assert_eq!(found["tools"][0]["server"], "late");
    let d = proxied(&s, &id, "late", "echo", json!({ "text": "hi" })).await;
    assert_eq!(last_result(&d), (false, "echo: hi".to_string()));
    // Approval is judged on the resolved target, not on the meta tool.
    let d = proxied(&s, &id, "late", "write", json!({ "text": "x" })).await;
    assert_eq!(status(&d), "needs_approval");
    let pending = &d["pending_approvals"][0];
    assert!(
        pending["reason"]
            .as_str()
            .unwrap()
            .contains("`late__write`"),
        "{pending}"
    );
    s.post(
        &format!("/sessions/{id}/input"),
        json!({ "type": "approval", "call_id": pending["call"]["id"], "decision": "deny", "reason": "no" }),
    )
    .await;
    s.wait_for(&id, |d| status(d) == "idle").await;

    // Removed later: a clean error, and the history is intact.
    s.ok("DELETE", &format!("/mcp-servers/{mid}"), None).await;
    let d = proxied(&s, &id, "late", "echo", json!({ "text": "hi" })).await;
    let (is_error, content) = last_result(&d);
    assert!(
        is_error && content.contains("unknown MCP server `late`"),
        "{content}"
    );

    assert_eq!(
        prefix().await,
        before,
        "system_prompt and frozen_tools byte-identical"
    );
    let turns = d["usage"]["per_turn"].as_array().unwrap();
    assert!(turns.len() >= 2);
    assert!(turns.iter().all(|t| t["request"]["hash"]["tools"]
        == turns[0]["request"]["hash"]["tools"]
        && t["request"]["hash"]["system"] == turns[0]["request"]["hash"]["system"]));
    let booked: Vec<(String, String)> = sqlx::query_as(
        "SELECT DISTINCT tool_name, tool_kind FROM tool_usage_ledger WHERE tool_name = 'late__echo'",
    )
    .fetch_all(store.pool())
    .await
    .unwrap();
    assert_eq!(booked, [("late__echo".to_string(), "mcp".to_string())]);
    s.stop().await;
}

#[tokio::test]
async fn subagents_use_only_read_only_on_demand_tools() {
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let ws = workspace();
    let s = Server::start(store, &ws).await;
    let big = McpMock::default();
    big.set_tools(&[
        "echo", "write", "t1", "t2", "t3", "t4", "t5", "t6", "t7", "t8", "t9",
    ]);
    let big_id = add_mcp(&s, "big", &big.start().await).await;
    let id = s
        .create_with(json!({
            "provider_id": "mock", "builtin_tools": false, "widgets": false,
            "builtin_groups": ["subagent"], "mcp_server_ids": [big_id],
        }))
        .await;
    for (tool, expected) in [("echo", "echo: hi"), ("write", "read-only")] {
        let args = json!({ "server": "big", "tool_name": tool, "arguments": { "text": "hi" } });
        let task = format!("@call_mcp_tool {args}");
        let d = call_line(&s, &id, "spawn_subagent", json!({ "task": task })).await;
        let (_, content) = last_result(&d);
        assert!(content.contains(expected), "{tool}: {content}");
    }
    s.stop().await;
}

#[tokio::test]
async fn config_backup_export_and_import() {
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &workspace()).await;
    s.ok(
        "POST",
        "/providers",
        Some(json!({ "name": "Lit", "kind": "openai", "api_key": "sk-literal-secret-key", "default_model": "gpt" })),
    )
    .await;
    s.ok(
        "POST",
        "/providers",
        Some(json!({ "name": "Env", "kind": "anthropic", "api_key": "env:ANTHROPIC_API_KEY", "default_model": "c" })),
    )
    .await;

    let r = s
        .send("GET", "/config/export?include_memories=true", None)
        .await;
    assert_eq!(r.status(), 200);
    assert!(
        r.headers()["content-disposition"]
            .to_str()
            .unwrap()
            .contains("oort-config-")
    );
    let bundle: Value = r.json().await.unwrap();
    assert_eq!(bundle["schema_version"], 1);
    let providers = bundle["providers"].as_array().unwrap();
    let key = |name: &str| providers.iter().find(|p| p["name"] == name).unwrap()["api_key"].clone();
    assert_eq!(key("Lit"), "<redacted>");
    assert_eq!(key("Env"), "env:ANTHROPIC_API_KEY");
    assert!(bundle["memories"].is_array());

    // Into a fresh server: a dry run previews, then the import applies.
    let other = Server::start(
        Arc::new(SqliteSessionStore::in_memory().await.unwrap()),
        &workspace(),
    )
    .await;
    let before = other.get("/providers").await.as_array().unwrap().len();
    let preview = other
        .ok("POST", "/config/import?dry_run=true", Some(bundle.clone()))
        .await;
    assert_eq!(preview["dry_run"], true);
    assert_eq!(preview["counts"]["created"], 2);
    assert_eq!(
        other.get("/providers").await.as_array().unwrap().len(),
        before
    );
    other
        .ok("POST", "/config/import?strategy=rename", Some(bundle))
        .await;
    let names: Vec<Value> = other
        .get("/providers")
        .await
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].clone())
        .collect();
    assert!(
        names.contains(&json!("Lit")) && names.contains(&json!("Env")),
        "{names:?}"
    );

    let bad = other
        .send(
            "POST",
            "/config/import",
            Some(json!({ "format": "nope", "schema_version": 1 })),
        )
        .await;
    assert_eq!(bad.status(), 400);
    s.stop().await;
    other.stop().await;
}
