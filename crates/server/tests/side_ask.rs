//! Side asks end to end, against an in-process OpenAI-compatible provider.

mod common;

use std::sync::{Arc, Mutex};

use axum::extract::{Json, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use common::*;
use oort_storage::SqliteSessionStore;
use serde_json::{Value, json};

#[derive(Clone, Default)]
struct Fake {
    requests: Arc<Mutex<Vec<Value>>>,
}

fn is_side_ask(body: &Value) -> bool {
    body["messages"][0]["content"]
        .as_str()
        .is_some_and(|s| s.starts_with("You give quick side explanations"))
}

async fn completions(
    State(fake): State<Fake>,
    Json(body): Json<Value>,
) -> axum::response::Response {
    fake.requests.lock().unwrap().push(body.clone());
    if body.to_string().contains("boom") {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let chunk =
        json!({ "choices": [{ "delta": { "content": "An answer." }, "finish_reason": "stop" }] });
    (
        [("content-type", "text/event-stream")],
        format!("data: {chunk}\n\ndata: [DONE]\n\n"),
    )
        .into_response()
}

/// A server with a fake provider and one finished conversation.
async fn setup(tag: &str) -> (Server, Fake, String) {
    let fake = Fake::default();
    let app = axum::Router::new()
        .route("/chat/completions", axum::routing::post(completions))
        .with_state(fake.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let server = Server::start(store, &temp_dir(tag), vec![]).await;
    let provider = server
        .ok(
            "POST",
            "/providers",
            Some(
                json!({ "name": "fake", "kind": "openai_compatible", "vendor": "custom",
                         "base_url": url, "default_model": "m" }),
            ),
        )
        .await["id"]
        .clone();
    let id = server
        .create(json!({ "provider_id": provider, "message": "question", "title": "t" }))
        .await;
    server
        .wait_for(&id, |d| raw_len(d) >= 2 && d["status"] == "idle")
        .await;
    (server, fake, id)
}

async fn ask(server: &Server, id: &str, body: Value) -> String {
    let r = server
        .send("POST", &format!("/sessions/{id}/side-ask"), Some(body))
        .await;
    assert_eq!(r.status(), 200);
    r.text().await.unwrap()
}

#[tokio::test]
async fn answers_without_touching_the_conversation() {
    let (server, fake, id) = setup("side-ask").await;
    let before = server.get(&format!("/sessions/{id}")).await;

    let body = ask(
        &server,
        &id,
        json!({ "selection": "prefix cache", "message_excerpt": "About the prefix cache." }),
    )
    .await;
    assert!(
        body.contains(r#"{"type":"delta","text":"An answer."}"#),
        "{body}"
    );
    assert!(body.contains(r#"{"type":"done"}"#), "{body}");

    let requests = fake.requests.lock().unwrap().clone();
    let side: Vec<&Value> = requests.iter().filter(|r| is_side_ask(r)).collect();
    assert_eq!(side.len(), 1);
    assert!(side[0].get("tools").is_none(), "{}", side[0]);
    assert!(side[0].get("reasoning_effort").is_none());
    // Only the system prompt and the question: none of the history.
    assert_eq!(side[0]["messages"].as_array().unwrap().len(), 2);
    let input = side[0]["messages"][1]["content"].as_str().unwrap();
    assert!(
        input.contains("<selection>\nprefix cache\n</selection>"),
        "{input}"
    );
    assert!(input.contains("About the prefix cache.") && !input.contains("<question>"));

    let after = server.get(&format!("/sessions/{id}")).await;
    assert_eq!(after["raw"], before["raw"]);
    server.stop().await;
}

#[tokio::test]
async fn reports_failures() {
    let (server, _, id) = setup("side-ask-errors").await;
    let body = ask(&server, &id, json!({ "selection": "boom" })).await;
    assert!(body.contains(r#""type":"error""#), "{body}");
    assert!(!body.contains(r#""type":"done""#), "{body}");

    for (path, selection, status) in [
        (format!("/sessions/{id}/side-ask"), "  ", 400),
        ("/sessions/missing/side-ask".to_string(), "x", 404),
    ] {
        let r = server
            .send("POST", &path, Some(json!({ "selection": selection })))
            .await;
        assert_eq!(r.status(), status, "{path}");
    }
    server.stop().await;
}
