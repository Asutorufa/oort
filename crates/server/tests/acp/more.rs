use serde_json::{Value, json};

use super::*;

#[tokio::test]
async fn text_files_fall_back_to_plain_text_without_embedded_context() {
    let ws = temp_dir("acp-embed");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store.clone(), &ws, vec![]).await;
    let embeds = add_agent_with(&s, json!({}), json!({})).await;
    let plain = add_agent_with(&s, json!({ "OORT_ACP_MOCK_NO_EMBED": "1" }), json!({})).await;
    let file = upload_text(&s, "notes.txt", "remember the milk").await;
    let (_, d) = ask(&s, &embeds, &ws, "list blocks", vec![file]).await;
    assert!(
        assistant_text(&d).contains("[blocks: resource,text]"),
        "{}",
        assistant_text(&d)
    );
    let file = upload_text(&s, "notes.txt", "remember the milk").await;
    let (_, d) = ask(&s, &plain, &ws, "list blocks", vec![file]).await;
    let text = assistant_text(&d);
    assert!(text.contains("[blocks: text,text]"), "{text}");
    assert!(text.contains("<file name=\"notes.txt\">"), "{text}");
    s.stop().await;
}

/// `usage_update` feeds the context bar, `session_info_update` the title, and images the agent
/// sends (in its message and in tool results) are kept as attachments.
#[tokio::test]
async fn thinking_after_text_starts_a_new_message() {
    let ws = temp_dir("acp-rethink");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store.clone(), &ws, vec![]).await;
    let agent = add_agent_with(&s, json!({}), json!({})).await;
    let (id, _) = ask(&s, &agent, &ws, "rethink", vec![]).await;
    let d = s.get(&format!("/sessions/{id}")).await;
    let texts: Vec<&str> = d["raw"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "assistant")
        .flat_map(|m| m["content"].as_array().unwrap())
        .filter(|p| p["kind"] == "text")
        .filter_map(|p| p["text"].as_str())
        .collect();
    // The dropped draft keeps its own part; its open backtick cannot swallow the answer.
    assert_eq!(texts.first(), Some(&"Draft `half"), "{texts:?}");
    assert!(
        texts
            .iter()
            .skip(1)
            .any(|t| t.contains("Echo:") && !t.contains("Draft")),
        "{texts:?}"
    );
    s.stop().await;
}

#[tokio::test]
async fn usage_title_and_images_reach_the_chat() {
    let ws = temp_dir("acp-info");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store.clone(), &ws, vec![]).await;
    let agent = add_agent_with(&s, json!({}), json!({})).await;
    let (id, _) = ask(&s, &agent, &ws, "usage title image", vec![]).await;
    let d = s.get(&format!("/sessions/{id}")).await;
    assert_eq!(d["context"]["tokens"], 53000, "{}", d["context"]);
    assert_eq!(d["context"]["max_tokens"], 200000);
    assert_eq!(d["acp"]["usage"]["cost"]["currency"], "USD");
    assert_eq!(d["title"], "Mock agent title");
    let images: Vec<&Value> = d["raw"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "assistant")
        .flat_map(|m| m["content"].as_array().unwrap())
        .filter(|p| p["kind"] == "image")
        .collect();
    assert_eq!(images.len(), 1, "{images:?}");
    assert_eq!(images[0]["source"]["type"], "attachment");
    assert_eq!(images[0]["source"]["media_type"], "image/png");
    let res = results(&d);
    assert!(
        res.iter().any(|r| r["content"]
            .as_str()
            .unwrap_or("")
            .contains("<oort_attachment>")),
        "{res:?}"
    );
    // A title the user chose is never replaced.
    s.ok(
        "PATCH",
        &format!("/sessions/{id}"),
        Some(json!({ "title": "Mine" })),
    )
    .await;
    s.steer(&id, "title again").await;
    s.wait_for(&id, |d| {
        status(d) == "idle" && assistant_text(d).contains("title again")
    })
    .await;
    assert_eq!(s.get(&format!("/sessions/{id}")).await["title"], "Mine");
    s.stop().await;
}

