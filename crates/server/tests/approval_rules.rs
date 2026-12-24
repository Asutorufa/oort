mod common;

use std::sync::Arc;

use oort_storage::SqliteSessionStore;
use oort_storage::analytics::{AnalyticsStore, CallPurpose, LlmUsageRecord};
use oort_storage::pricing::TokenCounts;
use serde_json::{Value, json};

#[tokio::test]
async fn approval_rules_crud_evaluate_and_reviewer_settings() {
    let ws = common::temp_dir("approval-rules");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let srv = common::Server::start(store.clone(), &ws, vec![]).await;
    let client = reqwest::Client::new();

    // 1. Create a global deny rule and a workspace allow rule.
    let deny_resp: Value = client
        .post(format!("{}/approval-rules", srv.base))
        .json(&json!({
            "scope": "global",
            "tool_name": "run_command",
            "match_type": "prefix",
            "pattern": "rm -rf",
            "action": "deny",
            "note": "never rm -rf"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let deny_id = deny_resp["id"].as_str().unwrap().to_string();

    let allow_resp: Value = client
        .post(format!("{}/approval-rules", srv.base))
        .json(&json!({
            "scope": "workspace",
            "workspace_root": ws.to_string_lossy(),
            "tool_name": "run_command",
            "match_type": "prefix",
            "pattern": "cargo test",
            "action": "allow"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let allow_id = allow_resp["id"].as_str().unwrap().to_string();

    // 2. List with workspace filter returns both rules.
    let listed: Vec<Value> = client
        .get(format!("{}/approval-rules", srv.base))
        .query(&[("workspace", ws.to_string_lossy().as_ref())])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(listed.len(), 2);

    // 3. Dry-run evaluate: workspace allow matches, chained deny beats allow, redirection bypasses allow.
    let eval_allow: Value = client
        .post(format!("{}/approval-rules/evaluate", srv.base))
        .json(&json!({
            "tool_name": "run_command",
            "args": { "command": "cargo test --lib" },
            "workspace_root": ws.to_string_lossy()
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(eval_allow["decision"], "allow");
    assert_eq!(eval_allow["matched_rule_id"], allow_id);

    let eval_deny: Value = client
        .post(format!("{}/approval-rules/evaluate", srv.base))
        .json(&json!({
            "tool_name": "run_command",
            "args": { "command": "cargo test && rm -rf /tmp/foo" },
            "workspace_root": ws.to_string_lossy()
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(eval_deny["decision"], "deny");
    assert_eq!(eval_deny["matched_rule_id"], deny_id);

    let eval_redir: Value = client
        .post(format!("{}/approval-rules/evaluate", srv.base))
        .json(&json!({
            "tool_name": "run_command",
            "args": { "command": "cargo test > /tmp/out" },
            "workspace_root": ws.to_string_lossy()
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(eval_redir["decision"], "ask");

    // 4. Patch & delete rule.
    let patched: Value = client
        .patch(format!("{}/approval-rules/{}", srv.base, allow_id))
        .json(&json!({ "note": "updated note" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(patched["note"], "updated note");

    let del_status = client
        .delete(format!("{}/approval-rules/{}", srv.base, allow_id))
        .send()
        .await
        .unwrap()
        .status();
    assert_eq!(del_status, reqwest::StatusCode::NO_CONTENT);

    // 5. Reviewer settings default disabled and can be updated.
    let rev: Value = client
        .get(format!("{}/approval-reviewer", srv.base))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(rev["enabled"], false);
    assert_eq!(rev["kind"], "disabled");

    let saved_rev: Value = client
        .put(format!("{}/approval-reviewer", srv.base))
        .json(&json!({
            "enabled": true,
            "kind": "systemone",
            "endpoint_url": "https://example.invalid/systemone",
            "max_arg_bytes": 4096
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(saved_rev["enabled"], true);
    assert_eq!(saved_rev["kind"], "systemone");

    // 6. Verify usage_ledger accepts `approval_review` and `side_ask` after migration 0021.
    store
        .record_llm_call(&LlmUsageRecord {
            session_id: None,
            is_subagent: false,
            provider_id: None,
            vendor: "openai".into(),
            base_url: None,
            model: "gpt-4o-mini".into(),
            purpose: CallPurpose::ApprovalReview,
            tokens: TokenCounts {
                input: 250,
                output: 18,
                ..Default::default()
            },
            ttft_ms: Some(40),
            duration_ms: Some(120),
            at_ms: 1_700_000_000_000,
            reported_cost_usd: None,
        })
        .await
        .unwrap();
}
