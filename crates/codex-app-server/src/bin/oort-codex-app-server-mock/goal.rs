//! A goal Codex pursues by itself (#183): a `goal_run` prompt makes the goal active, and once its
//! turn completed Codex runs two more turns of its own — the last one with a pause longer than
//! Oort's quiet heuristic — before it marks the goal complete.

use std::sync::atomic::Ordering;
use std::time::Duration;

use serde_json::{Value, json};

use super::ServerState;

/// How long the last goal turn says nothing in the middle (longer than `AUTONOMOUS_QUIET`).
const PAUSE: Duration = Duration::from_millis(3_500);

async fn set_goal(state: &ServerState, tid: &str, status: &str) {
    let goal = json!({
        "threadId": tid,
        "objective": "Finish the run",
        "status": status,
        "tokenBudget": null,
        "tokensUsed": 10,
        "timeUsedSeconds": 1
    });
    if let Some(td) = state.threads.lock().await.get_mut(tid) {
        td.goal = Some(goal.clone());
    }
    state
        .notify(
            "thread/goal/updated",
            json!({ "threadId": tid, "goal": goal }),
        )
        .await;
}

/// Before the prompted turn: the goal becomes active.
pub(super) async fn start(state: &ServerState, tid: &str) {
    set_goal(state, tid, "active").await;
}

/// After the prompted turn completed: Codex goes on with the goal by itself.
pub(super) async fn continue_turns(state: &ServerState, tid: &str) {
    for step in 1..=2 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let turn_id = format!("turn_{}", state.next_id.fetch_add(1, Ordering::Relaxed));
        let turn = |status: &str| -> Value {
            json!({ "id": turn_id, "status": status, "items": [], "error": null })
        };
        state
            .notify(
                "turn/started",
                json!({ "threadId": tid, "turn": turn("inProgress") }),
            )
            .await;
        let item_id = format!("goal_msg_{step}");
        let text = format!("Goal step {step}.");
        state
            .notify(
                "item/agentMessage/delta",
                json!({ "threadId": tid, "turnId": turn_id, "itemId": item_id, "delta": text }),
            )
            .await;
        if step == 2 {
            tokio::time::sleep(PAUSE).await;
        }
        state
            .notify(
                "item/completed",
                json!({
                    "threadId": tid,
                    "turnId": turn_id,
                    "item": { "type": "agentMessage", "id": item_id, "text": text }
                }),
            )
            .await;
        state
            .notify(
                "turn/completed",
                json!({ "threadId": tid, "turn": turn("completed") }),
            )
            .await;
    }
    // Codex says the goal is done only after its last turn completed.
    set_goal(state, tid, "completed").await;
}
