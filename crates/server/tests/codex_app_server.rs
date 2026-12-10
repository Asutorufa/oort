//! End-to-end integration tests for the `codex app-server` driver (#176 Phases 2 & 3) against
//! `oort-codex-app-server-mock` through Oort's HTTP/SSE server API.

mod common;

use std::path::PathBuf;
use std::sync::Arc;

use common::*;
use oort_storage::SqliteSessionStore;
use serde_json::{Value, json};

fn codex_mock_bin() -> PathBuf {
    // Always (re)build: an existing but stale mock next to the test binary would silently lack
    // scenarios added since it was built. Cargo makes this a no-op when it is up to date.
    let status = std::process::Command::new(env!("CARGO"))
        .args([
            "build",
            "-p",
            "oort-codex-app-server",
            "--bin",
            "oort-codex-app-server-mock",
        ])
        .status()
        .unwrap();
    assert!(
        status.success(),
        "building oort-codex-app-server-mock failed"
    );
    let exe = std::env::current_exe().unwrap();
    exe.ancestors()
        .map(|d| d.join("oort-codex-app-server-mock"))
        .find(|p| p.is_file())
        .expect("oort-codex-app-server-mock next to the test binary")
}

async fn add_codex_agent(s: &Server, name: &str, expose_internal_mcp: bool) -> String {
    s.ok(
        "POST",
        "/acp/agents",
        Some(json!({
            "name": name,
            "transport": {
                "type": "stdio",
                "command": codex_mock_bin().display().to_string(),
                "args": ["app-server", "--listen", "stdio://"],
                "env": {}
            },
            "options": {
                "protocol": "codex_app_server",
                "expose_oort_internal_mcp": expose_internal_mcp
            }
        })),
    )
    .await["id"]
        .as_str()
        .unwrap()
        .to_string()
}