#[tokio::test]
async fn local_image_paths_in_the_answer_become_attachments() {
    use base64::Engine;
    let ws = temp_dir("acp-localimg");
    let png = base64::engine::general_purpose::STANDARD
        .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==")
        .unwrap();
    let file = ws.join("pixel.png");
    std::fs::write(&file, png).unwrap();
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store.clone(), &ws, vec![]).await;
    let agent = add_agent_with(&s, json!({}), json!({})).await;
    // The mock echoes the prompt, so its answer points at the file by absolute path.
    let prompt = format!(
        "![p]({0}) saved: [pixel.png](file://{0}) missing: ![m](/nowhere/x.png)",
        file.display()
    );
    let (id, _) = ask(&s, &agent, &ws, &prompt, vec![]).await;
    let d = s.get(&format!("/sessions/{id}")).await;
    let text = assistant_text(&d);
    assert!(!text.contains(&file.display().to_string()), "{text}");
    assert!(text.contains("![m](/nowhere/x.png)"), "{text}");
    let ids: Vec<&str> = text
        .match_indices("/api/attachments/")
        .map(|(i, m)| text[i + m.len()..].split(')').next().unwrap())
        .collect();
    assert_eq!(ids.len(), 2, "{text}");
    assert_eq!(ids[0], ids[1], "one copy per file");
    assert!(ids[0].ends_with("?inline=1"), "{text}");
    let r = s
        .send("GET", &format!("/attachments/{}", ids[0]), None)
        .await;
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers()["content-type"], "image/png");
    assert!(
        r.headers()["content-disposition"]
            .to_str()
            .unwrap()
            .starts_with("inline"),
        "{:?}",
        r.headers()["content-disposition"]
    );
    s.stop().await;
}

