//! Subagent threads routed by [`Router`] (#181).

use super::*;
use crate::external_agent::events::{ExternalToolContent, ExternalToolStatus};
use serde_json::Value;

const ROOT: &str = "thr_root";
const CHILD: &str = "thr_child";

fn n(method: &str, params: Value) -> CodexNotification {
    CodexNotification::parse(method.into(), params)
}

fn activity(id: &str, kind: &str) -> CodexNotification {
    n(
        "item/completed",
        json!({
            "threadId": ROOT,
            "turnId": "t1",
            "item": {
                "type": "subAgentActivity",
                "id": id,
                "agentPath": "/root/research",
                "agentThreadId": CHILD,
                "kind": kind,
            }
        }),
    )
}

fn child(method: &str, mut params: Value) -> CodexNotification {
    params["threadId"] = json!(CHILD);
    n(method, params)
}

fn router() -> Router {
    Router::new(ROOT.into(), Arc::default())
}

/// The subagent events in `updates` (child id, event).
fn sub_events(updates: &[ExternalUpdate]) -> Vec<(String, ExternalSubagentEvent)> {
    updates
        .iter()
        .filter_map(|u| match u {
            ExternalUpdate::Subagent { child_id, event } => {
                Some((child_id.clone(), (**event).clone()))
            }
            _ => None,
        })
        .collect()
}

/// The subagent's own output carried by `e`.
fn inner(e: &ExternalSubagentEvent) -> Option<&ExternalUpdate> {
    match e {
        ExternalSubagentEvent::Update(u) => Some(u),
        _ => None,
    }
}

fn prompts(updates: &[ExternalUpdate]) -> Vec<String> {
    sub_events(updates)
        .into_iter()
        .filter_map(|(_, e)| match e {
            ExternalSubagentEvent::Prompt(t) => Some(t),
            _ => None,
        })
        .collect()
}

fn card(updates: &[ExternalUpdate]) -> &crate::external_agent::events::ExternalToolCallUpdate {
    updates
        .iter()
        .find_map(|u| match u {
            ExternalUpdate::ToolCall(c) | ExternalUpdate::ToolCallUpdate(c) => Some(c),
            _ => None,
        })
        .expect("a card update")
}