/// Like `Server::wait_for`, for longer: a turn ending while a goal is active waits for the goal's
/// next turn (#183), which the mock does not run unless asked to.
async fn wait_long(s: &Server, id: &str, pred: impl Fn(&Value) -> bool) -> Value {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let d = s.get(&format!("/sessions/{id}")).await;
        if pred(&d) {
            return d;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "condition not reached: {d}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

fn assistant_text(d: &Value) -> String {
    d["raw"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "assistant")
        .flat_map(|m| m["content"].as_array().unwrap().clone())
        .filter_map(|p| p["text"].as_str().map(str::to_string))
        .collect::<Vec<_>>()
        .join("")
}

#[tokio::test]
async fn probe_and_presets_advertise_codex_app_server() {
    let ws = temp_dir("codex-probe");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;

    let presets = s.ok("GET", "/acp/presets", None).await;
    assert!(
        presets
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["id"] == "codex-app-server"),
        "expected codex-app-server preset in {presets}"
    );

    let agent_id = add_codex_agent(&s, "Codex Direct", false).await;
    let probe = s
        .ok("POST", &format!("/acp/agents/{agent_id}/test"), None)
        .await;
    assert_eq!(probe["ok"], true, "probe failed: {probe}");
    assert_eq!(probe["capabilities"]["protocol"], "codex_app_server");
    assert_eq!(probe["capabilities"]["goal"], true);
    assert_eq!(probe["capabilities"]["steering"], true);
    assert!(
        probe["config_options"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["id"] == "model"),
        "missing model config option in {probe}"
    );
    assert!(
        probe["config_options"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["id"] == "reasoning_effort"),
        "missing reasoning_effort config option in {probe}"
    );
}

#[tokio::test]
async fn end_to_end_turn_streaming_tools_plan_usage_and_approvals() {
    let ws = temp_dir("codex-e2e");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent_id = add_codex_agent(&s, "Codex E2E", false).await;

    let id = s
        .create(json!({
            "acp_agent_id": agent_id,
            "message": "plan cmd edit collab mcp",
            "workspace_root": ws.display().to_string(),
            "approval_policy": "always_ask",
        }))
        .await;

    // Approve both `commandExecution` and `fileChange` requests as they arrive.
    let mut approved_ids = std::collections::BTreeSet::new();
    let d = loop {
        let cur = s
            .wait_for(&id, |d| {
                status(d) == "idle"
                    || (status(d) == "needs_approval"
                        && d["pending_approvals"].as_array().is_some_and(|arr| {
                            arr.iter().any(|p| {
                                p["call"]["id"]
                                    .as_str()
                                    .is_some_and(|cid| !approved_ids.contains(cid))
                            })
                        }))
            })
            .await;
        if status(&cur) == "needs_approval" {
            let pending = cur["pending_approvals"].as_array().unwrap();
            for p in pending {
                let cid = p["call"]["id"].as_str().unwrap().to_string();
                if approved_ids.insert(cid.clone()) {
                    s.ok(
                        "POST",
                        &format!("/sessions/{id}/input"),
                        Some(json!({
                            "type": "approval",
                            "call_id": cid,
                            "decision": "answer",
                            "content": "allow_once"
                        })),
                    )
                    .await;
                }
            }
        } else {
            break cur;
        }
    };
    let approved_count = approved_ids.len();

    assert!(
        approved_count >= 2,
        "expected >= 2 approvals, got {approved_count}"
    );
    let text = assistant_text(&d);
    assert!(text.contains("cmd:accept"), "unexpected text: {text}");
    assert!(text.contains("edit:accept"), "unexpected text: {text}");
    assert_eq!(d["acp"]["protocol"], "codex_app_server");
    assert_eq!(d["acp"]["usage"]["used"], 150);
    assert_eq!(d["acp"]["usage"]["size"], 200_000);
}

#[tokio::test]
async fn native_goal_control_lifecycle_and_acp_view() {
    let ws = temp_dir("codex-goal");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent_id = add_codex_agent(&s, "Codex Goal", false).await;

    let id = s
        .create(json!({
            "acp_agent_id": agent_id,
            "message": "hello",
            "workspace_root": ws.display().to_string(),
            "approval_policy": "auto_all",
        }))
        .await;
    let _ = s.wait_for(&id, |d| status(d) == "idle").await;

    // Set goal
    let d = s
        .ok(
            "POST",
            &format!("/sessions/{id}/acp/goal"),
            Some(json!({ "action": "set", "objective": "Ship Phase 3" })),
        )
        .await;
    assert_eq!(d["acp"]["goal"]["objective"], "Ship Phase 3");
    assert_eq!(d["acp"]["goal"]["status"], "active");
    assert_eq!(d["acp"]["goal_capability"]["version"], 1);

    // Pause goal
    let d = s
        .ok(
            "POST",
            &format!("/sessions/{id}/acp/goal"),
            Some(json!({ "action": "pause" })),
        )
        .await;
    assert_eq!(d["acp"]["goal"]["status"], "paused");

    // Resume goal
    let d = s
        .ok(
            "POST",
            &format!("/sessions/{id}/acp/goal"),
            Some(json!({ "action": "resume" })),
        )
        .await;
    assert_eq!(d["acp"]["goal"]["status"], "active");

    // Clear goal
    let d = s
        .ok(
            "POST",
            &format!("/sessions/{id}/acp/goal"),
            Some(json!({ "action": "clear" })),
        )
        .await;
    assert!(d["acp"].get("goal").is_none() || d["acp"]["goal"].is_null());
}

#[tokio::test]
async fn mid_turn_steer_and_interrupt() {
    let ws = temp_dir("codex-steer");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent_id = add_codex_agent(&s, "Codex Steer", false).await;

    let id = s
        .create(json!({
            "acp_agent_id": agent_id,
            "message": "slow",
            "workspace_root": ws.display().to_string(),
            "approval_policy": "auto_all",
        }))
        .await;
    // Wait until turn is running and has emitted initial delta.
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;

    // Send mid-turn steer message
    s.steer(&id, "focus on tests").await;

    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("steered:focus on tests")
        })
        .await;
    assert!(assistant_text(&d).contains("steered:focus on tests"));

    // Now start another slow turn and cancel it via turn/interrupt.
    s.steer(&id, "slow").await;
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let _ = s
        .send("POST", &format!("/sessions/{id}/cancel"), None)
        .await;
    let d = s.wait_for(&id, |d| status(d) == "idle").await;
    assert_eq!(status(&d), "idle");
}