/// `elicitation/create` shows as an `ask_user` card; its JSON answer goes back to the agent.
#[tokio::test]
async fn elicitations_are_answered_through_the_ask_card() {
    let ws = temp_dir("acp-elicit");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store.clone(), &ws, vec![]).await;
    let agent = add_agent_with(&s, json!({}), json!({})).await;
    let id = s
        .create(json!({
            "acp_agent_id": agent,
            "message": "elicit please",
            "workspace_root": ws.display().to_string(),
            "approval_policy": "auto_readonly",
        }))
        .await;
    let d = s
        .wait_for(&id, |d| {
            !d["pending_approvals"].as_array().unwrap().is_empty()
        })
        .await;
    let p = &d["pending_approvals"][0];
    assert_eq!(p["kind"], "input");
    assert_eq!(p["call"]["name"], "ask_user");
    assert_eq!(p["call"]["arguments"]["question"], "Which color?");
    assert_eq!(p["call"]["arguments"]["elicitation"]["mode"], "form");
    assert_eq!(
        p["call"]["arguments"]["elicitation"]["schema"]["properties"]["color"]["enum"][1],
        "blue"
    );
    let call_id = p["call"]["id"].as_str().unwrap().to_string();
    s.ok(
        "POST",
        &format!("/sessions/{id}/input"),
        Some(
            json!({ "type": "approval", "call_id": call_id, "decision": "answer",
                     "content": r#"{"action":"accept","content":{"color":"blue","name":"Ann"}}"# }),
        ),
    )
    .await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("Echo:")
        })
        .await;
    let text = assistant_text(&d);
    assert!(
        text.contains(r#"Elicitation: accept {"color":"blue","name":"Ann"}"#),
        "{text}"
    );
    assert!(
        results(&d)
            .iter()
            .any(|r| r["content"] == "color: blue\nname: Ann")
    );

    // Declining.
    s.steer(&id, "elicit again").await;
    let d = s
        .wait_for(&id, |d| {
            !d["pending_approvals"].as_array().unwrap().is_empty()
        })
        .await;
    let call_id = d["pending_approvals"][0]["call"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    s.ok(
        "POST",
        &format!("/sessions/{id}/input"),
        Some(
            json!({ "type": "approval", "call_id": call_id, "decision": "answer",
                     "content": r#"{"action":"decline"}"# }),
        ),
    )
    .await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("elicit again")
        })
        .await;
    assert!(
        assistant_text(&d).contains("Elicitation: decline null"),
        "{}",
        assistant_text(&d)
    );
    s.stop().await;
}

/// An async `elicitation/create` (like `codex-acp`'s `request_user_input_async`, which finishes
/// `session/prompt` without waiting for an answer) stays open and answerable after the turn ends.
#[tokio::test]
async fn async_elicitations_stay_open_across_turn_end() {
    let ws = temp_dir("acp-async-elicit");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store.clone(), &ws, vec![]).await;
    let agent = add_agent_with(&s, json!({}), json!({})).await;
    let id = s
        .create(json!({
            "acp_agent_id": agent,
            "message": "asyncelicit please",
            "workspace_root": ws.display().to_string(),
            "approval_policy": "auto_readonly",
        }))
        .await;
    // The prompt finishes (`Echo: asyncelicit please`), yet the elicitation card remains pending
    // rather than being cancelled with `INTERRUPTED_TOOL_RESULT`.
    let d = s
        .wait_for(&id, |d| {
            status(d) == "needs_approval"
                && !d["pending_approvals"].as_array().unwrap().is_empty()
                && assistant_text(d).contains("Echo: asyncelicit please")
        })
        .await;
    let p = &d["pending_approvals"][0];
    assert_eq!(p["kind"], "input");
    assert_eq!(p["call"]["name"], "ask_user");
    assert!(
        results(&d).is_empty(),
        "elicitation must not be closed as interrupted: {:?}",
        results(&d)
    );
    let call_id = p["call"]["id"].as_str().unwrap().to_string();

    // Answering after the turn ended delivers the reply and streams the agent's follow-up turn.
    s.ok(
        "POST",
        &format!("/sessions/{id}/input"),
        Some(json!({
            "type": "approval",
            "call_id": call_id,
            "decision": "answer",
            "content": r#"{"action":"accept","content":{"question_0":"Blue"}}"#
        })),
    )
    .await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle"
                && assistant_text(d).contains(r#"Async elicitation: accept {"question_0":"Blue"}."#)
        })
        .await;
    assert!(
        results(&d).iter().any(|r| {
            r["tool_call_id"] == call_id
                && r["content"] == "question_0: Blue"
                && r["is_error"] == false
        }),
        "expected answered result: {:?}",
        results(&d)
    );

    // Sending a new message instead of answering cancels the pending async elicitation cleanly.
    s.steer(&id, "asyncelicit second").await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "needs_approval"
                && !d["pending_approvals"].as_array().unwrap().is_empty()
                && assistant_text(d).contains("Echo: asyncelicit second")
        })
        .await;
    let second_call_id = d["pending_approvals"][0]["call"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    s.steer(&id, "never mind").await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("Echo: never mind")
        })
        .await;
    assert!(
        results(&d).iter().any(|r| {
            r["tool_call_id"] == second_call_id
                && r["content"] == "cancelled"
                && r["is_error"] == true
        }),
        "expected cancelled result for superseded elicitation: {:?}",
        results(&d)
    );
    s.stop().await;
}