fn rollout(tag: &str, body: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("oort-codex-sub-{}-{tag}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("rollout.jsonl");
    let text = format!(
        "Message Type: NEW_TASK\nTask name: /root/research\nSender: /root\nPayload:\n{body}"
    );
    let line = if body.is_empty() {
        json!({ "payload": { "content": [{ "text": text }], "encrypted_content": "gAAA" } })
    } else {
        json!({ "payload": { "content": [{ "text": text }] } })
    };
    std::fs::write(&path, format!("{line}\n")).unwrap();
    path
}

#[test]
fn activities_of_one_subagent_share_one_card_and_its_stream_is_routed() {
    let path = rollout("v2", "Find the license");
    let mut r = router();
    let started = r.notification(n(
        "thread/started",
        json!({ "thread": {
            "id": CHILD,
            "path": path.display().to_string(),
            "source": { "subAgent": { "thread_spawn": { "parent_thread_id": ROOT } } },
        } }),
    ));
    let ev = sub_events(&started);
    assert!(
        matches!(&ev[..], [(c, ExternalSubagentEvent::Linked(i))] if c == CHILD && i.tool_call_id.is_none())
    );

    let first = r.notification(activity("act_1", "started"));
    let c = card(&first);
    assert_eq!(c.id, "act_1");
    assert_eq!(c.name.as_deref(), Some("codex_subagent:activity"));
    assert_eq!(c.status, Some(ExternalToolStatus::InProgress));
    let linked = sub_events(&first)
        .into_iter()
        .find_map(|(_, e)| match e {
            ExternalSubagentEvent::Linked(i) => Some(i),
            _ => None,
        })
        .unwrap();
    assert_eq!(linked.tool_call_id.as_deref(), Some("act_1"));
    assert_eq!(linked.label.as_deref(), Some("/root/research"));
    // v2: the task comes from the rollout file.
    assert_eq!(prompts(&first), vec!["Find the license".to_string()]);

    // The child's own stream is no longer dropped.
    let delta = r.notification(child(
        "item/agentMessage/delta",
        json!({ "turnId": "c1", "itemId": "m", "delta": "hi" }),
    ));
    let ev = sub_events(&delta);
    assert_eq!(ev.len(), 1);
    assert!(matches!(inner(&ev[0].1), Some(ExternalUpdate::AgentTextDelta(t)) if t == "hi"));
    let done = r.notification(child(
        "item/completed",
        json!({ "turnId": "c1", "item": { "type": "agentMessage", "id": "m", "text": "report" } }),
    ));
    assert!(sub_events(&done).is_empty());
    let ended = r.notification(child(
        "turn/completed",
        json!({ "turn": { "id": "c1", "status": "completed" } }),
    ));
    assert!(matches!(
        &sub_events(&ended)[..],
        [(
            _,
            ExternalSubagentEvent::TurnEnded {
                interrupted: false,
                error: None
            }
        )]
    ));

    // A follow-up updates the same card; completion reports the child's last answer.
    let again = r.notification(activity("act_2", "interacted"));
    assert_eq!(card(&again).id, "act_1");
    let fin = r.notification(activity("act_3", "completed"));
    let c = card(&fin);
    assert_eq!(c.id, "act_1");
    assert_eq!(c.status, Some(ExternalToolStatus::Completed));
    assert_eq!(
        c.content,
        Some(vec![ExternalToolContent::Text("report".into())])
    );
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn output_before_the_subagent_is_named_is_replayed() {
    let mut r = router();
    assert!(
        r.notification(child(
            "item/agentMessage/delta",
            json!({ "turnId": "c1", "itemId": "m", "delta": "early" }),
        ))
        .is_empty()
    );
    let out = r.notification(activity("act_1", "started"));
    assert!(sub_events(&out).iter().any(|(_, e)| matches!(
        inner(e),
        Some(ExternalUpdate::AgentTextDelta(t)) if t == "early"
    )));
}

#[test]
fn encrypted_or_missing_task_text_gets_a_placeholder() {
    let path = rollout("enc", "");
    let mut r = router();
    r.notification(n(
        "thread/started",
        json!({ "thread": { "id": CHILD, "path": path.display().to_string(), "parentThreadId": ROOT } }),
    ));
    let out = r.notification(activity("act_1", "started"));
    assert_eq!(
        prompts(&out),
        vec!["Delegated task to /root/research (content encrypted by Codex)".to_string()]
    );
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();

    // No rollout at all: a placeholder once the turn ends (no `thread/read` without a client).
    let mut r = router();
    r.notification(activity("act_1", "started"));
    assert_eq!(r.children.take_path_requests(), vec![CHILD.to_string()]);
    let out = r.children.on_path(CHILD, None);
    assert_eq!(
        prompts(&out),
        vec!["Delegated task to /root/research (content unavailable)".to_string()]
    );
}

#[test]
fn v1_collab_prompt_and_nested_subagents() {
    let mut r = router();
    let out = r.notification(n(
        "item/started",
        json!({ "threadId": ROOT, "turnId": "t1", "item": {
            "type": "collabToolCall", "id": "col_1", "tool": "spawn_agent", "status": "inProgress",
            "senderThreadId": ROOT, "newThreadId": CHILD, "prompt": "Check tests"
        } }),
    ));
    assert_eq!(
        card(&out).name.as_deref(),
        Some("codex_subagent:spawn_agent")
    );
    assert_eq!(prompts(&out), vec!["Check tests".to_string()]);
    // The child's own `userMessage` with the same text is not repeated.
    let um = r.notification(child(
        "item/started",
        json!({ "turnId": "c1", "item": { "type": "userMessage", "id": "u", "content": [{ "type": "text", "text": "Check tests" }] } }),
    ));
    assert!(prompts(&um).is_empty());

    // A grandchild: its card is the child's, its events are its own.
    let nested = r.notification(child(
        "item/started",
        json!({ "turnId": "c1", "item": {
            "type": "subAgentActivity", "id": "act_g", "agentPath": "/root/a/b",
            "agentThreadId": "thr_grand", "kind": "started"
        } }),
    ));
    let ev = sub_events(&nested);
    assert!(ev.iter().any(|(c, e)| c == CHILD
        && matches!(inner(e), Some(ExternalUpdate::ToolCall(u)) if u.id == "act_g")));
    assert!(ev.iter().any(|(c, e)| c == "thr_grand"
        && matches!(e, ExternalSubagentEvent::Linked(i) if i.parent_child_id.as_deref() == Some(CHILD))));
    let g = r.notification(n(
        "item/agentMessage/delta",
        json!({ "threadId": "thr_grand", "turnId": "g1", "itemId": "m", "delta": "deep" }),
    ));
    assert!(matches!(&sub_events(&g)[..], [(c, _)] if c == "thr_grand"));
}

#[test]
fn a_subagents_approval_is_named_and_closed_with_its_item() {
    let mut r = router();
    r.notification(activity("act_1", "started"));
    let (id, title) = r
        .children
        .approval_for(Some(CHILD), "cmd_1", "cargo test".into());
    assert_eq!(id, "subagent_cmd_1");
    assert_eq!(title, "[/root/research] cargo test");
    // The agent's own requests are unchanged.
    let (own, _) = r.children.approval_for(Some(ROOT), "cmd_2", "x".into());
    assert_eq!(own, "cmd_2");

    let out = r.notification(child(
        "item/completed",
        json!({ "turnId": "c1", "item": { "type": "commandExecution", "id": "cmd_1", "command": "cargo test", "status": "completed" } }),
    ));
    assert!(out.iter().any(|u| matches!(
        u,
        ExternalUpdate::ToolCallUpdate(c) if c.id == "subagent_cmd_1" && c.status == Some(ExternalToolStatus::Completed)
    )));
    assert!(sub_events(&out).iter().any(|(_, e)| matches!(
        inner(e),
        Some(ExternalUpdate::ToolCallUpdate(c)) if c.id == "cmd_1"
    )));
}