#[tokio::test]
async fn slash_commands_map_to_codex_requests() {
    let ws = temp_dir("codex-commands");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent_id = add_codex_agent(&s, "Codex Commands", false).await;

    let id = s
        .create(json!({
            "acp_agent_id": agent_id,
            "message": "/review",
            "workspace_root": ws.display().to_string(),
            "approval_policy": "auto_all",
        }))
        .await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("no issues found")
        })
        .await;
    assert!(assistant_text(&d).contains(r#"Review of {"type":"uncommittedChanges"}"#));
    let names: Vec<&str> = d["acp"]["commands"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["name"].as_str())
        .collect();
    assert_eq!(names, ["review", "compact", "plan", "goal", "lint"]);

    // A skill leads the input; the rest of the line follows it.
    s.steer(&id, "/lint src").await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("echo:skill:lint")
        })
        .await;
    assert!(assistant_text(&d).contains("echo:skill:lint\nsrc"));

    // `/plan` switches to Plan mode, which the picker shows and later turns keep.
    s.steer(&id, "/plan draft it").await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("echo:[plan] draft it")
        })
        .await;
    let mode = d["acp"]["config_options"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["id"] == "collaboration_mode")
        .unwrap()["current_value"]
        .clone();
    assert_eq!(mode, "plan");

    s.steer(&id, "/goal ship it").await;
    let d = wait_long(&s, &id, |d| {
        status(d) == "idle" && assistant_text(d).contains("Goal set: ship it")
    })
    .await;
    assert_eq!(d["acp"]["goal"]["objective"], "ship it");

    s.steer(&id, "/compact").await;
    let d = wait_long(&s, &id, |d| status(d) == "idle" && d["message_count"] == 10).await;
    assert!(!assistant_text(&d).contains("echo:/compact"));
}

#[tokio::test]
async fn rate_limits_reach_the_session_view_and_merge_sparse_updates() {
    let ws = temp_dir("codex-quota");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent_id = add_codex_agent(&s, "Codex Quota", false).await;

    let id = s
        .create(json!({
            "acp_agent_id": agent_id,
            "message": "quota",
            "workspace_root": ws.display().to_string(),
            "approval_policy": "auto_all",
        }))
        .await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && d["acp"]["rate_limits"]["primary"]["used_percent"] == 85.0
        })
        .await;
    let rl = &d["acp"]["rate_limits"];
    // The weekly window and plan come from `account/rateLimits/read` and survive the update.
    assert_eq!(rl["secondary"]["used_percent"], 4.0);
    assert_eq!(rl["secondary"]["window_minutes"], 10080);
    assert_eq!(rl["primary"]["resets_at"], 1_900_000_000);
    assert_eq!(rl["plan_type"], "plus");
}

#[tokio::test]
async fn failed_turn_shows_the_codex_error() {
    let ws = temp_dir("codex-failed");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent_id = add_codex_agent(&s, "Codex Failed", false).await;

    let id = s
        .create(json!({
            "acp_agent_id": agent_id,
            "message": "bad_model",
            "workspace_root": ws.display().to_string(),
            "approval_policy": "auto_all",
        }))
        .await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("model is not supported")
        })
        .await;
    assert!(
        assistant_text(&d).contains("The agent failed: The 'x' model is not supported."),
        "{}",
        assistant_text(&d)
    );
}

#[tokio::test]
async fn mcp_cli_overrides_inject_oort_internal_mcp_bridge() {
    let ws = temp_dir("codex-mcp");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent_id = add_codex_agent(&s, "Codex MCP", true).await;

    let id = s
        .create(json!({
            "acp_agent_id": agent_id,
            "message": "echo_args",
            "workspace_root": ws.display().to_string(),
            "approval_policy": "auto_all",
        }))
        .await;
    let d = s.wait_for(&id, |d| status(d) == "idle").await;
    let text = assistant_text(&d);
    assert!(
        text.contains("mcp_servers.oort.url="),
        "expected internal MCP -c override in args, got: {text}"
    );
    assert!(
        text.contains("/api/acp/mcp/"),
        "expected bridge URL in args, got: {text}"
    );
}

