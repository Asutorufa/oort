//! Response compression: the UI and JSON are compressed, event streams are not.

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::*;
use futures_util::StreamExt;
use oort_server::{Registry, SessionManager, router};
use oort_storage::SqliteSessionStore;
use reqwest::header::{ACCEPT_ENCODING, CONTENT_ENCODING, VARY};
use serde_json::json;

async fn memory_store() -> Arc<SqliteSessionStore> {
    Arc::new(
        SqliteSessionStore::connect("sqlite::memory:")
            .await
            .unwrap(),
    )
}

async fn get(url: String, accept: &str) -> reqwest::Response {
    reqwest::Client::new()
        .get(url)
        .header(ACCEPT_ENCODING, accept)
        .send()
        .await
        .unwrap()
}

fn encoding(r: &reqwest::Response) -> Option<&str> {
    r.headers()
        .get(CONTENT_ENCODING)
        .map(|v| v.to_str().unwrap())
}

#[tokio::test]
async fn static_assets_are_compressed_except_fonts() {
    let dist = temp_dir("compress-dist");
    let script = "const answer = 42;\n".repeat(500);
    std::fs::write(dist.join("index.html"), "<!doctype html>").unwrap();
    std::fs::write(dist.join("app.js"), &script).unwrap();
    std::fs::write(dist.join("font.woff2"), &script).unwrap();

    let store = memory_store().await;
    let builtin = Arc::new(oort_server::tools::builtin_executor(&dist));
    let registry = Arc::new(Registry::new(store.clone(), builtin));
    let app = router(SessionManager::new(store, registry), Some(&dist));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    for accept in ["br", "gzip"] {
        let r = get(format!("{origin}/app.js"), accept).await;
        assert_eq!(encoding(&r), Some(accept));
        assert_eq!(r.headers()[VARY], "accept-encoding");
        assert!(r.bytes().await.unwrap().len() < script.len() / 4);
    }
    let plain = get(format!("{origin}/app.js"), "identity").await;
    assert_eq!(encoding(&plain), None);
    assert_eq!(plain.text().await.unwrap(), script);
    let font = get(format!("{origin}/font.woff2"), "br, gzip").await;
    assert_eq!(encoding(&font), None);

    server.abort();
}

#[tokio::test]
async fn json_is_compressed_but_event_streams_are_not() {
    let dir = temp_dir("compress-api");
    let s = Server::start(memory_store().await, &dir, vec![]).await;
    let id = s.create(json!({ "provider_id": "mock" })).await;

    let detail = get(format!("{}/sessions/{id}", s.base), "gzip").await;
    assert_eq!(encoding(&detail), Some("gzip"));

    let events = get(format!("{}/sessions/{id}/events", s.base), "br, gzip").await;
    assert_eq!(encoding(&events), None);
    // The first event arrives while the stream stays open: nothing is held back.
    let mut body = events.bytes_stream();
    let first = tokio::time::timeout(Duration::from_secs(5), body.next())
        .await
        .expect("an event")
        .unwrap()
        .unwrap();
    assert!(String::from_utf8_lossy(&first).contains("hello"));
    drop(body);

    s.stop().await;
}
