//! End-to-end tests for LLM session history search and pre-compaction message replay (#95).

mod common;

use std::sync::Arc;

use common::*;
use oort_storage::SqliteSessionStore;
use serde_json::{Value, json};

async fn start_server(tag: &str) -> Server {
    let dir = temp_dir(tag);
    let store = Arc::new(
        SqliteSessionStore::connect("sqlite::memory:")
            .await
            .unwrap(),
    );
    Server::start(store, &dir, vec![]).await
}

fn find_tool_result(detail: &Value, tool_name: &str) -> Option<Value> {
    let raw = detail["raw"].as_array()?;
    let mut call_ids = Vec::new();
    for msg in raw {
        if let Some(parts) = msg["content"].as_array() {
            for p in parts {
                if p["kind"] == "tool_call"
                    && p["name"] == tool_name
                    && let Some(id) = p["id"].as_str()
                {
                    call_ids.push(id.to_string());
                }
            }
        }
    }
    let last_id = call_ids.last()?;
    for msg in raw.iter().rev() {
        if let Some(parts) = msg["content"].as_array() {
            for p in parts {
                if p["kind"] == "tool_result" && p["tool_call_id"].as_str() == Some(last_id) {
                    let content = p["content"].as_str()?;
                    return serde_json::from_str(content).ok();
                }
            }
        }
    }
    None
}

#[tokio::test]
async fn compact_then_search_and_replay_pre_compaction_messages() {
    let s = start_server("history-replay").await;

    let id = s
        .create(json!({
            "provider_id": "mock",
            "title": "Long refactor session",
            "builtin_groups": ["core_ux"],
            "approval_policy": "auto_readonly"
        }))
        .await;

    // Verify both read-only history tools are frozen in the catalog.
    let initial = s.get(&format!("/sessions/{id}")).await;
    let tools: Vec<String> = initial["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str().map(String::from))
        .collect();
    assert!(tools.contains(&"search_session_history".to_string()));
    assert!(tools.contains(&"read_session_messages".to_string()));

    // Populate several turns across English, Chinese, and Japanese.
    let turns = [
        "We hit SQLITE_CONSTRAINT_TRIGGER (1811) on messages_no_update",
        "关于蓝绿发布和数据库回滚策略的讨论记录",
        "新宿の美味しいラーメン屋リスト",
        "Turn 4 filler message for compaction window",
        "Turn 5 filler message for compaction window",
        "Turn 6 latest active turn",
    ];
    for (idx, text) in turns.iter().enumerate() {
        let expected_len = (idx + 1) * 2;
        s.steer(&id, text).await;
        s.wait_for(&id, |d| {
            d["status"] == "idle" && d["raw"].as_array().unwrap().len() >= expected_len
        })
        .await;
    }

    // Trigger compaction and verify checkpoint carries the recall hint.
    s.ok(
        "POST",
        &format!("/sessions/{id}/input"),
        Some(json!({ "type": "compact" })),
    )
    .await;
    let compacted = s
        .wait_for(&id, |d| {
            d["status"] == "idle" && !d["checkpoints"].as_array().unwrap().is_empty()
        })
        .await;
    let cp = &compacted["checkpoints"][0];
    let up_to_seq = cp["up_to_seq"].as_u64().unwrap();
    assert!(up_to_seq >= 4, "expected early turns to be compacted");
    let summary_text = cp["summary"]["content"][0]["text"].as_str().unwrap();
    assert!(
        summary_text.contains("search_session_history")
            && summary_text.contains("read_session_messages"),
        "compaction summary must include recall hint: {summary_text}"
    );

    // 1. Search English pre-compaction detail via tool call.
    let count_before = compacted["raw"].as_array().unwrap().len();
    s.steer(
        &id,
        r#"@search_session_history {"query":"SQLITE_CONSTRAINT_TRIGGER","before_compaction_only":true}"#,
    )
    .await;
    let after_en = s
        .wait_for(&id, |d| {
            d["status"] == "idle" && d["raw"].as_array().unwrap().len() > count_before + 2
        })
        .await;
    let res_en = find_tool_result(&after_en, "search_session_history").unwrap();
    assert!(res_en["total_hits"].as_u64().unwrap() >= 1);
    let first_hit = &res_en["hits"][0];
    assert_eq!(first_hit["seq"].as_u64().unwrap(), 0);
    assert_eq!(first_hit["compacted"], true);
    assert!(
        first_hit["snippet"]
            .as_str()
            .unwrap()
            .contains("SQLITE_CONSTRAINT_TRIGGER")
    );

    // 2. Search Chinese & Japanese pre-compaction turns (including 2-char LIKE fallback).
    let count_before = after_en["raw"].as_array().unwrap().len();
    s.steer(
        &id,
        r#"@search_session_history {"query":"蓝绿发布","before_compaction_only":true}"#,
    )
    .await;
    let after_zh = s
        .wait_for(&id, |d| {
            d["status"] == "idle" && d["raw"].as_array().unwrap().len() > count_before + 2
        })
        .await;
    let res_zh = find_tool_result(&after_zh, "search_session_history").unwrap();
    assert!(res_zh["total_hits"].as_u64().unwrap() >= 1);
    assert_eq!(res_zh["hits"][0]["compacted"], true);

    let count_before = after_zh["raw"].as_array().unwrap().len();
    s.steer(
        &id,
        r#"@search_session_history {"query":"新宿","before_compaction_only":true}"#,
    )
    .await;
    let after_ja = s
        .wait_for(&id, |d| {
            d["status"] == "idle" && d["raw"].as_array().unwrap().len() > count_before + 2
        })
        .await;
    let res_ja = find_tool_result(&after_ja, "search_session_history").unwrap();
    assert!(res_ja["total_hits"].as_u64().unwrap() >= 1);

    // 3. Replay exact pre-compaction range [0, 1].
    let count_before = after_ja["raw"].as_array().unwrap().len();
    s.steer(
        &id,
        r#"@read_session_messages {"from_seq":0,"to_seq":1,"include_tool_outputs":false}"#,
    )
    .await;
    let after_replay = s
        .wait_for(&id, |d| {
            d["status"] == "idle" && d["raw"].as_array().unwrap().len() > count_before + 2
        })
        .await;
    let res_replay = find_tool_result(&after_replay, "read_session_messages").unwrap();
    assert_eq!(res_replay["count"].as_u64().unwrap(), 2);
    assert_eq!(res_replay["messages"][0]["seq"].as_u64().unwrap(), 0);
    assert!(
        res_replay["messages"][0]["blocks"][0]["text"]
            .as_str()
            .unwrap()
            .contains("messages_no_update")
    );

    // 4. Cross-session search (`scope: "all"`).
    let id2 = s
        .create(json!({
            "provider_id": "mock",
            "title": "Second session",
            "builtin_groups": ["core_ux"],
            "approval_policy": "auto_readonly"
        }))
        .await;
    s.steer(
        &id2,
        r#"@search_session_history {"query":"messages_no_update","scope":"all"}"#,
    )
    .await;
    let after_all = s
        .wait_for(&id2, |d| {
            d["status"] == "idle" && d["raw"].as_array().unwrap().len() >= 3
        })
        .await;
    let res_all = find_tool_result(&after_all, "search_session_history").unwrap();
    assert!(
        res_all["hits"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["session_id"].as_str() == Some(id.as_str())),
        "expected cross-session hit from first session: {res_all}"
    );

    s.stop().await;
}
