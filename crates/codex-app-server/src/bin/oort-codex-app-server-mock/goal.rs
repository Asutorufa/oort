//! A goal Codex pursues by itself (#183): a `goal_run` prompt makes the goal active, and once its
//! turn completed Codex runs two more turns of its own — the last one with a pause longer than
//! Oort's quiet heuristic — before it marks the goal complete.
//!
//! Resuming a paused goal whose objective is [`RESUME_OBJECTIVE`] (#185) starts Codex's own turn
//! at once — `turn/started` goes out before the goal's update and the `thread/goal/set` answer —
//! and that turn pauses longer than the quiet heuristic in the middle.

use std::sync::atomic::Ordering;
use std::time::Duration;

use serde_json::{Value, json};

use super::ServerState;

/// How long the last goal turn says nothing in the middle (longer than `AUTONOMOUS_QUIET`).
const PAUSE: Duration = Duration::from_millis(3_500);

/// A paused goal with this objective goes on with a turn of its own when resumed.
pub(super) const RESUME_OBJECTIVE: &str = "resume_run";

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

fn turn_json(turn_id: &str, status: &str) -> Value {
    json!({ "id": turn_id, "status": status, "items": [], "error": null })
}

/// Codex begins a turn of its own: returns its id.
pub(super) async fn begin_turn(state: &ServerState, tid: &str) -> String {
    let turn_id = format!("turn_{}", state.next_id.fetch_add(1, Ordering::Relaxed));
    state
        .notify(
            "turn/started",
            json!({ "threadId": tid, "turn": turn_json(&turn_id, "inProgress") }),
        )
        .await;
    turn_id
}

/// The rest of a turn Codex began by itself: one message, with a long pause in it if `pause`.
async fn finish_turn(state: &ServerState, tid: &str, turn_id: &str, step: u32, pause: bool) {
    let item_id = format!("goal_msg_{step}");
    let text = format!("Goal step {step}.");
    state
        .notify(
            "item/agentMessage/delta",
            json!({ "threadId": tid, "turnId": turn_id, "itemId": item_id, "delta": text }),
        )
        .await;
    if pause {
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
            json!({ "threadId": tid, "turn": turn_json(turn_id, "completed") }),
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
        let turn_id = begin_turn(state, tid).await;
        finish_turn(state, tid, &turn_id, step, step == 2).await;
    }
    // Codex says the goal is done only after its last turn completed (`"complete"` on the wire).
    set_goal(state, tid, "complete").await;
}

/// After `thread/goal/set` resumed the goal (its turn began with [`begin_turn`]): the turn goes
/// on, with a pause in the middle, and the goal is done with it.
pub(super) async fn resumed_turn(state: &ServerState, tid: &str, turn_id: &str) {
    tokio::time::sleep(Duration::from_millis(100)).await;
    finish_turn(state, tid, turn_id, 1, true).await;
    set_goal(state, tid, "complete").await;
}
