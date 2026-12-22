//! End-to-end tests for non-image file attachments (PDF & UTF-8 text/code) and `@file` mentions.

mod common;

use std::sync::Arc;

use axum::http::StatusCode;
use common::*;
use oort_storage::SqliteSessionStore;
use serde_json::{Value, json};

async fn start_server(tag: &str) -> (Server, std::path::PathBuf) {
    let dir = temp_dir(tag);
    let store = Arc::new(
        SqliteSessionStore::connect("sqlite::memory:")
            .await
            .unwrap(),
    );
    let s = Server::start(store, &dir, vec![]).await;
    (s, dir)
}

async fn upload_file(s: &Server, filename: &str, bytes: Vec<u8>) -> reqwest::Response {
    let part = reqwest::multipart::Part::bytes(bytes).file_name(filename.to_string());
    let form = reqwest::multipart::Form::new().part("files", part);
    reqwest::Client::new()
        .post(format!("{}/attachments", s.base))
        .multipart(form)
        .send()
        .await
        .unwrap()
}

#[tokio::test]
async fn pdf_and_text_attachments_upload_store_as_documents() {
    let (s, _dir) = start_server("file-att").await;

    // 1. Upload a PDF
    let pdf_bytes = b"%PDF-1.4\n1 0 obj\n<<>>\nendobj\n%%EOF\n".to_vec();
    let resp = upload_file(&s, "spec.pdf", pdf_bytes).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let pdf_body: Value = resp.json().await.unwrap();
    let pdf_id = pdf_body["attachments"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(pdf_body["attachments"][0]["mime_type"], "application/pdf");

    // 2. Upload a Rust source file
    let rs_bytes = b"fn main() { println!(\"hello\"); }\n".to_vec();
    let resp = upload_file(&s, "main.rs", rs_bytes).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let rs_body: Value = resp.json().await.unwrap();
    let rs_id = rs_body["attachments"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(rs_body["attachments"][0]["mime_type"], "text/x-rust");

    // 3. Any other file is accepted, typed by its content
    for (name, bytes, mime) in [
        (
            "app.bin",
            vec![0x7f, b'E', b'L', b'F', 0, 1, 2],
            "application/octet-stream",
        ),
        ("a.zip", b"PK\x03\x04\0".to_vec(), "application/zip"),
        ("NOTES", b"plain".to_vec(), "text/plain"),
    ] {
        let resp = upload_file(&s, name, bytes).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let body: Value = resp.json().await.unwrap();
        assert_eq!(body["attachments"][0]["mime_type"], mime);
    }

    // 4. Send both attachments in a session and verify history stores ContentPart::Document
    let sid = s.create(json!({ "provider_id": "mock" })).await;
    let r = s
        .send(
            "POST",
            &format!("/sessions/{sid}/input"),
            Some(json!({
                "type": "steer",
                "text": "Review these files",
                "attachment_ids": [pdf_id, rs_id]
            })),
        )
        .await;
    assert_eq!(r.status(), StatusCode::ACCEPTED);
    let detail = s
        .wait_for(&sid, |d| {
            d["status"] == "idle" && d["raw"].as_array().unwrap().len() >= 2
        })
        .await;
    let parts = detail["raw"][0]["content"].as_array().unwrap();
    assert_eq!(parts[0]["kind"], "document");
    assert_eq!(parts[0]["filename"], "spec.pdf");
    assert_eq!(parts[1]["kind"], "document");
    assert_eq!(parts[1]["filename"], "main.rs");

    s.stop().await;
}

#[tokio::test]
async fn workspace_file_listing_and_explicit_mentions_work_and_block_traversal() {
    let (s, dir) = start_server("mentions").await;
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::create_dir_all(dir.join("target")).unwrap();
    std::fs::write(dir.join("src/lib.rs"), "pub fn answer() -> u32 { 42 }\n").unwrap();
    std::fs::write(dir.join("README.md"), "# Demo\n").unwrap();
    std::fs::write(dir.join("target/ignored.rs"), "// ignored\n").unwrap();

    let sid = s
        .create(json!({
            "provider_id": "mock",
            "builtin_groups": ["workspace"],
            "workspace_root": dir.to_string_lossy()
        }))
        .await;

    // 1. Listing workspace files excludes `target/` and filters by query
    let files = s.get(&format!("/sessions/{sid}/files?q=lib")).await;
    let arr = files.as_array().unwrap();
    assert_eq!(arr.len(), 1);
    assert_eq!(arr[0]["path"], "src/lib.rs");

    // 2. Sending mentioned_files injects `<referenced_file>` into the user message
    let r = s
        .send(
            "POST",
            &format!("/sessions/{sid}/input"),
            Some(json!({
                "type": "steer",
                "text": "Explain answer()",
                "mentioned_files": ["src/lib.rs"]
            })),
        )
        .await;
    assert_eq!(r.status(), StatusCode::ACCEPTED);
    let detail = s
        .wait_for(&sid, |d| {
            d["status"] == "idle" && d["raw"].as_array().unwrap().len() >= 2
        })
        .await;
    let user_text = detail["raw"][0]["content"][0]["text"].as_str().unwrap();
    assert!(user_text.contains("<referenced_file path=\"src/lib.rs\">"));
    assert!(user_text.contains("pub fn answer() -> u32 { 42 }"));
    assert!(user_text.contains("Explain answer()"));

    // 3. Path traversal is rejected with 400
    let bad = s
        .send(
            "POST",
            &format!("/sessions/{sid}/input"),
            Some(json!({
                "type": "steer",
                "text": "escape",
                "mentioned_files": ["../outside.txt"]
            })),
        )
        .await;
    assert_eq!(bad.status(), StatusCode::BAD_REQUEST);

    s.stop().await;
}