/// While an async `elicitation/create` is open and the agent keeps working (calling tools and
/// running), the elicitation card must stay in `pending_approvals` (not greyed out) and mid-turn
/// steered messages must appear in the history immediately rather than waiting for turn end.
#[tokio::test]
async fn async_elicitation_stays_pending_during_tools_and_shows_mid_turn_steers() {
    let ws = temp_dir("acp-async-elicit-tool-steer");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent = add_agent(&s, json!({ "OORT_ACP_MOCK_STEERING": "1" })).await;
    let id = s
        .create(json!({
            "acp_agent_id": agent,
            "message": "asyncelicit worktool slow",
            "workspace_root": ws.display().to_string(),
            "approval_policy": "auto_readonly",
        }))
        .await;

    // Wait until the tool call after `elicitation/create` has completed while the turn is still
    // running (`Echo:` has not been emitted yet). The elicitation must remain pending.
    let d = s
        .wait_for(&id, |d| {
            results(d).iter().any(|r| r["content"] == "2026-12-08")
                && !assistant_text(d).contains("Echo:")
        })
        .await;
    assert_eq!(
        status(&d),
        "needs_approval",
        "tool execution must not overwrite AwaitingApproval"
    );
    let pending = d["pending_approvals"].as_array().unwrap();
    assert_eq!(
        pending.len(),
        1,
        "expected elicitation still pending: {pending:?}"
    );
    assert_eq!(pending[0]["kind"], "input");
    assert_eq!(pending[0]["call"]["name"], "ask_user");
    let call_id = pending[0]["call"]["id"].as_str().unwrap().to_string();

    // Send a mid-turn follow-up while the elicitation is still unanswered and the turn is running:
    // it must appear in the chat history immediately (before `Echo:`), without cancelling or
    // hiding the pending elicitation card.
    s.steer(&id, "follow up while asking").await;
    let d = s
        .wait_for(&id, |d| {
            user_texts(d).iter().any(|t| t == "follow up while asking")
                && !assistant_text(d).contains("Echo:")
        })
        .await;
    assert_eq!(status(&d), "needs_approval");
    assert_eq!(d["pending_approvals"][0]["call"]["id"], call_id);

    // Answering the elicitation mid-turn works and commits the answer cleanly.
    s.ok(
        "POST",
        &format!("/sessions/{id}/input"),
        Some(json!({
            "type": "approval",
            "call_id": call_id,
            "decision": "answer",
            "content": r#"{"action":"accept","content":{"question_0":"Red"}}"#
        })),
    )
    .await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle"
                && assistant_text(d).contains("Echo: asyncelicit worktool slow")
                && assistant_text(d).contains("Steered: follow up while asking.")
        })
        .await;
    assert!(
        results(&d).iter().any(|r| {
            r["tool_call_id"] == call_id
                && r["content"] == "question_0: Red"
                && r["is_error"] == false
        }),
        "expected answered result: {:?}",
        results(&d)
    );
    s.stop().await;
}

/// Idle eviction must not close an ACP agent while a turn runs longer than `idle_ttl_secs`.
#[tokio::test]
async fn idle_eviction_does_not_kill_active_long_turn() {
    let ws = temp_dir("acp-idle-busy");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store.clone(), &ws, vec![]).await;
    let agent = add_agent_with(&s, json!({}), json!({ "idle_ttl_secs": 1 })).await;
    // Turn 1 schedules the 1s idle eviction task.
    let (id, _) = ask(&s, &agent, &ws, "first", vec![]).await;
    // Turn 2 (`slow`) runs ~5s (> 1s `idle_ttl_secs`) and must finish without being evicted.
    s.steer(&id, "slow").await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("Echo: slow")
        })
        .await;
    assert!(
        d["last_error"].is_null(),
        "long turn should not fail due to idle eviction: {}",
        d["last_error"]
    );
    s.stop().await;
}

/// An agent with `session/resume` is reattached without a replay, and `session/close` is sent
/// before its connection is closed; a new agent session gets `default_model` and
/// `default_thought_level`.
#[tokio::test]
async fn resume_close_and_default_model() {
    let ws = temp_dir("acp-resume");
    let log = ws.join("methods.log");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store.clone(), &ws, vec![]).await;
    let agent = add_agent_with(
        &s,
        json!({ "OORT_ACP_MOCK_RESUME": "1", "OORT_ACP_MOCK_LOG": log.display().to_string() }),
        json!({ "default_model": "mock-smart", "default_thought_level": "high" }),
    )
    .await;
    let (id, d) = ask(&s, &agent, &ws, "hello", vec![]).await;
    let option = |id: &str| {
        d["acp"]["config_options"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["id"] == id)
            .cloned()
            .unwrap()
    };
    assert_eq!(option("model")["current_value"], "mock-smart");
    assert_eq!(option("thought_level")["current_value"], "high");
    s.manager.acp().evict(&id).await;
    let methods = std::fs::read_to_string(&log).unwrap();
    assert!(methods.lines().any(|m| m == "session/close"), "{methods}");
    s.steer(&id, "again").await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("Echo: again")
        })
        .await;
    let methods = std::fs::read_to_string(&log).unwrap();
    assert!(methods.lines().any(|m| m == "session/resume"), "{methods}");
    assert!(!methods.lines().any(|m| m == "session/load"), "{methods}");
    assert!(!assistant_text(&d).contains("earlier answer"));
    // The chat's own choices win over `default_model` on later sessions (it was resumed here).
    s.stop().await;
}

