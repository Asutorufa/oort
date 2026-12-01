//! Windowed session detail and paged history.

mod common;

use std::sync::Arc;

use common::*;
use oort_storage::SqliteSessionStore;
use serde_json::{Value, json};

fn seqs(messages: &Value) -> Vec<u64> {
    messages
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["seq"].as_u64().unwrap())
        .collect()
}

#[tokio::test]
async fn tail_and_older_pages_cover_the_history_exactly() {
    let dir = temp_dir("paging");
    let store = Arc::new(
        SqliteSessionStore::connect("sqlite::memory:")
            .await
            .unwrap(),
    );
    let s = Server::start(store, &dir, vec![]).await;
    let id = s.create(json!({ "provider_id": "mock" })).await;
    for turn in 1..=4 {
        s.steer(&id, &format!("message {turn}")).await;
        s.wait_for(&id, |d| status(d) == "idle" && raw_len(d) >= turn * 2)
            .await;
    }

    // Without `tail` the snapshot is complete, as before.
    let full = s.get(&format!("/sessions/{id}")).await;
    let total = raw_len(&full) as u64;
    assert_eq!(full["history"]["oldest_seq"], 0);
    assert_eq!(full["history"]["has_more"], false);
    assert!(
        !full["active_view"]["messages"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    let tail = s.get(&format!("/sessions/{id}?tail=3")).await;
    let oldest = tail["history"]["oldest_seq"].as_u64().unwrap();
    assert!(oldest > 0 && total - oldest >= 3);
    assert_eq!(tail["history"]["total_count"], total);
    assert_eq!(tail["history"]["has_more"], true);
    assert_eq!(seqs(&tail["raw"]), (oldest..total).collect::<Vec<_>>());
    assert!(
        tail["active_view"]["messages"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    // Usage is windowed with the messages; the session totals are not.
    let calls = |v: &Value| -> Vec<Value> { v.as_array().unwrap().clone() };
    let all_calls = calls(&full["usage"]["per_turn"]);
    assert_eq!(all_calls.len(), 4);
    let in_window = |from: u64, to: u64| -> Vec<Value> {
        all_calls
            .iter()
            .filter(|c| (from..to).contains(&c["seq"].as_u64().unwrap()))
            .cloned()
            .collect()
    };
    let tail_calls = calls(&tail["usage"]["per_turn"]);
    assert!(tail_calls.len() < all_calls.len());
    // Same entries, so `turn` still numbers the call within the whole session.
    assert_eq!(tail_calls, in_window(oldest, total));
    assert_eq!(tail["usage"]["total"], full["usage"]["total"]);
    assert_eq!(
        tail["usage"]["cache_hit_rate"],
        full["usage"]["cache_hit_rate"]
    );
    assert_eq!(full["usage"]["total"]["calls"], 4);
    for field in ["prompt_tokens", "output_tokens", "cache_read_tokens"] {
        let sum: u64 = all_calls.iter().map(|c| c[field].as_u64().unwrap()).sum();
        assert_eq!(tail["usage"]["total"][field], sum, "{field}");
    }

    // `since` widens the window so a client never has a gap.
    let wide = s.get(&format!("/sessions/{id}?tail=1&since=2")).await;
    assert!(wide["history"]["oldest_seq"].as_u64().unwrap() <= 2);

    // Walking back from the tail yields every message once.
    let mut collected = seqs(&tail["raw"]);
    let mut before = oldest;
    while before > 0 {
        let page = s
            .get(&format!(
                "/sessions/{id}/messages?before_seq={before}&limit=3"
            ))
            .await;
        assert_eq!(page["total_count"], total);
        let next = page["oldest_seq"].as_u64().unwrap();
        assert!(next < before);
        assert_eq!(page["has_more"], next > 0);
        assert_eq!(calls(&page["per_turn"]), in_window(next, before));
        collected.splice(0..0, seqs(&page["messages"]));
        before = next;
    }
    assert_eq!(collected, (0..total).collect::<Vec<_>>());

    s.stop().await;
}
