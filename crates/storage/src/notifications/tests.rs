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
    // Not known until a message says so; a command is no conversation.
    assert_eq!((b.is_direct, b.last_inbound_at), (None, None));
    s.note_inbound(&ch.id, "room", "42", true, false)
        .await
        .unwrap();
    let b = s.find_binding(&ch.id, "room", "42").await.unwrap().unwrap();
    assert_eq!((b.is_direct, b.last_inbound_at), (Some(true), None));
    s.note_inbound(&ch.id, "room", "42", true, true)
        .await
        .unwrap();
    // Binding the same thread again moves it.
    let moved = s.bind_chat(&ch.id, "room", "42", &other).await.unwrap();
    assert_eq!(moved.id, b.id);
    assert_eq!(moved.session_id, other);
    assert_eq!(moved.last_message_id, None);
    assert!(moved.is_direct == Some(true) && moved.last_inbound_at.is_some());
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

#[tokio::test]
async fn a_session_is_read_at_once_and_its_approvals_stay_open() {
    let s = SqliteSessionStore::in_memory().await.unwrap();
    let (a, b) = (session(&s).await, session(&s).await);
    s.insert_notification(&note("n1", &a, "turn_completed", ""))
        .await
        .unwrap();
    s.insert_notification(&note("n2", &a, "needs_approval", "c1"))
        .await
        .unwrap();
    s.insert_notification(&note("n3", &b, "turn_completed", ""))
        .await
        .unwrap();
    let read = s.mark_session_notifications_read(&a).await.unwrap();
    let mut ids: Vec<_> = read.iter().map(|n| n.id.as_str()).collect();
    ids.sort();
    assert_eq!(ids, ["n1", "n2"]);
    let counts = s.notification_counts().await.unwrap();
    assert_eq!((counts.unread, counts.approval), (1, 1));
    assert!(
        s.mark_session_notifications_read(&a)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn sent_messages_are_kept_per_channel_and_go_with_it() {
    let s = SqliteSessionStore::in_memory().await.unwrap();
    let input = ChannelInput {
        name: "Relay".into(),
        kind: "relay".into(),
        mode: "notify_only".into(),
        enabled: true,
        config_json: "{}".into(),
        rules_json: "{}".into(),
        chat_policy_json: "{}".into(),
    };
    s.create_channel("ch1", &input).await.unwrap();
    let sent = |n: &str, m: &str| SentMessage {
        notification_id: n.into(),
        channel_id: "ch1".into(),
        platform_message_id: m.into(),
        chat_id: "room".into(),
        thread_id: Some("7".into()),
    };
    s.remember_sent(&sent("n1", "m1")).await.unwrap();
    s.remember_sent(&sent("n1", "m2")).await.unwrap();
    assert_eq!(s.sent_messages("n1").await.unwrap(), [sent("n1", "m2")]);
    assert_eq!(
        s.sent_notification("ch1", "m2").await.unwrap().as_deref(),
        Some("n1")
    );
    assert_eq!(s.sent_notification("ch1", "m1").await.unwrap(), None);
    s.delete_channel("ch1").await.unwrap();
    assert!(s.sent_messages("n1").await.unwrap().is_empty());
}

#[tokio::test]
async fn chats_keep_their_defaults_until_the_channel_goes() {
    let s = SqliteSessionStore::in_memory().await.unwrap();
    let input = ChannelInput {
        name: "L".into(),
        kind: "loopback".into(),
        mode: "bidirectional".into(),
        enabled: true,
        config_json: "{}".into(),
        rules_json: "{}".into(),
        chat_policy_json: "{}".into(),
    };
    s.create_channel("ch", &input).await.unwrap();
    let none = ChatSettings::default();
    assert_eq!(s.chat_settings("ch", "room", "").await.unwrap(), none);
    let mut set = ChatSettings {
        preset_id: Some("p".into()),
        project_id: None,
        agent_id: None,
    };
    s.save_chat_settings("ch", "room", "", &set).await.unwrap();
    set.project_id = Some("q".into());
    set.agent_id = Some("a".into());
    s.save_chat_settings("ch", "room", "", &set).await.unwrap();
    assert_eq!(s.chat_settings("ch", "room", "").await.unwrap(), set);
    assert_eq!(s.chat_settings("ch", "room", "42").await.unwrap(), none);
    s.delete_channel("ch").await.unwrap();
    assert_eq!(s.chat_settings("ch", "room", "").await.unwrap(), none);
}

#[tokio::test]
async fn a_notification_is_resolved_once() {
    let s = SqliteSessionStore::in_memory().await.unwrap();
    let sid = session(&s).await;
    s.insert_notification(&note("a", &sid, "elicitation_required", ""))
        .await
        .unwrap();
    let n = s.resolve_notification("a").await.unwrap().unwrap();
    assert!(n.is_read && n.resolved_at.is_some());
    assert!(s.resolve_notification("a").await.unwrap().is_none());
    assert!(s.resolve_notification("nope").await.unwrap().is_none());
}

#[tokio::test]
async fn deliverables_are_those_of_the_assistant_since_then() {
    use crate::attachments::{AttachmentStore, NewAttachment, NewDeliverable};
    let s = SqliteSessionStore::in_memory().await.unwrap();
    let sid = session(&s).await;
    let deliver = async |name: &str| {
        s.save_deliverable(NewDeliverable {
            session_id: sid.clone(),
            bytes: name.into(),
            filename: name.into(),
            source_path: None,
        })
        .await
        .unwrap()
    };
    deliver("old.txt").await;
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let since = crate::now_ms();
    deliver("a.txt").await;
    s.save_attachment(NewAttachment {
        session_id: Some(sid.clone()),
        bytes: b"mine".to_vec(),
        filename: Some("mine.txt".into()),
    })
    .await
    .unwrap();
    deliver("b.txt").await;
    let got = s.deliverables_since(&sid, since).await.unwrap();
    let names: Vec<_> = got.iter().filter_map(|a| a.filename.as_deref()).collect();
    assert_eq!(names, ["a.txt", "b.txt"]);
}