/// A chat with no recorded model or thought level (created before #235, or before the agent was
/// probed) gets the agent's defaults on `session/resume` too, and keeps them recorded.
#[tokio::test]
async fn resumed_session_gets_and_records_the_agent_defaults() {
    let ws = temp_dir("acp-resume-defaults");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store.clone(), &ws, vec![]).await;
    let agent = add_agent_with(
        &s,
        json!({ "OORT_ACP_MOCK_RESUME": "1" }),
        json!({ "default_model": "mock-smart", "default_thought_level": "high" }),
    )
    .await;
    let (id, _) = ask(&s, &agent, &ws, "hello", vec![]).await;
    let binding = s.manager.acp_binding(&id).await;
    assert_eq!(binding.acp_config["model"], "mock-smart");
    assert_eq!(binding.acp_config["thought_level"], "high");
    for config_id in ["model", "thought_level"] {
        s.manager
            .registry()
            .acp_agents
            .set_acp_config(&id, config_id, None)
            .await
            .unwrap();
    }
    s.manager.acp().evict(&id).await;
    s.steer(&id, "again").await;
    s.wait_for(&id, |d| {
        status(d) == "idle" && assistant_text(d).contains("Echo: again")
    })
    .await;
    let binding = s.manager.acp_binding(&id).await;
    assert_eq!(binding.acp_config["model"], "mock-smart");
    assert_eq!(binding.acp_config["thought_level"], "high");
    s.stop().await;
}

/// With `auto_restart` off, an agent that exited is started again only on Retry.
#[tokio::test]
async fn an_exited_agent_waits_for_retry_without_auto_restart() {
    let ws = temp_dir("acp-restart");
    let log = ws.join("methods.log");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store.clone(), &ws, vec![]).await;
    let agent = add_agent_with(
        &s,
        json!({ "OORT_ACP_MOCK_LOG": log.display().to_string() }),
        json!({ "auto_restart": false }),
    )
    .await;
    let (id, _) = ask(&s, &agent, &ws, "hello", vec![]).await;
    s.steer(&id, "crash now").await;
    s.wait_for(&id, |d| !d["last_error"].is_null()).await;
    s.steer(&id, "still there?").await;
    let d = s
        .wait_for(&id, |d| {
            d["last_error"]["message"]
                .as_str()
                .is_some_and(|m| m.contains("automatic restart is off"))
        })
        .await;
    assert!(!assistant_text(&d).contains("Echo: crash now"));
    s.ok("POST", &format!("/sessions/{id}/retry"), None).await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("still there?")
        })
        .await;
    assert!(d["last_error"].is_null(), "{}", d["last_error"]);
    s.stop().await;
}

/// Two permission requests sent at once are shown one after the other, and both answers reach
/// the agent (the second is not cancelled while the first card is up).
#[tokio::test]
async fn parallel_permission_requests_are_answered_in_turn() {
    let ws = temp_dir("acp-parallel");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store.clone(), &ws, vec![]).await;
    let agent = add_agent_with(&s, json!({}), json!({})).await;
    let id = s
        .create(json!({
            "acp_agent_id": agent,
            "message": "run parallel",
            "workspace_root": ws.display().to_string(),
            "approval_policy": "auto_readonly",
        }))
        .await;
    let mut seen = Vec::new();
    for _ in 0..2 {
        let d = s
            .wait_for(&id, |d| {
                status(d) == "needs_approval"
                    && d["pending_approvals"]
                        .as_array()
                        .is_some_and(|a| a.len() == 1 && !seen.contains(&a[0]["call"]["id"]))
            })
            .await;
        let call_id = d["pending_approvals"][0]["call"]["id"].clone();
        seen.push(call_id.clone());
        s.ok(
            "POST",
            &format!("/sessions/{id}/input"),
            Some(json!({ "type": "approval", "call_id": call_id, "decision": "answer", "content": "allow_once" })),
        )
        .await;
    }
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("Parallel outcomes:")
        })
        .await;
    assert!(
        assistant_text(&d).contains("Parallel outcomes: allow,allow."),
        "{}",
        assistant_text(&d)
    );
    assert_ne!(seen[0], seen[1]);
    s.stop().await;
}

