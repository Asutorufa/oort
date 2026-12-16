//! Regression tests for scoped FTS5 indexing, Zstd tool-output compression,
//! historical backfill, append-only trigger preservation, and VACUUM reclamation (#231).

use oort_agent::{
    AgentState, CompactionCheckpoint, HistorySearchQuery, HistorySearchScope, NewSession,
    SessionStore,
};
use oort_llm::{ContentPart, Message, ToolCall, ToolResult};
use oort_storage::SqliteSessionStore;
use oort_storage::message_codec::ContentEncoding;
use oort_storage::storage_maintenance::StorageSettingsStore;
use serde_json::json;
use sqlx::Row;

fn new_session(title: &str) -> NewSession {
    NewSession {
        title: title.into(),
        ..NewSession::default()
    }
}

#[tokio::test]
async fn scoped_fts_excludes_tools_globally_but_preserves_in_session_tool_search() {
    let store = SqliteSessionStore::in_memory().await.unwrap();
    assert!(!store.fts_include_tools());

    let large_tool_output = format!(
        "DIAGNOSTIC_TOKEN_XYZ_999 {}",
        "repeated log line with payload data\n".repeat(40)
    );
    let large_arg_secret = "ARG_BLOB_SHOULD_NOT_INDEX_777";

    let state = AgentState::without_tools(
        "sys",
        vec![
            Message::user("Investigate the storage footprint"),
            Message::assistant_parts(vec![
                ContentPart::text("Checking logs now."),
                ContentPart::ToolCall(ToolCall::new(
                    "call_1",
                    "read_logs",
                    json!({ "filter": large_arg_secret }),
                )),
            ]),
            Message::tool_result(
                "call_1",
                Some("read_logs"),
                large_tool_output.clone(),
                false,
            ),
            Message::assistant("Found the root cause in compaction."),
        ],
    );
    let sid = store
        .create_session(new_session("Storage audit"), &state)
        .await
        .unwrap();

    // 1. Verify `role = 'tool'` payload >= 512 bytes is Zstd-compressed while user/assistant are plain TEXT.
    let rows = sqlx::query(
        "SELECT seq, role, content_encoding, length(content_json) AS text_len, length(content_blob) AS blob_len \
         FROM messages WHERE session_id = ? ORDER BY seq",
    )
    .bind(&sid)
    .fetch_all(store.read_pool())
    .await
    .unwrap();
    assert_eq!(rows.len(), 4);
    assert_eq!(
        rows[0].get::<i64, _>("content_encoding"),
        ContentEncoding::Plain.as_i64()
    );
    assert_eq!(
        rows[1].get::<i64, _>("content_encoding"),
        ContentEncoding::Plain.as_i64()
    );
    assert_eq!(
        rows[2].get::<i64, _>("content_encoding"),
        ContentEncoding::Zstd.as_i64()
    );
    assert_eq!(rows[2].get::<i64, _>("text_len"), 0);
    assert!(rows[2].get::<Option<i64>, _>("blob_len").unwrap() > 0);
    assert_eq!(
        rows[3].get::<i64, _>("content_encoding"),
        ContentEncoding::Plain.as_i64()
    );

    // 2. Verify round-trip via load_state and read_session_messages.
    let loaded = store.load_state(&sid).await.unwrap();
    assert_eq!(loaded.state.messages(), state.messages());
    let replayed = store.read_session_messages(&sid, 0, 3).await.unwrap();
    assert_eq!(replayed.len(), 4);
    assert_eq!(replayed[2].message, state.messages()[2]);

    // 3. Global FTS excludes tool outputs and tool_call arguments, but indexes user & assistant text.
    let fts_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM messages_fts WHERE session_id = ?")
            .bind(&sid)
            .fetch_one(store.read_pool())
            .await
            .unwrap();
    assert_eq!(
        fts_count, 3,
        "only user + 2 assistant text rows should be in messages_fts"
    );

    let global_tool_hits = store
        .search_session_history(&HistorySearchQuery {
            session_id: sid.clone(),
            query: "DIAGNOSTIC_TOKEN_XYZ_999".into(),
            scope: HistorySearchScope::All,
            before_compaction_only: false,
            roles: vec![],
            limit: 10,
        })
        .await
        .unwrap();
    assert!(global_tool_hits.is_empty());

    let global_arg_hits = store
        .search_session_history(&HistorySearchQuery {
            session_id: sid.clone(),
            query: large_arg_secret.into(),
            scope: HistorySearchScope::All,
            before_compaction_only: false,
            roles: vec![],
            limit: 10,
        })
        .await
        .unwrap();
    assert!(global_arg_hits.is_empty());

    let global_user_hits = store
        .search_session_history(&HistorySearchQuery {
            session_id: sid.clone(),
            query: "storage footprint".into(),
            scope: HistorySearchScope::All,
            before_compaction_only: false,
            roles: vec![],
            limit: 10,
        })
        .await
        .unwrap();
    assert_eq!(global_user_hits.len(), 1);
    assert_eq!(global_user_hits[0].seq, 0);

    // 4. In-session search (`scope = Current`) STILL finds compressed tool outputs.
    let local_tool_hits = store
        .search_session_history(&HistorySearchQuery {
            session_id: sid.clone(),
            query: "diagnostic_token_xyz_999".into(),
            scope: HistorySearchScope::Current,
            before_compaction_only: false,
            roles: vec!["tool".into()],
            limit: 10,
        })
        .await
        .unwrap();
    assert_eq!(local_tool_hits.len(), 1);
    assert_eq!(local_tool_hits[0].seq, 2);
    assert_eq!(local_tool_hits[0].role, "tool");
    assert!(
        local_tool_hits[0]
            .snippet
            .contains("DIAGNOSTIC_TOKEN_XYZ_999")
    );

    // Also works with before_compaction_only after a compaction checkpoint.
    store
        .save_compaction(
            &sid,
            1,
            &CompactionCheckpoint {
                up_to_index: 3,
                summary_message: Message::user("summary"),
            },
        )
        .await
        .unwrap();
    let pre_compact_hits = store
        .search_session_history(&HistorySearchQuery {
            session_id: sid.clone(),
            query: "DIAGNOSTIC_TOKEN_XYZ_999".into(),
            scope: HistorySearchScope::Current,
            before_compaction_only: true,
            roles: vec![],
            limit: 10,
        })
        .await
        .unwrap();
    assert_eq!(pre_compact_hits.len(), 1);
    assert!(pre_compact_hits[0].compacted);

    // 5. Opting into full FTS indexing rebuilds messages_fts so global search matches tool outputs.
    let updated = store.set_fts_include_tools(true).await.unwrap();
    assert!(updated.fts_include_tools);
    let global_after_opt_in = store
        .search_session_history(&HistorySearchQuery {
            session_id: sid.clone(),
            query: "DIAGNOSTIC_TOKEN_XYZ_999".into(),
            scope: HistorySearchScope::All,
            before_compaction_only: false,
            roles: vec![],
            limit: 10,
        })
        .await
        .unwrap();
    assert_eq!(global_after_opt_in.len(), 1);
    assert_eq!(global_after_opt_in[0].seq, 2);

    // Toggling back off removes tool outputs from global FTS again.
    let reverted = store.set_fts_include_tools(false).await.unwrap();
    assert!(!reverted.fts_include_tools);
    let global_after_revert = store
        .search_session_history(&HistorySearchQuery {
            session_id: sid.clone(),
            query: "DIAGNOSTIC_TOKEN_XYZ_999".into(),
            scope: HistorySearchScope::All,
            before_compaction_only: false,
            roles: vec![],
            limit: 10,
        })
        .await
        .unwrap();
    assert!(global_after_revert.is_empty());
}