#[tokio::test]
async fn thread_fork_list_and_logout() {
    let ws = temp_dir("codex-fork");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent_id = add_codex_agent(&s, "Codex Fork", false).await;

    let id = s
        .create(json!({
            "acp_agent_id": agent_id,
            "message": "hello fork",
            "workspace_root": ws.display().to_string(),
            "approval_policy": "auto_all",
        }))
        .await;
    let d = s.wait_for(&id, |d| status(d) == "idle").await;
    let orig_tid = d["acp"]["acp_session_id"].as_str().unwrap().to_string();

    let forked = s
        .ok("POST", &format!("/sessions/{id}/fork"), Some(json!({})))
        .await;
    let forked_id = forked["id"].as_str().unwrap().to_string();
    let forked_detail = s.ok("GET", &format!("/sessions/{forked_id}"), None).await;
    let forked_tid = forked_detail["acp"]["acp_session_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_ne!(forked_tid, orig_tid);

    let listed = s
        .ok("GET", &format!("/acp/agents/{agent_id}/sessions"), None)
        .await;
    assert_eq!(listed["can_fork"], true);
    assert_eq!(listed["can_load"], true);

    let logout = s
        .ok("POST", &format!("/acp/agents/{agent_id}/logout"), None)
        .await;
    assert_eq!(logout["ok"], true);
}

#[tokio::test]
async fn auto_approval_review_and_live_command_output_stream() {
    let ws = temp_dir("codex-review-stream");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent_id = add_codex_agent(&s, "Codex Live", false).await;

    let id = s
        .create(json!({
            "acp_agent_id": agent_id,
            "message": "hello",
            "workspace_root": ws.display().to_string(),
            "approval_policy": "auto_all",
        }))
        .await;
    let _ = s.wait_for(&id, |d| status(d) == "idle").await;

    // Subscribe to the session SSE stream before triggering the turn so we capture live deltas.
    let sse = reqwest::get(format!("{}/sessions/{id}/events", s.base))
        .await
        .unwrap();
    assert!(sse.status().is_success());

    s.steer(&id, "auto_review stream_cmd").await;

    let events = read_sse(sse, |evs| {
        evs.iter().any(|e| e["event"]["event"] == "completed")
    })
    .await;

    let deltas: Vec<&str> = events
        .iter()
        .filter(|e| e["event"]["event"] == "tool_output_delta")
        .filter_map(|e| e["event"]["delta"].as_str())
        .collect();
    assert!(
        deltas.contains(&"part1\n") && deltas.contains(&"part2\n"),
        "expected live tool_output_delta chunks for commandExecution, got: {deltas:?}"
    );

    let d = s.wait_for(&id, |d| status(d) == "idle").await;
    let call_names: Vec<&str> = d["raw"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "assistant")
        .flat_map(|m| m["content"].as_array().unwrap())
        .filter(|p| p["kind"] == "tool_call")
        .filter_map(|p| p["name"].as_str())
        .collect();
    assert!(
        call_names.contains(&"Auto-approval review: git status"),
        "expected auto-approval review entry in timeline, got: {call_names:?}"
    );

    let tool_results = results(&d);
    assert!(
        tool_results.iter().any(|r| {
            r["content"].as_str().is_some_and(|c| {
                c.contains("approved · risk: low") && c.contains("Read-only workspace status check")
            })
        }),
        "expected auto-approval review result details, got: {tool_results:?}"
    );
    assert!(
        tool_results.iter().any(|r| {
            r["content"]
                .as_str()
                .is_some_and(|c| c.contains("part1") && c.contains("part2"))
        }),
        "expected streamed command output fallback when aggregatedOutput is empty, got: {tool_results:?}"
    );
}

#[tokio::test]
async fn tool_request_user_input_round_trips_answers_via_elicitation() {
    let ws = temp_dir("codex-ask-input");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent_id = add_codex_agent(&s, "Codex Ask", false).await;

    let id = s
        .create(json!({
            "acp_agent_id": agent_id,
            "message": "ask_input",
            "workspace_root": ws.display().to_string(),
            "approval_policy": "auto_all",
        }))
        .await;

    let waiting = s
        .wait_for(&id, |d| {
            status(d) == "needs_approval"
                && d["pending_approvals"]
                    .as_array()
                    .is_some_and(|arr| !arr.is_empty())
        })
        .await;
    let pending = &waiting["pending_approvals"][0];
    assert_eq!(pending["call"]["name"], "ask_user");
    let schema = &pending["call"]["arguments"]["elicitation"]["schema"];
    assert_eq!(schema["properties"]["db"]["x-allow-other"], true);
    assert_eq!(
        schema["properties"]["db"]["oneOf"][0]["description"],
        "Local embedded database"
    );
    assert_eq!(schema["properties"]["token"]["format"], "password");

    let call_id = pending["call"]["id"].as_str().unwrap();
    let answer_payload = json!({
        "action": "accept",
        "content": {
            "db": "DuckDB",
            "token": "s3cr3t"
        }
    })
    .to_string();
    s.ok(
        "POST",
        &format!("/sessions/{id}/input"),
        Some(json!({
            "type": "approval",
            "call_id": call_id,
            "decision": "answer",
            "content": answer_payload
        })),
    )
    .await;

    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("ask:DuckDB:s3cr3t")
        })
        .await;
    assert!(assistant_text(&d).contains("ask:DuckDB:s3cr3t"));
    // The secret answer reaches Codex but is never kept in the chat history.
    let tool_results = d["raw"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "tool")
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        tool_results.contains("db: DuckDB"),
        "expected the answer in the chat, got: {tool_results}"
    );
    assert!(
        !tool_results.contains("s3cr3t"),
        "secret answer leaked into the chat: {tool_results}"
    );
}

