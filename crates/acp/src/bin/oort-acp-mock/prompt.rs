use std::time::Duration;

use serde_json::{Value, json};

use super::*;

impl Agent {
    pub(super) async fn prompt(&self, id: Value, params: Value) {
        let session = params["sessionId"].as_str().unwrap_or_default().to_string();
        let texts: Vec<&str> = params["prompt"]
            .as_array()
            .map(|blocks| {
                blocks
                    .iter()
                    .filter_map(|b| b.get("text").and_then(Value::as_str))
                    .collect()
            })
            .unwrap_or_default();
        let text = texts.join("\n");
        // Keywords come from the user's words only: Oort's sticker instructions (sent with a
        // chat's first prompt) say "failures", "tool", … and are still echoed below.
        let lower = texts
            .iter()
            .filter(|t| !t.trim_start().starts_with("<stickers>"))
            .copied()
            .collect::<Vec<_>>()
            .join("\n")
            .to_lowercase();
        let cancel = self.flag(&session).await;
        cancel.store(false, Ordering::Relaxed);
        self.running.lock().await.insert(session.clone());
        // `crash` exits the process once (it leaves `<log>.crashed` behind), as an agent that dies.
        if lower.contains("crash")
            && let Ok(log) = std::env::var("OORT_ACP_MOCK_LOG")
        {
            let marker = format!("{log}.crashed");
            if !std::path::Path::new(&marker).exists() {
                let _ = std::fs::write(&marker, "");
                std::process::exit(3);
            }
        }
        if lower.contains("fail") {
            self.running.lock().await.remove(&session);
            self.send(json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": "mock failure"}}))
                .await;
            return;
        }
        self.text(&session, "agent_thought_chunk", "Thinking about ")
            .await;
        let c = self.config_of(&session).await;
        let thought = format!(
            "the request. [{} · {}{}]",
            c["model"].as_str().unwrap_or_default(),
            c["thought_level"].as_str().unwrap_or_default(),
            if c["fast"] == json!(true) {
                " · fast"
            } else {
                ""
            }
        );
        self.text(&session, "agent_thought_chunk", &thought).await;
        if lower.contains("rethink") {
            // An answer dropped mid-sentence (a steer or a retried stream), then a fresh one.
            self.text(&session, "agent_message_chunk", "Draft `half")
                .await;
            self.text(&session, "agent_thought_chunk", "Starting over.")
                .await;
        }
        if let Some(rest) = text.trim().strip_prefix("viewshot ") {
            let path = rest.trim();
            self.update(
                &session,
                json!({
                    "sessionUpdate": "tool_call",
                    "toolCallId": "call_view_image",
                    "title": format!("View Image {path}"),
                    "kind": "read",
                    "status": "in_progress",
                    "locations": [{"path": path}],
                }),
            )
            .await;
            self.update(
                &session,
                json!({
                    "sessionUpdate": "tool_call_update",
                    "toolCallId": "call_view_image",
                    "status": "completed",
                    "locations": [{"path": path}],
                    "content": [{"type": "content", "content": {"type": "text", "text": format!("[{path}]")}}],
                }),
            )
            .await;
        }
        if lower.contains("plan") {
            self.update(
                &session,
                json!({"sessionUpdate": "plan", "entries": [
                    {"content": "Read the code", "priority": "high", "status": "completed"},
                    {"content": "Write tests", "priority": "medium", "status": "in_progress"},
                    {"content": "Run cargo test", "priority": "low", "status": "pending"}
                ]}),
            )
            .await;
        }
        if lower.contains("terminal") {
            let created = self
                .ask(
                    "terminal/create",
                    json!({
                        "sessionId": session,
                        "command": "sh",
                        "args": ["-c", r#"printf '\033[32mhello-pty\033[0m\r\nstep 1\rstep 2\n'"#]
                    }),
                )
                .await;
            let term_id = created["terminalId"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            self.update(
                &session,
                json!({
                    "sessionUpdate": "tool_call",
                    "toolCallId": "call_term",
                    "title": "Run shell command",
                    "kind": "execute",
                    "status": "in_progress",
                    "content": [{"type": "terminal", "terminalId": term_id}]
                }),
            )
            .await;
            let waited = self
                .ask(
                    "terminal/wait_for_exit",
                    json!({"sessionId": session, "terminalId": term_id}),
                )
                .await;
            let out = self
                .ask(
                    "terminal/output",
                    json!({"sessionId": session, "terminalId": term_id}),
                )
                .await;
            let _ = self
                .ask(
                    "terminal/release",
                    json!({"sessionId": session, "terminalId": term_id}),
                )
                .await;
            let exit_code = waited["exitCode"].as_u64();
            let output_text = out["output"].as_str().unwrap_or_default();
            self.update(
                &session,
                json!({
                    "sessionUpdate": "tool_call_update",
                    "toolCallId": "call_term",
                    "status": "completed",
                    "content": [
                        {"type": "terminal", "terminalId": term_id},
                        {"type": "content", "content": {"type": "text", "text": output_text}}
                    ]
                }),
            )
            .await;
            self.text(
                &session,
                "agent_message_chunk",
                &format!("terminal_id={term_id} exit={exit_code:?} output={output_text}"),
            )
            .await;
        }
        // #133: a command the agent runs itself (codex-acp style), output in `_meta` chunks.
        if lower.contains("execmeta") {
            let tid = "exec-mock-1";
            let term = json!([{"type": "terminal", "terminalId": tid}]);
            self.update(
                &session,
                json!({
                    "sessionUpdate": "tool_call", "toolCallId": tid, "title": "Run ls",
                    "kind": "execute", "status": "in_progress", "content": term,
                    "_meta": {"terminal_info": {"terminal_id": tid, "cwd": "/"}}
                }),
            )
            .await;
            for chunk in ["line one\n", "line two\n"] {
                self.update(
                    &session,
                    json!({
                        "sessionUpdate": "tool_call_update", "toolCallId": tid,
                        "_meta": {"terminal_output_delta": {"terminal_id": tid, "data": chunk}}
                    }),
                )
                .await;
            }
            self.update(
                &session,
                json!({
                    "sessionUpdate": "tool_call_update", "toolCallId": tid, "status": "failed",
                    "_meta": {"terminal_exit": {"terminal_id": tid, "exit_code": 3, "signal": null}}
                }),
            )
            .await;
        }
        // #133: a terminal mark plus `raw_output`, no `_meta` chunks.
        if lower.contains("execraw") {
            let tid = "exec-mock-2";
            self.update(
                &session,
                json!({
                    "sessionUpdate": "tool_call", "toolCallId": tid, "title": "Run pwd",
                    "kind": "execute", "status": "in_progress",
                    "content": [{"type": "terminal", "terminalId": tid}]
                }),
            )
            .await;
            self.update(
                &session,
                json!({
                    "sessionUpdate": "tool_call_update", "toolCallId": tid, "status": "completed",
                    "rawOutput": "raw pwd output"
                }),
            )
            .await;
        }
        // #133: `terminal/create`, then a call that shows only the terminal (no text copy).
        if lower.contains("termonly") {
            let created = self
                .ask(
                    "terminal/create",
                    json!({"sessionId": session, "command": "sh", "args": ["-c", "echo managed-out"]}),
                )
                .await;
            let tid = created["terminalId"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            let term = json!([{"type": "terminal", "terminalId": tid}]);
            self.update(
                &session,
                json!({
                    "sessionUpdate": "tool_call", "toolCallId": "call_managed", "title": "Run echo",
                    "kind": "execute", "status": "in_progress", "content": term
                }),
            )
            .await;
            let _ = self
                .ask(
                    "terminal/wait_for_exit",
                    json!({"sessionId": session, "terminalId": tid}),
                )
                .await;
            self.update(
                &session,
                json!({
                    "sessionUpdate": "tool_call_update", "toolCallId": "call_managed",
                    "status": "completed", "content": term
                }),
            )
            .await;
        }
        if lower.contains("tool") {
            self.update(&session, json!({
                "sessionUpdate": "tool_call", "toolCallId": "call_read", "title": "Read README.md",
                "kind": "read", "status": "pending", "rawInput": {"path": "README.md"},
                "locations": [{"path": "README.md"}]
            }))
            .await;
            self.update(&session, json!({
                "sessionUpdate": "tool_call_update", "toolCallId": "call_read", "status": "in_progress",
                "content": [{"type": "content", "content": {"type": "text", "text": "# Read"}}]
            }))
            .await;
            self.update(&session, json!({
                "sessionUpdate": "tool_call_update", "toolCallId": "call_read", "status": "completed",
                "content": [{"type": "content", "content": {"type": "text", "text": "# README\nhello"}}]
            }))
            .await;
        }
        if lower.contains("widget") {
            let args = json!({"widget_type": "inline_html", "id": "mock-widget", "title": "Mock",
                              "data": {"html": "<b>mock widget</b>"}});
            self.update(
                &session,
                json!({
                    "sessionUpdate": "tool_call", "toolCallId": "call_widget",
                    "title": "mcp__oort__render_widget", "kind": "other", "status": "pending",
                    "rawInput": args
                }),
            )
            .await;
            // Like Antigravity, the mock asks before using an MCP tool.
            let answer = self
                .ask(
                    "session/request_permission",
                    json!({
                        "sessionId": session,
                        "toolCall": {"toolCallId": "call_widget"},
                        "options": [
                            {"optionId": "allow", "name": "Allow", "kind": "allow_once"},
                            {"optionId": "deny", "name": "Deny", "kind": "reject_once"}
                        ]
                    }),
                )
                .await;
            let allowed = answer.pointer("/outcome/optionId") == Some(&json!("allow"));
            let (ok, text) = if allowed {
                self.call_oort(&session, "render_widget", args).await
            } else {
                (false, "widget not allowed".to_string())
            };
            self.finish_tool(&session, "call_widget", ok, &text).await;
        }
        // Oort's display tools reported the way `codex-acp` reports MCP calls: titled with the
        // bare tool name, the arguments wrapped in `{ server, tool, arguments }`.
        if lower.contains("codexui") {
            let calls = [
                (
                    "call_cx_widget",
                    "render_widget",
                    json!({"widget_type": "inline_html",
                    "id": "cx-widget", "title": "Codex", "data": {"html": "<i>codex widget</i>"}}),
                ),
                (
                    "call_cx_canvas",
                    "render_canvas",
                    json!({"id": "cx-canvas", "title": "Codex canvas",
                    "kind": "html", "content": "<p>v1</p>"}),
                ),
                (
                    "call_cx_patch",
                    "render_canvas",
                    json!({"id": "cx-canvas", "title": "Codex canvas",
                    "patches": [{"search": "v1", "replace": "v2"}]}),
                ),
            ];
            for (id, tool, args) in calls {
                self.update(
                    &session,
                    json!({
                        "sessionUpdate": "tool_call", "toolCallId": id, "title": tool,
                        "kind": "other", "status": "in_progress",
                        "rawInput": {"server": "oort", "tool": tool, "arguments": args}
                    }),
                )
                .await;
                let (ok, text) = self.call_oort(&session, tool, args).await;
                self.finish_tool(&session, id, ok, &text).await;
            }
        }
        if lower.contains("fsread") {
            let r = self
                .ask(
                    "fs/read_text_file",
                    json!({"sessionId": session, "path": "README.md", "line": 1, "limit": 5}),
                )
                .await;
            let said = match r.get("content").and_then(Value::as_str) {
                Some(c) => format!("[fsread: {}] ", c.lines().next().unwrap_or_default()),
                None => format!(
                    "[fsread error: {}] ",
                    r.get("message").and_then(Value::as_str).unwrap_or("?")
                ),
            };
            self.text(&session, "agent_message_chunk", &said).await;
        }
        if lower.contains("fswrite") {
            let r = self
                .ask(
                    "fs/write_text_file",
                    json!({"sessionId": session, "path": "mock-written.txt", "content": "written by mock\n"}),
                )
                .await;
            let said = if r.get("code").is_some() {
                format!(
                    "[fswrite error: {}] ",
                    r.get("message").and_then(Value::as_str).unwrap_or("?")
                )
            } else {
                "[fswrite: ok] ".to_string()
            };
            self.text(&session, "agent_message_chunk", &said).await;
        }
        if lower.contains("blocks") {
            let kinds: Vec<String> = params["prompt"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|b| b["type"].as_str().map(str::to_string))
                .collect();
            self.text(
                &session,
                "agent_message_chunk",
                &format!("[blocks: {}] ", kinds.join(",")),
            )
            .await;
        }
        if lower.contains("usage") {
            self.update(
                &session,
                json!({"sessionUpdate": "usage_update", "used": 53000, "size": 200000,
                       "cost": {"amount": 0.42, "currency": "USD"}}),
            )
            .await;
        }
        if lower.contains("title") {
            self.update(
                &session,
                json!({"sessionUpdate": "session_info_update", "title": "Mock agent title"}),
            )
            .await;
        }
        if lower.contains("image") {
            self.update(
                &session,
                json!({"sessionUpdate": "agent_message_chunk",
                       "content": {"type": "image", "mimeType": "image/png", "data": PIXEL_PNG}}),
            )
            .await;
            self.update(&session, json!({
                "sessionUpdate": "tool_call", "toolCallId": "call_shot", "title": "Take screenshot",
                "kind": "other", "status": "completed",
                "content": [{"type": "content", "content": {"type": "image", "mimeType": "image/png", "data": PIXEL_PNG}}]
            }))
            .await;
        }
        if lower.contains("asyncelicit") {
            // Like `codex-acp`'s `request_user_input_async`: send an `elicitation/create` with
            // `_meta.codex.delivery = "async"` and finish `session/prompt` without waiting for
            // the answer. Answering later triggers an autonomous follow-up turn.
            let req_id = self.next_id.fetch_add(1, Ordering::Relaxed);
            let (tx, rx) = oneshot::channel();
            self.pending.lock().await.insert(req_id, tx);
            self.send(json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "method": "elicitation/create",
                "params": {
                    "sessionId": session,
                    "mode": "form",
                    "message": "Codex keeps working while you answer. Your answer continues the conversation.",
                    "requestedSchema": {
                        "type": "object",
                        "properties": {
                            "question_0": {
                                "type": "string",
                                "title": "Which color?",
                                "oneOf": [
                                    {"const": "Red", "title": "Red"},
                                    {"const": "Blue", "title": "Blue"}
                                ]
                            }
                        }
                    },
                    "_meta": {"codex": {"delivery": "async"}}
                }
            }))
            .await;
            let agent = self.clone();
            let sid = session.clone();
            tokio::spawn(async move {
                let answer = rx.await.unwrap_or(Value::Null);
                let action = answer["action"].as_str().unwrap_or("none").to_string();
                if action == "accept" {
                    let content = answer.get("content").cloned().unwrap_or(Value::Null);
                    agent
                        .text(
                            &sid,
                            "agent_message_chunk",
                            &format!("Async elicitation: {action} {content}."),
                        )
                        .await;
                }
            });
        } else if lower.contains("elicit") {
            let answer = self
                .ask(
                    "elicitation/create",
                    json!({
                        "sessionId": session,
                        "mode": "form",
                        "message": "Which color?",
                        "requestedSchema": {
                            "type": "object",
                            "properties": {
                                "name": {"type": "string", "title": "Name"},
                                "color": {"type": "string", "title": "Color", "enum": ["red", "blue"]}
                            },
                            "required": ["color"]
                        }
                    }),
                )
                .await;
            let action = answer["action"].as_str().unwrap_or("none").to_string();
            let content = answer.get("content").cloned().unwrap_or(Value::Null);
            self.text(
                &session,
                "agent_message_chunk",
                &format!("Elicitation: {action} {content}. "),
            )
            .await;
        }
        if lower.contains("worktool") {
            self.update(
                &session,
                json!({
                    "sessionUpdate": "tool_call", "toolCallId": "call_work", "title": "Read clock",
                    "kind": "read", "status": "in_progress",
                    "rawInput": {"command": "date"}
                }),
            )
            .await;
            tokio::time::sleep(Duration::from_millis(50)).await;
            self.update(
                &session,
                json!({
                    "sessionUpdate": "tool_call_update", "toolCallId": "call_work",
                    "status": "completed",
                    "content": [{"type": "content", "content": {"type": "text", "text": "2026-12-08"}}]
                }),
            )
            .await;
        }
        if lower.contains("relay") {
            let servers = self.mcp.lock().await.get(&session).cloned();
            let report = match servers {
                Some(servers) => use_stdio_oort(&servers).await,
                None => "no MCP servers (session was loaded, not created)".to_string(),
            };
            self.text(
                &session,
                "agent_message_chunk",
                &format!("Relay: {report}. "),
            )
            .await;
        }
        // Two permission requests at once, as an agent running tools in parallel does.
        if lower.contains("parallel") {
            let options = json!([
                {"optionId": "allow", "name": "Allow once", "kind": "allow_once"},
                {"optionId": "reject", "name": "Reject", "kind": "reject_once"}
            ]);
            let calls: Vec<Value> = ["call_a", "call_b"]
                .iter()
                .map(|id| {
                    json!({"toolCallId": id, "title": format!("Run {id}"), "kind": "execute",
                           "status": "pending", "rawInput": {"command": id}})
                })
                .collect();
            for c in &calls {
                let mut start = c.clone();
                start["sessionUpdate"] = json!("tool_call");
                self.update(&session, start).await;
            }
            let ask = |c: &Value| {
                self.ask(
                    "session/request_permission",
                    json!({"sessionId": session, "toolCall": c, "options": options}),
                )
            };
            let (a, b) = tokio::join!(ask(&calls[0]), ask(&calls[1]));
            let mut chosen = Vec::new();
            for (c, answer) in calls.iter().zip([a, b]) {
                let pick = answer
                    .pointer("/outcome/optionId")
                    .and_then(Value::as_str)
                    .unwrap_or("cancelled")
                    .to_string();
                self.update(
                    &session,
                    json!({
                        "sessionUpdate": "tool_call_update", "toolCallId": c["toolCallId"],
                        "status": if pick == "allow" { "completed" } else { "failed" },
                        "content": [{"type": "content", "content": {"type": "text", "text": pick}}]
                    }),
                )
                .await;
                chosen.push(pick);
            }
            self.text(
                &session,
                "agent_message_chunk",
                &format!("Parallel outcomes: {}. ", chosen.join(",")),
            )
            .await;
        }
        if lower.contains("permission") {
            let call = json!({
                "toolCallId": "call_exec", "title": "Run cargo test", "kind": "execute",
                "status": "pending", "rawInput": {"command": "cargo test"}
            });
            let mut start = call.clone();
            start["sessionUpdate"] = json!("tool_call");
            self.update(&session, start).await;
            let answer = self
                .ask(
                    "session/request_permission",
                    json!({
                        "sessionId": session,
                        "toolCall": call,
                        "options": [
                            {"optionId": "allow", "name": "Allow once", "kind": "allow_once"},
                            {"optionId": "always", "name": "Always allow", "kind": "allow_always"},
                            {"optionId": "reject", "name": "Reject", "kind": "reject_once"}
                        ]
                    }),
                )
                .await;
            let chosen = answer
                .pointer("/outcome/optionId")
                .and_then(Value::as_str)
                .unwrap_or("cancelled")
                .to_string();
            let allowed = chosen == "allow" || chosen == "always";
            self.update(
                &session,
                json!({
                    "sessionUpdate": "tool_call_update", "toolCallId": "call_exec",
                    "status": if allowed { "completed" } else { "failed" },
                    "content": [{"type": "content", "content": {"type": "text",
                        "text": if allowed { "test result: ok" } else { "rejected by user" }}}]
                }),
            )
            .await;
            self.text(
                &session,
                "agent_message_chunk",
                &format!("Permission outcome: {chosen}. "),
            )
            .await;
        }
        if lower.contains("slow") {
            for i in 0..100 {
                if cancel.load(Ordering::Relaxed) {
                    self.running.lock().await.remove(&session);
                    self.reply(&id, json!({"stopReason": "cancelled"})).await;
                    return;
                }
                self.text(&session, "agent_message_chunk", &format!("{i} "))
                    .await;
                let steered = self.steered.lock().await.remove(&session);
                for t in steered.unwrap_or_default() {
                    self.text(&session, "agent_message_chunk", &format!("Steered: {t}. "))
                        .await;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
        self.text(&session, "agent_message_chunk", "Echo: ").await;
        self.text(&session, "agent_message_chunk", &text).await;
        let stop = if cancel.load(Ordering::Relaxed) {
            "cancelled"
        } else {
            "end_turn"
        };
        self.running.lock().await.remove(&session);
        self.steered.lock().await.remove(&session);
        let mut response = json!({"stopReason": stop});
        if lower.contains("tokens") {
            response["usage"] = json!({"totalTokens": 1700, "inputTokens": 1200,
                                       "outputTokens": 500, "thoughtTokens": 100,
                                       "cachedReadTokens": 800, "cachedWriteTokens": 0});
        }
        self.reply(&id, response).await;
        if lower.contains("auto") && stop == "end_turn" {
            let me = self.clone();
            tokio::spawn(async move { me.auto_turn(&session, lower.contains("autoask")).await });
        }
    }
}