#[tokio::test]
async fn acp_terminal_delegation_round_trip() {
    if !cfg!(unix) {
        return;
    }
    let ws = temp_dir("acp-terminal");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store.clone(), &ws, vec![]).await;
    let agent = add_agent(&s, json!({})).await;
    let id = s
        .create(json!({
            "acp_agent_id": agent,
            "workspace_root": ws.display().to_string(),
            "message": "terminal",
            "approval_policy": "auto_all",
        }))
        .await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("terminal_id=")
        })
        .await;
    let text = assistant_text(&d);
    assert!(text.contains("exit=Some(0)"), "{text}");
    assert!(text.contains("hello-pty"), "{text}");
    assert!(text.contains("step 2"), "{text}");
    assert!(!text.contains("\x1b["), "ANSI not stripped: {text}");

    // The exited ACP terminal tab stays inspectable in the session's terminal list.
    let list = s
        .ok("GET", &format!("/terminal/sessions?session_id={id}"), None)
        .await;
    let arr = list.as_array().expect("terminal list array");
    assert!(
        arr.iter()
            .any(|t| t["origin"] == "acp" && t["status"] == "exited" && t["exit_code"] == 0),
        "expected retained acp terminal tab, got: {list}"
    );
    s.stop().await;
}
/// Slash commands sent to an ACP session (such as agent-provided `/goal` or `/compact`) are
/// forwarded to the agent verbatim rather than parsed as native Oort skills or `/compact`.
#[tokio::test]
async fn slash_commands_pass_through_to_acp_agent() {
    let ws = temp_dir("acp-slash");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent = add_agent(&s, json!({})).await;
    let (id, _) = ask(&s, &agent, &ws, "hello", vec![]).await;

    s.steer(&id, "/goal analyze the options").await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("Echo: /goal analyze the options")
        })
        .await;
    assert!(
        assistant_text(&d).contains("Echo: /goal analyze the options"),
        "{}",
        assistant_text(&d)
    );

    s.steer(&id, "/compact keep summary").await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("Echo: /compact keep summary")
        })
        .await;
    assert!(
        assistant_text(&d).contains("Echo: /compact keep summary"),
        "{}",
        assistant_text(&d)
    );
    s.stop().await;
}

/// Input sent while an ACP turn runs is queued and prompted after that turn, in order.
#[tokio::test]
async fn input_during_a_turn_is_queued_for_the_next_prompt() {
    let ws = temp_dir("acp-queue");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent = add_agent(&s, json!({})).await;
    let (id, _) = ask(&s, &agent, &ws, "hello", vec![]).await;

    s.steer(&id, "slow first").await;
    s.wait_for(&id, |d| status(d) == "running").await;
    s.steer(&id, "queued second").await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("Echo: queued second")
        })
        .await;
    let text = assistant_text(&d);
    let first = text
        .find("Echo: slow first")
        .expect("first prompt answered");
    let second = text
        .find("Echo: queued second")
        .expect("queued prompt answered");
    assert!(first < second, "{text}");
    s.stop().await;
}

fn user_texts(d: &Value) -> Vec<String> {
    d["raw"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "user")
        .flat_map(|m| m["content"].as_array().unwrap().clone())
        .filter_map(|p| p["text"].as_str().map(str::to_string))
        .collect()
}