/// #181: a v2 subagent's thread is mirrored into a read-only child session linked to the card
/// that shows it, with its task and follow-up (read from the rollout) as user messages.
#[tokio::test]
async fn subagent_threads_become_shadow_child_sessions() {
    let ws = temp_dir("codex-subagent");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent_id = add_codex_agent(&s, "Codex Sub", false).await;

    let id = s
        .create(json!({
            "acp_agent_id": agent_id,
            "message": "hello",
            "workspace_root": ws.display().to_string(),
        }))
        .await;
    s.wait_for(&id, |d| status(d) == "idle").await;
    let events = reqwest::get(format!("{}/sessions/{id}/events", s.base))
        .await
        .unwrap();
    s.steer(&id, "subagent").await;
    // The child's work streams live on the parent, as `subagent` events of the card.
    let ev = read_sse(events, |ev| {
        ev.iter()
            .filter(|e| {
                e["event"]["event"] == "subagent" && e["event"]["inner"]["event"] == "completed"
            })
            .count()
            >= 2
    })
    .await;
    let sub: Vec<&Value> = ev
        .iter()
        .filter(|e| e["event"]["event"] == "subagent")
        .map(|e| &e["event"])
        .collect();
    assert!(
        sub.iter()
            .all(|e| e["profile"] == "codex:/root/research" && e["sub_session_id"].is_string()),
        "{sub:?}"
    );
    let live_text: String = sub
        .iter()
        .filter(|e| e["inner"]["event"] == "text_delta")
        .filter_map(|e| e["inner"]["delta"].as_str())
        .collect();
    assert_eq!(live_text, "It is MIT.No NOTICE file.");
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("subagent done")
        })
        .await;

    // One card for the three activity items, finished with the subagent's last answer.
    let calls: Vec<Value> = d["raw"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|m| m["content"].as_array().unwrap().clone())
        .filter(|p| p["kind"] == "tool_call" && p["name"] == "codex_subagent:activity")
        .collect();
    assert_eq!(calls.len(), 1, "expected one subagent card: {}", d["raw"]);
    let call_id = calls[0]["id"].as_str().unwrap().to_string();
    let result = d["raw"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|m| m["content"].as_array().unwrap().clone())
        .find(|p| p["kind"] == "tool_result" && p["tool_call_id"] == call_id.as_str())
        .expect("card result");
    assert_eq!(result["content"], "No NOTICE file.");

    let children = s.ok("GET", &format!("/sessions/{id}/children"), None).await;
    let children = children.as_array().unwrap();
    assert_eq!(
        children.len(),
        1,
        "expected one child session: {children:?}"
    );
    let child_id = children[0]["id"].as_str().unwrap();
    let c = s.wait_for(child_id, |c| status(c) == "idle").await;
    assert_eq!(c["lineage"]["parent_tool_call_id"], call_id.as_str());
    let roles_texts: Vec<(String, String)> = c["raw"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| {
            let text = m["content"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|p| p["text"].as_str())
                .collect::<String>();
            (m["role"].as_str().unwrap().to_string(), text)
        })
        .collect();
    let users: Vec<&str> = roles_texts
        .iter()
        .filter(|(r, _)| r == "user")
        .map(|(_, t)| t.as_str())
        .collect();
    assert_eq!(users, ["Find the project license", "Also check NOTICE"]);
    let said: String = roles_texts
        .iter()
        .filter(|(r, _)| r == "assistant")
        .map(|(_, t)| t.as_str())
        .collect();
    assert!(
        said.contains("It is MIT.") && said.contains("No NOTICE file."),
        "{said}"
    );
    // Its command ran as a tool call of the child, not the parent.
    assert!(
        c["raw"].to_string().contains("cat LICENSE"),
        "child misses its command: {}",
        c["raw"]
    );

    // The child is read-only.
    let r = s
        .send(
            "POST",
            &format!("/sessions/{child_id}/input"),
            Some(json!({ "type": "steer", "text": "hi" })),
        )
        .await;
    assert_eq!(r.status(), 409);
    // Asked again in a later turn: a card of its own, live and traced to the same child.
    let events = reqwest::get(format!("{}/sessions/{id}/events", s.base))
        .await
        .unwrap();
    s.steer(&id, "followup").await;
    let ev = read_sse(events, |ev| {
        ev.iter().any(|e| {
            e["event"]["event"] == "subagent" && e["event"]["inner"]["event"] == "completed"
        })
    })
    .await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("followup done")
        })
        .await;
    let parts: Vec<Value> = d["raw"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|m| m["content"].as_array().unwrap().clone())
        .collect();
    let cards: Vec<&Value> = parts
        .iter()
        .filter(|p| p["kind"] == "tool_call" && p["name"] == "codex_subagent:activity")
        .collect();
    assert_eq!(cards.len(), 2, "{}", d["raw"]);
    let second = cards[1]["id"].as_str().unwrap();
    assert_ne!(second, call_id);
    assert_eq!(cards[1]["arguments"]["subSessionId"], child_id);
    let live: Vec<&Value> = ev
        .iter()
        .filter(|e| e["event"]["event"] == "subagent")
        .map(|e| &e["event"])
        .collect();
    assert!(
        !live.is_empty() && live.iter().all(|e| e["tool_call_id"] == second),
        "{live:?}"
    );
    let result = parts
        .iter()
        .find(|p| p["kind"] == "tool_result" && p["tool_call_id"] == second)
        .expect("second card result");
    assert_eq!(result["content"], "README is fine.");
    let children = s.ok("GET", &format!("/sessions/{id}/children"), None).await;
    assert_eq!(children.as_array().unwrap().len(), 1);
    let c = s.wait_for(child_id, |c| status(c) == "idle").await;
    assert!(
        c["raw"].to_string().contains("And the README?"),
        "{}",
        c["raw"]
    );

    // Live capabilities keep the session list and fork available (as the probe does).
    let caps = &d["acp"]["capabilities"];
    assert_eq!(caps["list"], true, "{caps}");
    assert_eq!(caps["fork"], true, "{caps}");
}

