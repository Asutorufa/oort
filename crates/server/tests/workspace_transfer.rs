//! Streaming workspace workbench download / upload (#247).

mod common;

use std::sync::Arc;

use common::{Server, temp_dir};
use oort_storage::SqliteSessionStore;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

async fn session(s: &Server, ws: &std::path::Path) -> String {
    s.create(json!({
        "provider_id": "mock",
        "builtin_groups": ["workspace"],
        "workspace_root": ws.to_string_lossy()
    }))
    .await
}

fn hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[tokio::test]
async fn large_files_round_trip_without_truncation() {
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let ws = temp_dir("wb-transfer");
    let s = Server::start(store, &ws, vec![]).await;
    let id = session(&s, &ws).await;
    let http = reqwest::Client::new();

    // Larger than the former 10 MiB upload cap and the 4 MiB read cap.
    let data: Vec<u8> = (0..12 * 1024 * 1024u32).map(|i| (i % 251) as u8).collect();
    let res = http
        .post(format!("{}/sessions/{id}/workspace/upload", s.base))
        .query(&[("path", "bin/big.dat")])
        .header("content-type", "application/octet-stream")
        .body(data.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let body: Value = res.json().await.unwrap();
    assert_eq!(body["size_bytes"], data.len());
    assert_eq!(body["etag"], hex(&data));
    assert_eq!(std::fs::read(ws.join("bin/big.dat")).unwrap(), data);

    let res = http
        .get(format!("{}/sessions/{id}/workspace/download", s.base))
        .query(&[("path", "bin/big.dat")])
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(
        res.headers()["content-length"].to_str().unwrap(),
        data.len().to_string()
    );
    assert!(
        res.headers()["content-disposition"]
            .to_str()
            .unwrap()
            .contains("filename=\"big.dat\"")
    );
    let got = res.bytes().await.unwrap();
    assert_eq!(got.len(), data.len());
    assert_eq!(hex(&got), hex(&data));

    // Containment is still enforced.
    let res = http
        .post(format!("{}/sessions/{id}/workspace/upload", s.base))
        .query(&[("path", "../escape.txt")])
        .body("x")
        .send()
        .await
        .unwrap();
    assert!(res.status().is_client_error(), "{}", res.status());
    assert!(!ws.parent().unwrap().join("escape.txt").exists());
    s.stop().await;
}

#[tokio::test]
async fn uploads_over_the_configured_limit_are_rejected() {
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let ws = temp_dir("wb-transfer-limit");
    let s = Server::start_with(store, &ws, vec![], |r| {
        r.with_workspace_upload_max_bytes(1024)
    })
    .await;
    let id = session(&s, &ws).await;
    let res = reqwest::Client::new()
        .post(format!("{}/sessions/{id}/workspace/upload", s.base))
        .query(&[("path", "big.txt")])
        .body(vec![b'a'; 2048])
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 400);
    let body: Value = res.json().await.unwrap();
    assert!(
        body["error"]
            .as_str()
            .unwrap()
            .contains("--workspace-upload-max-bytes"),
        "{body}"
    );
    assert!(!ws.join("big.txt").exists());
    s.stop().await;
}