/// Work an agent starts by itself after a prompt (a goal auto-turn) is streamed and stored as
/// its own turn, with no `session/prompt` from Oort.
#[tokio::test]
async fn unprompted_agent_turns_are_recorded() {
    let ws = temp_dir("acp-auto");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent = add_agent(&s, json!({})).await;
    let (id, _) = ask(&s, &agent, &ws, "hello auto", vec![]).await;

    s.wait_for(&id, |d| assistant_text(d).contains("Auto: working"))
        .await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("Auto done.")
        })
        .await;
    let text = assistant_text(&d);
    assert!(
        text.find("Echo: hello auto").unwrap() < text.find("Auto: working").unwrap(),
        "{text}"
    );
    assert_eq!(user_texts(&d), vec!["hello auto"], "no prompt was added");

    // The session takes prompts as usual afterwards.
    s.steer(&id, "and again").await;
    s.wait_for(&id, |d| {
        status(d) == "idle" && assistant_text(d).contains("Echo: and again")
    })
    .await;
    s.stop().await;
}

/// A permission request in an unprompted turn becomes an approval card like any other.
#[tokio::test]
async fn unprompted_permission_requests_are_asked() {
    let ws = temp_dir("acp-auto-ask");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent = add_agent(&s, json!({})).await;
    let (id, _) = ask(&s, &agent, &ws, "hello autoask", vec![]).await;

    let d = s.wait_for(&id, |d| status(d) == "needs_approval").await;
    let call_id = d["pending_approvals"][0]["call"]["id"].clone();
    s.ok(
        "POST",
        &format!("/sessions/{id}/input"),
        Some(json!({ "type": "approval", "call_id": call_id, "decision": "approve" })),
    )
    .await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("Auto done.")
        })
        .await;
    assert!(
        assistant_text(&d).contains("Auto permission: allow"),
        "{}",
        assistant_text(&d)
    );
    s.stop().await;
}

/// With an agent that supports `_session/steering`, input sent mid-turn joins the running turn
/// (it is not prompted again afterwards) and is stored where it landed.
#[tokio::test]
async fn mid_turn_input_is_steered_into_the_running_turn() {
    let ws = temp_dir("acp-steer");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent = add_agent(&s, json!({ "OORT_ACP_MOCK_STEERING": "1" })).await;
    let (id, _) = ask(&s, &agent, &ws, "hello", vec![]).await;

    s.steer(&id, "slow first").await;
    s.wait_for(&id, |d| status(d) == "running").await;
    s.steer(&id, "look at tests").await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("Echo: slow first")
        })
        .await;
    let text = assistant_text(&d);
    assert!(text.contains("Steered: look at tests"), "{text}");
    assert!(
        !text.contains("Echo: look at tests"),
        "not prompted again: {text}"
    );
    assert_eq!(
        user_texts(&d),
        vec!["hello", "slow first", "look at tests"],
        "the steered message is in the history"
    );
    assert_eq!(d["queued"], json!([]));
    s.stop().await;
}

/// Without steering support, mid-turn input is queued, and the queue is visible in the detail.
#[tokio::test]
async fn queued_input_is_listed_in_the_detail() {
    let ws = temp_dir("acp-queued");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent = add_agent(&s, json!({})).await;
    let (id, _) = ask(&s, &agent, &ws, "hello", vec![]).await;

    s.steer(&id, "slow first").await;
    s.wait_for(&id, |d| status(d) == "running").await;
    s.steer(&id, "queued second").await;
    s.wait_for(&id, |d| d["queued"] == json!(["queued second"]))
        .await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("Echo: queued second")
        })
        .await;
    assert_eq!(d["queued"], json!([]));
    s.stop().await;
}

/// `POST /api/sessions/{id}/acp/disconnect` stops the session's live ACP process so the next
/// prompt starts a fresh one (even when `auto_restart` is off).
#[tokio::test]
async fn disconnect_stops_acp_process_and_allows_restarting() {
    let ws = temp_dir("acp-disconnect");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent = add_agent_with(
        &s,
        json!({}),
        json!({
            "permission_policy": "delegate",
            "idle_ttl_secs": 900,
            "auto_restart": false,
        }),
    )
    .await;
    let (id, d) = ask(&s, &agent, &ws, "before stop", vec![]).await;
    assert_eq!(d["acp"]["connected"], json!(true));

    let after = s
        .ok("POST", &format!("/sessions/{id}/acp/disconnect"), None)
        .await;
    assert_eq!(after["acp"]["connected"], json!(false));

    // Calling disconnect again while already idle is a safe no-op.
    let again = s
        .ok(
            "POST",
            &format!("/sessions/{id}/acp/disconnect"),
            Some(json!({ "force": true })),
        )
        .await;
    assert_eq!(again["acp"]["connected"], json!(false));

    // Next message starts a fresh ACP process and resumes cleanly.
    s.steer(&id, "after restart").await;
    let resumed = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("Echo: after restart")
        })
        .await;
    assert_eq!(resumed["acp"]["connected"], json!(true));
    s.stop().await;
}