/// #181: Codex names a new thread itself on an ephemeral thread; nothing of that turn reaches the
/// session, and a title the user chose is kept.
#[tokio::test]
async fn codex_generates_the_thread_title_on_an_ephemeral_thread() {
    let ws = temp_dir("codex-title");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent_id = add_codex_agent(&s, "Codex Title", false).await;

    let id = s
        .create(json!({
            "acp_agent_id": agent_id,
            "message": "Refactor the parser module please",
            "workspace_root": ws.display().to_string(),
        }))
        .await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && d["title"] == "Title: Refactor the parser"
        })
        .await;
    let text = assistant_text(&d);
    assert_eq!(text, "echo:Refactor the parser module please");
    assert!(!d["raw"].to_string().contains("Title:"), "{}", d["raw"]);

    // A title chosen at creation is the user's: no generated one replaces it.
    let id = s
        .create(json!({
            "acp_agent_id": agent_id,
            "title": "Mine",
            "message": "Another conversation here",
            "workspace_root": ws.display().to_string(),
        }))
        .await;
    s.wait_for(&id, |d| status(d) == "idle").await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(s.get(&format!("/sessions/{id}")).await["title"], "Mine");
}

/// A goal Codex pursues over several turns of its own (#183) is one running turn in Oort: no
/// "completed" in between (the session never goes idle, so nothing notifies), not even across a
/// pause longer than the quiet heuristic, and each turn's text stays a message of its own.
#[tokio::test]
async fn a_multi_turn_goal_stays_running_until_the_goal_ends() {
    let ws = temp_dir("codex-goal-run");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent_id = add_codex_agent(&s, "Codex Goal Run", false).await;
    let id = s
        .create(json!({
            "acp_agent_id": agent_id,
            "message": "goal_run",
            "workspace_root": ws.display().to_string(),
            "approval_policy": "auto_all",
        }))
        .await;

    let mut ran = false;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let d = loop {
        let d = s.get(&format!("/sessions/{id}")).await;
        let text = assistant_text(&d);
        match status(&d) {
            "running" => ran = true,
            "idle" if ran => {
                assert!(
                    text.contains("Goal step 2."),
                    "idle before the goal ended: {text}"
                );
                break d;
            }
            _ => {}
        }
        assert!(
            std::time::Instant::now() < deadline,
            "goal never finished: {d}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    };
    let texts: Vec<String> = d["raw"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "assistant")
        .flat_map(|m| m["content"].as_array().unwrap().clone())
        .filter_map(|p| p["text"].as_str().map(str::to_string))
        .collect();
    assert_eq!(
        texts,
        ["echo:goal_run", "Goal step 1.", "Goal step 2."],
        "{d}"
    );
    s.stop().await;
}

/// Codex's transient notices reach the chat (#183): warnings, a model reroute and a failed hook as
/// `notice` events, a retry as the waiting status; an approval Codex resolved by itself
/// (`serverRequest/resolved`) takes its card away.
#[tokio::test]
async fn notices_retries_and_resolved_requests_reach_the_chat() {
    let ws = temp_dir("codex-notices");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent_id = add_codex_agent(&s, "Codex Notices", false).await;
    let id = s
        .create(json!({
            "acp_agent_id": agent_id,
            "message": "hello",
            "workspace_root": ws.display().to_string(),
            "approval_policy": "always_ask",
        }))
        .await;
    let _ = s.wait_for(&id, |d| status(d) == "idle").await;
    let sse = reqwest::get(format!("{}/sessions/{id}/events", s.base))
        .await
        .unwrap();

    s.steer(&id, "notices").await;
    let d = s.wait_for(&id, |d| status(d) == "needs_approval").await;
    assert_eq!(d["pending_approvals"].as_array().unwrap().len(), 1, "{d}");
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("notices:done")
        })
        .await;
    assert!(d["pending_approvals"].as_array().unwrap().is_empty(), "{d}");

    let events = read_sse(sse, |evs| {
        evs.iter().any(|e| e["event"]["event"] == "completed")
    })
    .await;
    let notices: Vec<(String, String)> = events
        .iter()
        .filter(|e| e["event"]["event"] == "notice")
        .map(|e| {
            let e = &e["event"];
            (
                e["level"].as_str().unwrap().into(),
                e["message"].as_str().unwrap().into(),
            )
        })
        .collect();
    assert_eq!(
        notices,
        [
            ("warning".into(), "Heads up from Codex".into()),
            (
                "info".into(),
                "Codex switched from gpt-a to gpt-b (highRiskCyberActivity)".into()
            ),
            (
                "warning".into(),
                "The `preToolUse` hook failed: exit status 1".into()
            ),
        ],
        "{events:?}"
    );
    let waiting: Vec<&Value> = events
        .iter()
        .filter(|e| e["event"]["event"] == "waiting")
        .map(|e| &e["event"]["info"])
        .collect();
    assert_eq!(waiting[0]["kind"], "retrying", "{waiting:?}");
    assert_eq!(waiting[0]["target"], "Reconnecting... 1/5", "{waiting:?}");
    s.stop().await;
}

