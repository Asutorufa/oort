use std::sync::Arc;
use std::time::Duration;

use crate::analytics::{AnalyticsStore, ToolKind, ToolUsageRecord};
use oort_agent::testing::executor;
use oort_agent::{
    AgentState, ConfigStore, FrozenToolset, McpAuth, McpServerRecord, McpTransportKind,
    MemoryRecord, MemoryStore, NewSession, SessionSnapshot, SessionStore, StepDelta,
};
use oort_llm::Message;
use sqlx::Connection;

use crate::SqliteSessionStore;

use super::SYSTEM;

fn temp_db_path(tag: &str) -> std::path::PathBuf {
    std::env::temp_dir()
        .join(format!("oort-storage-{tag}-{}", uuid::Uuid::now_v7()))
        .join("oort.db")
}

fn cleanup_temp_db(db_path: &std::path::Path) {
    if let Some(dir) = db_path.parent() {
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[tokio::test]
async fn file_store_configures_wal_normal_sync_and_bounded_pool() {
    let db_path = temp_db_path("pragmas");
    let url = format!("sqlite://{}", db_path.display());
    let store = SqliteSessionStore::connect(&url).await.unwrap();

    // One writer connection, several read-only readers (#194).
    assert_eq!(store.pool().options().get_max_connections(), 1);
    assert_eq!(store.read_pool().options().get_max_connections(), 4);

    let reader_mode: String = sqlx::query_scalar("PRAGMA journal_mode")
        .fetch_one(store.read_pool())
        .await
        .unwrap();
    assert_eq!(reader_mode.to_lowercase(), "wal");

    let journal_mode: String = sqlx::query_scalar("PRAGMA journal_mode")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(journal_mode.to_lowercase(), "wal");

    let synchronous: i64 = sqlx::query_scalar("PRAGMA synchronous")
        .fetch_one(store.pool())
        .await
        .unwrap();
    // 1 = NORMAL (recommended for WAL)
    assert_eq!(synchronous, 1);

    let busy_timeout: i64 = sqlx::query_scalar("PRAGMA busy_timeout")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(busy_timeout, 15_000);

    let foreign_keys: i64 = sqlx::query_scalar("PRAGMA foreign_keys")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(foreign_keys, 1);

    drop(store);
    cleanup_temp_db(&db_path);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_writes_on_file_db_never_hit_sqlite_busy() {
    let db_path = temp_db_path("concurrent");
    let url = format!("sqlite://{}", db_path.display());
    let store = Arc::new(SqliteSessionStore::connect(&url).await.unwrap());
    let frozen = Arc::new(FrozenToolset::freeze(executor(&[]).as_ref()).unwrap());

    let mut handles = Vec::new();
    for worker in 0..8usize {
        let store = store.clone();
        let frozen = frozen.clone();
        handles.push(tokio::spawn(async move {
            let state = AgentState::with_tools(SYSTEM, vec![Message::user("hello")], &frozen);
            let id = store
                .create_session(
                    NewSession {
                        title: format!("worker-{worker}"),
                        provider: "mock".into(),
                        model: "mock-model".into(),
                        ..Default::default()
                    },
                    &state,
                )
                .await
                .unwrap();

            for step in 0..15u64 {
                let mut snap = SessionSnapshot::from_state(&state);
                snap.turn = step as u32 + 1;
                let delta = StepDelta {
                    first_seq: 1 + step,
                    messages: vec![(Message::assistant(format!("reply {worker}-{step}")), None)],
                    first_epoch: 1,
                    checkpoints: vec![],
                    llm_calls: vec![],
                    snapshot: snap.clone(),
                };
                store.commit_step(&id, &delta).await.unwrap();
                store.update_session_status(&id, &snap).await.unwrap();
                store
                    .set_title(&id, &format!("worker-{worker}-step-{step}"))
                    .await
                    .unwrap();
                store
                    .record_tool_call(&ToolUsageRecord {
                        session_id: Some(id.clone()),
                        tool_name: "read_file".into(),
                        tool_kind: ToolKind::Builtin,
                        duration_ms: Some(12),
                        is_error: false,
                        at_ms: crate::now_ms(),
                    })
                    .await
                    .unwrap();
                // Exercises a transaction that runs SELECT before UPDATE (`switch_active_branch`).
                store.switch_active_branch(&id, &id).await.unwrap();
                let _ = store.list_sessions().await.unwrap();
            }
        }));
    }

    for h in handles {
        h.await.unwrap();
    }

    let sessions = store.list_sessions().await.unwrap();
    assert_eq!(sessions.len(), 8);
    assert_eq!(store.pool().size(), 1);
    assert!(store.read_pool().size() <= 4);

    drop(store);
    cleanup_temp_db(&db_path);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn external_write_lock_waits_and_succeeds() {
    let db_path = temp_db_path("external-lock");
    let url = format!("sqlite://{}", db_path.display());
    let store = Arc::new(SqliteSessionStore::connect(&url).await.unwrap());
    let frozen = FrozenToolset::freeze(executor(&[]).as_ref()).unwrap();
    let state = AgentState::with_tools(SYSTEM, vec![Message::user("hi")], &frozen);
    let id = store
        .create_session(
            NewSession {
                title: "initial".into(),
                provider: "mock".into(),
                model: "mock-model".into(),
                ..Default::default()
            },
            &state,
        )
        .await
        .unwrap();

    // Hold a real SQLite write lock from an independent connection outside the pool.
    let mut ext = sqlx::SqliteConnection::connect(&url).await.unwrap();
    sqlx::query("BEGIN IMMEDIATE")
        .execute(&mut ext)
        .await
        .unwrap();

    let releaser = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(80)).await;
        sqlx::query("COMMIT").execute(&mut ext).await.unwrap();
    });

    store.set_title(&id, "after-lock").await.unwrap();
    releaser.await.unwrap();

    let loaded = store.load_state(&id).await.unwrap();
    assert_eq!(loaded.meta.title, "after-lock");

    drop(store);
    cleanup_temp_db(&db_path);
}

/// Config writes (adding an MCP server, memories) racing live `commit_step` writes must all go
/// through the single writer connection instead of competing for SQLite's write lock (#192).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn config_writes_alongside_session_commits_never_hit_sqlite_busy() {
    let db_path = temp_db_path("config-vs-commit");
    let url = format!("sqlite://{}", db_path.display());
    let store = Arc::new(SqliteSessionStore::connect(&url).await.unwrap());
    let frozen = Arc::new(FrozenToolset::freeze(executor(&[]).as_ref()).unwrap());

    let mut handles = Vec::new();
    for worker in 0..4usize {
        let store = store.clone();
        let frozen = frozen.clone();
        handles.push(tokio::spawn(async move {
            let state = AgentState::with_tools(SYSTEM, vec![Message::user("hello")], &frozen);
            let id = store
                .create_session(
                    NewSession {
                        title: format!("session-{worker}"),
                        provider: "mock".into(),
                        model: "mock-model".into(),
                        ..Default::default()
                    },
                    &state,
                )
                .await
                .unwrap();
            for step in 0..20u64 {
                let mut snap = SessionSnapshot::from_state(&state);
                snap.turn = step as u32 + 1;
                let delta = StepDelta {
                    first_seq: 1 + step,
                    messages: vec![(Message::assistant(format!("reply {worker}-{step}")), None)],
                    first_epoch: 1,
                    checkpoints: vec![],
                    llm_calls: vec![],
                    snapshot: snap,
                };
                store.commit_step(&id, &delta).await.unwrap();
                store
                    .set_model(&id, &format!("model-{step}"))
                    .await
                    .unwrap();
            }
        }));
    }
    for worker in 0..4usize {
        let store = store.clone();
        handles.push(tokio::spawn(async move {
            for i in 0..20usize {
                let mut server = McpServerRecord {
                    id: format!("m-{worker}-{i}"),
                    name: format!("server-{worker}-{i}"),
                    transport: McpTransportKind::StreamableHttp,
                    url: Some("http://localhost/mcp".into()),
                    command: None,
                    args: vec![],
                    env: Default::default(),
                    headers: Default::default(),
                    auth: McpAuth::None,
                    is_enabled: true,
                    created_at: 1,
                    updated_at: 1,
                };
                store.create_mcp_server(&server).await.unwrap();
                server.is_enabled = false;
                server.updated_at = 2;
                store.update_mcp_server(&server).await.unwrap();
                store
                    .create_memory(&MemoryRecord {
                        id: format!("mem-{worker}-{i}"),
                        title: format!("note {worker} {i}"),
                        content: "concurrent write".into(),
                        tags: vec![],
                        scope: "global".into(),
                        created_at: 1,
                        updated_at: 1,
                    })
                    .await
                    .unwrap();
                if i % 2 == 0 {
                    store.delete_mcp_server(&server.id).await.unwrap();
                }
            }
        }));
    }

    for h in handles {
        h.await.unwrap();
    }

    assert_eq!(store.list_mcp_servers().await.unwrap().len(), 4 * 10);
    assert_eq!(store.list_sessions().await.unwrap().len(), 4);
    assert_eq!(store.pool().size(), 1);
    assert!(store.read_pool().size() <= 4);

    drop(store);
    cleanup_temp_db(&db_path);
}

