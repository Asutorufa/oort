//! Who a session may answer across projects (`session_reply_peers`, #320).

use super::*;

async fn new_session(store: &SqliteSessionStore) -> SessionId {
    let state = AgentState::without_tools(String::new(), vec![]);
    let meta = NewSession {
        id: None,
        title: String::new(),
        title_source: Default::default(),
        provider: "mock".into(),
        model: "mock-model".into(),
        config: serde_json::json!({}),
        approval_policy: Default::default(),
        lineage: Lineage::default(),
        reasoning_effort: Default::default(),
        enabled_server_tools: None,
        session_mode: Default::default(),
    };
    store.create_session(meta, &state).await.unwrap()
}

async fn rows(store: &SqliteSessionStore) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM session_reply_peers")
        .fetch_one(store.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn reply_peers_survive_a_restart_and_go_with_either_session() {
    let dir = std::env::temp_dir().join(format!("oort-storage-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&dir).unwrap();
    let url = format!("sqlite://{}", dir.join("t.db").display());
    let store = SqliteSessionStore::connect(&url).await.unwrap();
    let (a, b, c) = (
        new_session(&store).await,
        new_session(&store).await,
        new_session(&store).await,
    );
    store.record_reply_peer(&a, &b).await.unwrap();
    store.record_reply_peer(&a, &b).await.unwrap();
    store.record_reply_peer(&c, &a).await.unwrap();
    assert_eq!(rows(&store).await, 2);
    // Nobody answers a session that is gone.
    assert!(store.record_reply_peer(&a, "missing").await.is_err());
    drop(store);

    let store = SqliteSessionStore::connect(&url).await.unwrap();
    assert!(store.is_reply_peer(&a, &b).await.unwrap());
    assert!(store.is_reply_peer(&c, &a).await.unwrap());
    // One way only.
    assert!(!store.is_reply_peer(&b, &a).await.unwrap());
    assert!(!store.is_reply_peer(&a, &c).await.unwrap());

    store.delete_session(&b).await.unwrap();
    assert!(!store.is_reply_peer(&a, &b).await.unwrap());
    assert_eq!(rows(&store).await, 1);
    store.delete_session(&c).await.unwrap();
    assert_eq!(rows(&store).await, 0);
    drop(store);
    std::fs::remove_dir_all(dir).ok();
}

#[tokio::test]
async fn a_private_chat_is_never_a_reply_peer() {
    let disk = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let routed = crate::private::Routed::new(
        disk.clone() as Arc<dyn SessionStore>,
        Arc::new(crate::private::PrivateStore::new("unused-private-files")),
    );
    let (a, b) = (new_session(&disk).await, new_session(&disk).await);
    let private = format!("{PRIVATE_SESSION_PREFIX}x");
    routed.record_reply_peer(&a, &private).await.unwrap();
    routed.record_reply_peer(&private, &a).await.unwrap();
    assert_eq!(rows(&disk).await, 0);
    assert!(!routed.is_reply_peer(&a, &private).await.unwrap());
    assert!(!routed.is_reply_peer(&private, &a).await.unwrap());

    routed.record_reply_peer(&a, &b).await.unwrap();
    assert!(routed.is_reply_peer(&a, &b).await.unwrap());
}