/// A question Codex resolves by itself as its turn ends leaves no card behind, wherever the
/// resolution lands (in the turn, after its `prompt` returned, or in the drain).
#[tokio::test]
async fn a_request_resolved_as_the_turn_ends_leaves_no_card() {
    let ws = temp_dir("codex-late-resolve");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent_id = add_codex_agent(&s, "Codex Late Resolve", false).await;
    let id = s
        .create(json!({
            "acp_agent_id": agent_id,
            "message": "hello",
            "workspace_root": ws.display().to_string(),
            "approval_policy": "always_ask",
        }))
        .await;
    let _ = s.wait_for(&id, |d| status(d) == "idle").await;
    for _ in 0..5 {
        let before = assistant_text(&s.get(&format!("/sessions/{id}")).await)
            .matches("late_resolve:done")
            .count();
        s.steer(&id, "late_resolve").await;
        let d = wait_long(&s, &id, |d| {
            assistant_text(d).matches("late_resolve:done").count() > before
                && status(d) != "running"
        })
        .await;
        // Settled: nothing is left waiting for an answer.
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        let d2 = s.get(&format!("/sessions/{id}")).await;
        assert_eq!(status(&d2), "idle", "{d}\n{d2}");
        assert!(
            d2["pending_approvals"].as_array().unwrap().is_empty(),
            "{d2}"
        );
    }
    s.stop().await;
}
