//! Notices shown between the messages (`session_notices`).

use super::*;

fn notice(id: &str, after_seq: i64, created_at: i64) -> SessionNotice {
    SessionNotice {
        id: id.into(),
        after_seq,
        kind: SessionNotice::NOTICE.into(),
        level: NoticeLevel::Info,
        message: format!("about {id}"),
        meta: None,
        created_at,
    }
}

async fn ids(store: &dyn SessionStore, session: &str) -> Vec<String> {
    let list = store.list_notices(session).await.unwrap();
    list.into_iter().map(|n| n.id).collect()
}

#[tokio::test]
async fn notices_keep_their_place_beside_the_history() {
    let h = Harness::new(vec![]).await;
    let (id, _) = h
        .create(vec![Message::user("a"), Message::assistant("b")])
        .await;
    let adjusted = SessionNotice {
        kind: SessionNotice::THINKING_ADJUSTED.into(),
        level: NoticeLevel::Warning,
        meta: Some(serde_json::json!({ "asked": "max", "sent": "high" })),
        ..notice("adjusted", 0, 30)
    };
    for n in [
        notice("last", 1, 40),
        adjusted.clone(),
        notice("tie", 0, 30),
        notice("first", -1, 50),
    ] {
        h.store.add_notice(&id, &n).await.unwrap();
    }
    assert_eq!(
        ids(&*h.store, &id).await,
        ["first", "adjusted", "tie", "last"]
    );
    assert_eq!(h.store.list_notices(&id).await.unwrap()[1], adjusted);
    // The model's view of the session does not change.
    let state = h.store.load_state(&id).await.unwrap().state;
    assert_eq!(
        state.messages(),
        [Message::user("a"), Message::assistant("b")]
    );

    // A fork of the first message gets copies of its own.
    let (fork, _) = h.create(vec![Message::user("a")]).await;
    h.store.copy_notices(&id, &fork, 1).await.unwrap();
    let copies = h.store.list_notices(&fork).await.unwrap();
    let said: Vec<_> = copies.iter().map(|n| n.message.as_str()).collect();
    assert_eq!(said, ["about first", "about adjusted", "about tie"]);
    assert_eq!(copies[1].meta, adjusted.meta);

    // They go with their session, and only with it.
    h.store.delete_session(&id).await.unwrap();
    assert!(ids(&*h.store, &id).await.is_empty());
    assert_eq!(ids(&*h.store, &fork).await.len(), 3);
}

#[tokio::test]
async fn the_table_refuses_what_no_chat_could_show() {
    let h = Harness::new(vec![]).await;
    let (id, _) = h.create(vec![Message::user("a")]).await;
    assert!(
        h.store
            .add_notice("nope", &notice("a", 0, 1))
            .await
            .is_err()
    );
    assert!(h.store.add_notice(&id, &notice("b", -2, 1)).await.is_err());
    h.store.add_notice(&id, &notice("c", 0, 1)).await.unwrap();
    assert!(h.store.add_notice(&id, &notice("c", 0, 2)).await.is_err());
    let odd = sqlx::query("UPDATE session_notices SET level = 'loud'")
        .execute(h.store.pool())
        .await;
    assert!(odd.is_err());
}
