//! `present_file` end to end: the tool call, the hardened download and what survives forks.

mod common;

use std::sync::Arc;

use common::*;
use oort_storage::SqliteSessionStore;
use reqwest::header;
use serde_json::{Value, json};

/// The result of the last tool call in the history.
fn last_result(d: &Value) -> Value {
    d["raw"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|m| m["content"].as_array().unwrap())
        .rfind(|p| p["kind"] == "tool_result")
        .unwrap()
        .clone()
}

async fn present(s: &Server, sid: &str, args: Value) -> Value {
    let before = raw_len(&s.get(&format!("/sessions/{sid}")).await);
    s.steer(sid, &format!("@present_file {args}")).await;
    let d = s
        .wait_for(sid, |d| status(d) == "idle" && raw_len(d) >= before + 4)
        .await;
    last_result(&d)
}

#[tokio::test]
async fn a_presented_file_is_snapshotted_served_safely_and_survives_forks() {
    let dir = temp_dir("deliver");
    std::fs::write(dir.join("page.html"), "<script>alert(1)</script>").unwrap();
    std::fs::write(dir.join("doc.pdf"), "%PDF-1.4 0123456789").unwrap();
    std::fs::write(dir.join(".env"), "KEY=secret").unwrap();
    let store = Arc::new(
        SqliteSessionStore::connect("sqlite::memory:")
            .await
            .unwrap(),
    );
    let s = Server::start(store, &dir, vec![]).await;

    // Only sessions with a workspace have the tool.
    let plain = s.create(json!({ "provider_id": "mock" })).await;
    let d = s.get(&format!("/sessions/{plain}")).await;
    assert!(!tool_names(&d).contains(&"present_file".to_string()));

    let sid = s
        .create(json!({
            "provider_id": "mock",
            "builtin_groups": ["workspace"],
            "workspace_root": dir,
        }))
        .await;

    let refused = present(&s, &sid, json!({ "path": ".env" })).await;
    assert_eq!(refused["is_error"], true, "{refused}");

    let html = present(&s, &sid, json!({ "path": "page.html" })).await;
    let html: Value = serde_json::from_str(html["content"].as_str().unwrap()).unwrap();
    let pdf = present(&s, &sid, json!({ "path": "doc.pdf", "caption": "The doc" })).await;
    let pdf: Value = serde_json::from_str(pdf["content"].as_str().unwrap()).unwrap();
    assert_eq!(pdf["mime_type"], "application/pdf");
    assert_eq!(pdf["caption"], "The doc");
    assert_eq!(pdf["source_path"], "doc.pdf");

    // A snapshot: the workspace file may change or go.
    std::fs::remove_file(dir.join("doc.pdf")).unwrap();

    let client = reqwest::Client::new();
    let url = |v: &Value, query: &str| {
        format!(
            "{}/attachments/{}{query}",
            s.base,
            v["attachment_id"].as_str().unwrap()
        )
    };
    let header_of = |r: &reqwest::Response, name: header::HeaderName| {
        r.headers()[name].to_str().unwrap().to_string()
    };

    // HTML is never shown on this origin, even when asked.
    let r = client.get(url(&html, "?inline=1")).send().await.unwrap();
    assert!(header_of(&r, header::CONTENT_DISPOSITION).starts_with("attachment; "));
    assert_eq!(header_of(&r, header::X_CONTENT_TYPE_OPTIONS), "nosniff");
    assert!(header_of(&r, header::CONTENT_SECURITY_POLICY).contains("sandbox"));

    let r = client.get(url(&pdf, "")).send().await.unwrap();
    assert_eq!(
        header_of(&r, header::CONTENT_DISPOSITION),
        "attachment; filename=\"doc.pdf\"; filename*=UTF-8''doc.pdf"
    );
    let r = client.get(url(&pdf, "?inline=1")).send().await.unwrap();
    assert!(header_of(&r, header::CONTENT_DISPOSITION).starts_with("inline; "));
    assert_eq!(r.text().await.unwrap(), "%PDF-1.4 0123456789");

    let ranged = |range: &str| {
        client
            .get(url(&pdf, "?inline=1"))
            .header(header::RANGE, range)
            .send()
    };
    let r = ranged("bytes=0-3").await.unwrap();
    assert_eq!(r.status(), 206);
    assert_eq!(header_of(&r, header::CONTENT_RANGE), "bytes 0-3/19");
    assert_eq!(r.text().await.unwrap(), "%PDF");
    assert_eq!(
        ranged("bytes=-4").await.unwrap().text().await.unwrap(),
        "6789"
    );
    assert_eq!(ranged("bytes=99-").await.unwrap().status(), 416);

    // A delivery cannot be sent back as the user's own upload.
    let r = s
        .send(
            "POST",
            &format!("/sessions/{sid}/input"),
            Some(json!({
                "type": "steer",
                "text": "again",
                "attachment_ids": [pdf["attachment_id"]],
            })),
        )
        .await;
    assert!(r.status().is_client_error(), "{}", r.status());

    // A fork keeps its cards after the original is deleted; the last session takes them along.
    let fork = s
        .ok("POST", &format!("/sessions/{sid}/fork"), Some(json!({})))
        .await["id"]
        .as_str()
        .unwrap()
        .to_string();
    s.ok("DELETE", &format!("/sessions/{sid}"), None).await;
    assert_eq!(
        client.get(url(&pdf, "")).send().await.unwrap().status(),
        200
    );
    s.ok("DELETE", &format!("/sessions/{fork}"), None).await;
    assert_eq!(
        client.get(url(&pdf, "")).send().await.unwrap().status(),
        404
    );

    s.stop().await;
    let _ = std::fs::remove_dir_all(dir);
}