/// The read pool is opened read-only, so a write that forgets to use `write_pool` fails fast
/// instead of racing the writer (#194).
#[tokio::test]
async fn read_pool_rejects_writes() {
    let db_path = temp_db_path("read-only");
    let url = format!("sqlite://{}", db_path.display());
    let store = SqliteSessionStore::connect(&url).await.unwrap();

    let err = sqlx::query("UPDATE sessions SET title = 'x'")
        .execute(store.read_pool())
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("readonly"),
        "expected a read-only error, got {err}"
    );
    // The writer still works.
    sqlx::query("UPDATE sessions SET title = 'x'")
        .execute(store.pool())
        .await
        .unwrap();

    drop(store);
    cleanup_temp_db(&db_path);
}

/// Without WAL support the store collapses to one connection in `DELETE` journal mode with
/// `synchronous = FULL`, shared by reads and writes, and concurrent work still succeeds.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rollback_journal_fallback_shares_one_connection() {
    use std::str::FromStr;

    let db_path = temp_db_path("rollback");
    std::fs::create_dir_all(db_path.parent().unwrap()).unwrap();
    let opts =
        sqlx::sqlite::SqliteConnectOptions::from_str(&format!("sqlite://{}", db_path.display()))
            .unwrap()
            .create_if_missing(true);
    let pools = crate::pools::open_rollback_for_test(opts).await;
    let store = Arc::new(SqliteSessionStore::from_pools(pools, false).await.unwrap());

    assert_eq!(store.pool().options().get_max_connections(), 1);
    assert_eq!(store.read_pool().options().get_max_connections(), 1);
    let mode: String = sqlx::query_scalar("PRAGMA journal_mode")
        .fetch_one(store.read_pool())
        .await
        .unwrap();
    assert_eq!(mode.to_lowercase(), "delete");
    let synchronous: i64 = sqlx::query_scalar("PRAGMA synchronous")
        .fetch_one(store.pool())
        .await
        .unwrap();
    // 2 = FULL
    assert_eq!(synchronous, 2);

    let frozen = Arc::new(FrozenToolset::freeze(executor(&[]).as_ref()).unwrap());
    let mut handles = Vec::new();
    for worker in 0..4usize {
        let store = store.clone();
        let frozen = frozen.clone();
        handles.push(tokio::spawn(async move {
            let state = AgentState::with_tools(SYSTEM, vec![Message::user("hello")], &frozen);
            let id = store
                .create_session(
                    NewSession {
                        title: format!("worker-{worker}"),
                        provider: "mock".into(),
                        model: "mock-model".into(),
                        ..Default::default()
                    },
                    &state,
                )
                .await
                .unwrap();
            for step in 0..10u64 {
                let mut snap = SessionSnapshot::from_state(&state);
                snap.turn = step as u32 + 1;
                let delta = StepDelta {
                    first_seq: 1 + step,
                    messages: vec![(Message::assistant(format!("reply {worker}-{step}")), None)],
                    first_epoch: 1,
                    checkpoints: vec![],
                    llm_calls: vec![],
                    snapshot: snap,
                };
                store.commit_step(&id, &delta).await.unwrap();
                store.switch_active_branch(&id, &id).await.unwrap();
                let _ = store.list_sessions().await.unwrap();
                let _ = store.load_state(&id).await.unwrap();
            }
        }));
    }
    for h in handles {
        h.await.unwrap();
    }

    assert_eq!(store.list_sessions().await.unwrap().len(), 4);
    assert_eq!(store.pool().size(), 1);
    assert_eq!(store.read_pool().size(), 1);

    drop(store);
    cleanup_temp_db(&db_path);
}
