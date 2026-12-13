use super::*;
use crate::SqliteSessionStore;
use oort_agent::{NewSession, SessionStore};

async fn session(s: &SqliteSessionStore) -> String {
    let state = oort_agent::AgentState::with_tools(
        "sys",
        vec![],
        &oort_agent::FrozenToolset::freeze(&oort_agent::LocalToolExecutor::new()).unwrap(),
    );
    s.create_session(
        NewSession {
            id: None,
            title: "t".into(),
            title_source: Default::default(),
            provider: "mock".into(),
            model: "m".into(),
            config: serde_json::json!({}),
            approval_policy: Default::default(),
            lineage: Default::default(),
            reasoning_effort: Default::default(),
            enabled_server_tools: None,
            session_mode: Default::default(),
        },
        &state,
    )
    .await
    .unwrap()
}

fn note(id: &str, session: &str, event: &str, call: &str) -> NewNotification {
    NewNotification {
        id: id.into(),
        session_id: Some(session.into()),
        event_type: event.into(),
        severity: "warn".into(),
        title: "t".into(),
        body: String::new(),
        payload_json: serde_json::json!({ "call_id": call }).to_string(),
    }
}

#[tokio::test]
async fn inbox_counts_filters_and_clears() {
    let s = SqliteSessionStore::in_memory().await.unwrap();
    let sid = session(&s).await;
    s.insert_notification(&note("a", &sid, "needs_approval", "c1"))
        .await
        .unwrap();
    s.insert_notification(&note("b", &sid, "turn_completed", ""))
        .await
        .unwrap();
    let c = s.notification_counts().await.unwrap();
    assert_eq!((c.all, c.unread, c.approval), (2, 2, 1));
    let approvals = s
        .list_notifications(NotificationFilter::Approval, 50, None)
        .await
        .unwrap();
    assert_eq!(approvals.len(), 1);
    assert_eq!(approvals[0].id, "a");

    s.mark_all_notifications_read().await.unwrap();
    // An open approval survives `Clear read`.
    assert_eq!(s.delete_read_notifications().await.unwrap(), vec!["b"]);
    // Only the matching call is answered.
    let none = s
        .resolve_approval_notifications(&sid, Some("other"))
        .await
        .unwrap();
    assert!(none.is_empty());
    let done = s
        .resolve_approval_notifications(&sid, Some("c1"))
        .await
        .unwrap();
    assert_eq!(done.len(), 1);
    assert!(done[0].resolved_at.is_some());
    assert_eq!(s.notification_counts().await.unwrap().approval, 0);
    assert_eq!(s.delete_read_notifications().await.unwrap(), vec!["a"]);
}

#[tokio::test]
async fn deleting_a_session_keeps_its_notifications_without_a_link() {
    let s = SqliteSessionStore::in_memory().await.unwrap();
    let sid = session(&s).await;
    s.insert_notification(&note("a", &sid, "turn_completed", ""))
        .await
        .unwrap();
    s.delete_session(&sid).await.unwrap();
    let n = s.get_notification("a").await.unwrap().unwrap();
    assert_eq!(n.session_id, None);
}

#[tokio::test]
async fn channels_and_bindings() {
    let s = SqliteSessionStore::in_memory().await.unwrap();
    let web = s.list_channels().await.unwrap();
    assert_eq!(web[0].id, WEB_CHANNEL);
    assert!(s.delete_channel(WEB_CHANNEL).await.is_err());

    let input = ChannelInput {
        name: "Loopback".into(),
        kind: "loopback".into(),
        mode: "bidirectional".into(),
        enabled: true,
        config_json: "{}".into(),
        rules_json: "{}".into(),
        chat_policy_json: "{}".into(),
    };
    let ch = s.create_channel("ch1", &input).await.unwrap();
    let sid = session(&s).await;
    let other = session(&s).await;
    let b = s.bind_chat(&ch.id, "room", "42", &sid).await.unwrap();
    s.touch_binding(&b.id, "m1").await.unwrap();
    // Binding the same thread again moves it.
    let moved = s.bind_chat(&ch.id, "room", "42", &other).await.unwrap();
    assert_eq!(moved.id, b.id);
    assert_eq!(moved.session_id, other);
    assert_eq!(moved.last_message_id, None);
    assert_eq!(s.list_bindings(&ch.id).await.unwrap().len(), 1);
    assert!(s.session_bindings(&sid).await.unwrap().is_empty());
    assert!(
        s.find_binding(&ch.id, "room", "42")
            .await
            .unwrap()
            .is_some()
    );
    s.delete_channel(&ch.id).await.unwrap();
    assert!(s.list_bindings(&ch.id).await.unwrap().is_empty());
}
