//! A `notices` prompt (#183): Codex warns, reroutes the model, retries a request, and asks for
//! an approval that it then resolves by itself (`serverRequest/resolved`) without an answer.

use std::sync::atomic::Ordering;
use std::time::Duration;

use serde_json::json;
use tokio::sync::oneshot;

use super::ServerState;

pub(super) async fn run(state: &ServerState, tid: &str, turn_id: &str) -> String {
    state
        .notify(
            "warning",
            json!({ "threadId": tid, "message": "Heads up from Codex" }),
        )
        .await;
    state
        .notify(
            "model/rerouted",
            json!({ "threadId": tid, "turnId": turn_id, "fromModel": "gpt-a",
                    "toModel": "gpt-b", "reason": "highRiskCyberActivity" }),
        )
        .await;
    state
        .notify(
            "error",
            json!({ "threadId": tid, "turnId": turn_id, "willRetry": true,
                    "error": { "message": "Reconnecting... 1/5" } }),
        )
        .await;
    state
        .notify(
            "hook/completed",
            json!({ "threadId": tid, "turnId": turn_id, "run": {
                "id": "h1", "eventName": "preToolUse", "status": "failed",
                "statusMessage": "exit status 1", "entries": [] } }),
        )
        .await;

    // An approval Codex stops waiting for: the client's card must go away.
    let id = state.next_id.fetch_add(1, Ordering::Relaxed) as i64;
    let (tx, rx) = oneshot::channel();
    state.pending_client_replies.lock().await.insert(id, tx);
    state
        .send(
            json!({ "id": id, "method": "item/commandExecution/requestApproval", "params": {
            "itemId": "cmd_resolved", "threadId": tid, "turnId": turn_id,
            "command": "rm -rf build", "cwd": "/tmp", "reason": "Clean the build"
        } }),
        )
        .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    state.pending_client_replies.lock().await.remove(&id);
    drop(rx);
    state
        .notify(
            "serverRequest/resolved",
            json!({ "threadId": tid, "requestId": id }),
        )
        .await;
    "notices:done".into()
}