#[tokio::test]
async fn startup_backfill_compresses_legacy_tool_rows_rebuilds_fts_and_preserves_trigger() {
    let dir = std::env::temp_dir().join(format!(
        "oort-storage-opt-{}",
        uuid::Uuid::now_v7().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("oort.db");
    let url = format!("sqlite://{}", db_path.display());

    // Step 1: create DB and insert legacy-style uncompressed tool rows + bloated FTS entries.
    let sid = {
        let store = SqliteSessionStore::connect(&url).await.unwrap();
        let state = AgentState::without_tools("sys", vec![Message::user("start")]);
        let sid = store
            .create_session(new_session("Legacy DB"), &state)
            .await
            .unwrap();

        // Insert 20 large uncompressed `role = 'tool'` rows directly (simulating pre-0050 rows).
        let big_payload = format!(
            "LEGACY_MARKER_ABC {}",
            "compressible json log entry with repetitive fields 0123456789\n".repeat(200)
        );
        let raw_json = serde_json::to_string(&vec![ContentPart::ToolResult(ToolResult::ok(
            "call_legacy",
            Some("shell"),
            big_payload.clone(),
        ))])
        .unwrap();
        for seq in 1..=20i64 {
            sqlx::query(
                "INSERT INTO messages (session_id, seq, role, content_json, content_encoding, content_blob, created_at) \
                 VALUES (?, ?, 'tool', ?, 0, NULL, ?)",
            )
            .bind(&sid)
            .bind(seq)
            .bind(&raw_json)
            .bind(1_700_000_000_000 + seq)
            .execute(store.pool())
            .await
            .unwrap();
            sqlx::query("INSERT INTO messages_fts (session_id, seq, text) VALUES (?, ?, ?)")
                .bind(&sid)
                .bind(seq)
                .bind(&raw_json)
                .execute(store.pool())
                .await
                .unwrap();
        }
        // Reset maintenance flags to simulate upgrading an existing database.
        sqlx::query(
            "UPDATE storage_settings SET fts_rebuilt_v1 = 0, tools_compressed_v1 = 0 WHERE id = 1",
        )
        .execute(store.pool())
        .await
        .unwrap();
        // Checkpoint WAL so the main file size reflects the bloated state.
        sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
            .execute(store.pool())
            .await
            .unwrap();
        sid
    };

    let size_before = std::fs::metadata(&db_path).unwrap().len();

    // Step 2: reopen — startup maintenance rebuilds FTS, compresses legacy tool rows, and VACUUMs.
    let store = SqliteSessionStore::connect(&url).await.unwrap();
    sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
        .execute(store.pool())
        .await
        .unwrap();
    let size_after = std::fs::metadata(&db_path).unwrap().len();

    assert!(
        size_after < size_before,
        "expected VACUUM after scoped FTS + Zstd backfill to shrink DB ({size_before} -> {size_after})"
    );

    // All 20 legacy tool rows are now Zstd-compressed and readable.
    let zstd_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM messages WHERE session_id = ? AND role = 'tool' AND content_encoding = ?",
    )
    .bind(&sid)
    .bind(ContentEncoding::Zstd.as_i64())
    .fetch_one(store.read_pool())
    .await
    .unwrap();
    assert_eq!(zstd_count, 20);

    let loaded = store.load_state(&sid).await.unwrap();
    assert_eq!(loaded.state.messages().len(), 21);

    // `messages_fts` no longer contains the 20 tool rows.
    let fts_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM messages_fts WHERE session_id = ?")
            .bind(&sid)
            .fetch_one(store.read_pool())
            .await
            .unwrap();
    assert_eq!(fts_count, 1);

    // `messages_no_update` trigger is intact after backfill!
    let update_err = sqlx::query("UPDATE messages SET content_json = '[]' WHERE session_id = ?")
        .bind(&sid)
        .execute(store.pool())
        .await
        .unwrap_err();
    assert!(
        update_err.to_string().contains("append-only"),
        "expected messages_no_update trigger to abort update, got: {update_err}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
