//! `subagent` scenario (#181): a multi-agent v2 subagent thread streamed on the same connection,
//! with its task and follow-up recorded only in its rollout file.

use std::io::Write;
use std::sync::atomic::Ordering;

use serde_json::{Value, json};

use super::ServerState;

const PATH: &str = "/root/research";

fn delivery(kind: &str, body: &str) -> String {
    let text = format!("Message Type: {kind}\nTask name: {PATH}\nSender: /root\nPayload:\n{body}");
    json!({ "type": "response_item", "payload": { "content": [{ "type": "input_text", "text": text }] } })
        .to_string()
        + "\n"
}

fn append(path: &std::path::Path, line: &str) {
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = f.write_all(line.as_bytes());
    }
}

async fn activity(state: &ServerState, tid: &str, turn_id: &str, child: &str, kind: &str) {
    let id = format!("act_{}", state.next_id.fetch_add(1, Ordering::Relaxed));
    let item = json!({
        "type": "subAgentActivity",
        "id": id,
        "agentPath": PATH,
        "agentThreadId": child,
        "kind": kind,
    });
    for method in ["item/started", "item/completed"] {
        state
            .notify(
                method,
                json!({ "threadId": tid, "turnId": turn_id, "item": item }),
            )
            .await;
    }
}

/// One turn of the child thread: thinking, a command, and an answer.
async fn child_turn(state: &ServerState, child: &str, n: u64, answer: &str) {
    let turn_id = format!("cturn_{n}");
    let turn = |status: &str| json!({ "id": turn_id, "status": status, "items": [] });
    let p = |extra: Value| {
        let mut v = json!({ "threadId": child, "turnId": turn_id });
        if let (Some(o), Value::Object(e)) = (v.as_object_mut(), extra) {
            o.extend(e);
        }
        v
    };
    state
        .notify(
            "turn/started",
            json!({ "threadId": child, "turn": turn("inProgress") }),
        )
        .await;
    state
        .notify(
            "item/reasoning/summaryTextDelta",
            p(json!({ "itemId": format!("crs_{n}"), "delta": "looking" })),
        )
        .await;
    let cmd = json!({
        "type": "commandExecution",
        "id": format!("ccmd_{n}"),
        "command": "cat LICENSE",
        "cwd": "/",
        "status": "inProgress",
    });
    state
        .notify("item/started", p(json!({ "item": cmd })))
        .await;
    let mut done = cmd.clone();
    done["status"] = json!("completed");
    done["aggregatedOutput"] = json!("MIT License");
    done["exitCode"] = json!(0);
    state
        .notify("item/completed", p(json!({ "item": done })))
        .await;
    let msg = format!("cmsg_{n}");
    state
        .notify(
            "item/agentMessage/delta",
            p(json!({ "itemId": msg, "delta": answer })),
        )
        .await;
    state
        .notify(
            "item/completed",
            p(json!({ "item": { "type": "agentMessage", "id": msg, "text": answer } })),
        )
        .await;
    state
        .notify(
            "turn/completed",
            json!({ "threadId": child, "turn": turn("completed") }),
        )
        .await;
}

/// Spawns `/root/research`, sends it a follow-up, and waits for it.
pub(super) async fn run(state: &ServerState, tid: &str, turn_id: &str) -> String {
    let n = state.next_id.fetch_add(1, Ordering::Relaxed);
    let child = format!("thr_sub_{n}");
    let rollout = std::env::temp_dir().join(format!(
        "oort-codex-mock-{}-{child}.jsonl",
        std::process::id()
    ));
    append(&rollout, &delivery("NEW_TASK", "Find the project license"));
    state
        .notify(
            "thread/started",
            json!({ "thread": {
                "id": child,
                "path": rollout.display().to_string(),
                "source": { "subAgent": { "thread_spawn": { "parent_thread_id": tid, "agent_path": PATH } } },
            } }),
        )
        .await;
    activity(state, tid, turn_id, &child, "started").await;
    child_turn(state, &child, 1, "It is MIT.").await;

    append(&rollout, &delivery("MESSAGE", "Also check NOTICE"));
    activity(state, tid, turn_id, &child, "interacted").await;
    child_turn(state, &child, 2, "No NOTICE file.").await;
    activity(state, tid, turn_id, &child, "completed").await;
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some((child, rollout));
    // The rollout stays: Oort may read it after these notifications were sent.
    "subagent done".into()
}

/// The last subagent [`run`] spawned, for a later turn to talk to again.
static LAST: std::sync::Mutex<Option<(String, std::path::PathBuf)>> = std::sync::Mutex::new(None);

/// Asks the last subagent again, in a later turn of its parent.
pub(super) async fn followup(state: &ServerState, tid: &str, turn_id: &str) -> String {
    let Some((child, rollout)) = LAST.lock().unwrap_or_else(|e| e.into_inner()).clone() else {
        return "no subagent".into();
    };
    append(&rollout, &delivery("MESSAGE", "And the README?"));
    activity(state, tid, turn_id, &child, "interacted").await;
    child_turn(state, &child, 3, "README is fine.").await;
    activity(state, tid, turn_id, &child, "completed").await;
    "followup done".into()
}