/// Disconnecting mid-turn cancels the turn and terminates the ACP process without surfacing a
/// spurious connection-closed error.
#[tokio::test]
async fn disconnect_mid_turn_stops_cleanly_without_error() {
    let ws = temp_dir("acp-disconnect-midturn");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent = add_agent(&s, json!({})).await;
    let (id, _) = ask(&s, &agent, &ws, "hello", vec![]).await;

    s.steer(&id, "slow task").await;
    s.wait_for(&id, |d| status(d) == "running").await;

    let after = s
        .ok("POST", &format!("/sessions/{id}/acp/disconnect"), None)
        .await;
    assert_eq!(after["acp"]["connected"], json!(false));
    assert_eq!(status(&after), "idle");
    assert!(
        after["last_error"].is_null(),
        "expected no error after explicit disconnect: {after}"
    );

    // Subsequent prompt starts a fresh process cleanly.
    s.steer(&id, "fresh turn").await;
    let resumed = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("Echo: fresh turn")
        })
        .await;
    assert_eq!(resumed["acp"]["connected"], json!(true));
    s.stop().await;
}

/// Disconnecting an ACP process on a native session returns 400 Bad Request.
#[tokio::test]
async fn disconnect_rejects_native_session() {
    let ws = temp_dir("acp-disconnect-native");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let id = s
        .create(json!({ "provider_id": "mock", "workspace_root": ws }))
        .await;
    let resp = s
        .send("POST", &format!("/sessions/{id}/acp/disconnect"), None)
        .await;
    assert_eq!(resp.status(), reqwest::StatusCode::BAD_REQUEST);
    s.stop().await;
}

/// A local stdio ACP tool call (like Codex's `View Image`) that points at a local image file via
/// `locations` or `[path]` output stores the image as a session attachment so the chat renders a
/// thumbnail and opens it in the lightbox.
#[tokio::test]
async fn tool_call_local_image_location_becomes_attachment() {
    use base64::Engine;
    let ws = temp_dir("acp-tool-localimg");
    let png = base64::engine::general_purpose::STANDARD
        .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==")
        .unwrap();
    let file = ws.join("shot.png");
    std::fs::write(&file, png).unwrap();
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent = add_agent_with(&s, json!({}), json!({})).await;
    let prompt = format!("viewshot {}", file.display());
    let (id, _) = ask(&s, &agent, &ws, &prompt, vec![]).await;
    let d = s.get(&format!("/sessions/{id}")).await;
    let res = results(&d);
    let content = res
        .iter()
        .find_map(|r| {
            r["content"]
                .as_str()
                .filter(|c| c.contains("<oort_attachment>"))
        })
        .unwrap_or_else(|| panic!("expected <oort_attachment> in tool results: {res:?}"));
    let open = "<oort_attachment>";
    let close = "</oort_attachment>";
    let start = content.find(open).unwrap() + open.len();
    let end = content[start..].find(close).unwrap() + start;
    let delivered: Value = serde_json::from_str(&content[start..end]).unwrap();
    assert_eq!(delivered["mime_type"], "image/png");
    assert_eq!(delivered["filename"], "shot.png");
    assert_eq!(delivered["source_path"], file.display().to_string());
    let att_id = delivered["attachment_id"].as_str().unwrap();
    let resp = s.send("GET", &format!("/attachments/{att_id}"), None).await;
    assert_eq!(resp.status(), 200);
    assert_eq!(resp.headers()["content-type"], "image/png");
    s.stop().await;
}
