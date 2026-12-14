//! Streamable HTTP: the standalone GET stream and resuming a broken response stream.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use futures_util::StreamExt;
use oort_mcp::*;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct Seen {
    gets: Vec<Option<String>>,
}

type S = Arc<Mutex<Seen>>;

fn sse(body: String) -> Response {
    Response::builder()
        .header("content-type", "text/event-stream")
        .header("mcp-session-id", "sess-1")
        .body(Body::from(body))
        .unwrap()
}

async fn on_post(State(_s): State<S>, body: String) -> Response {
    let msg: Value = serde_json::from_str(&body).unwrap();
    let id = msg.get("id").cloned();
    match msg["method"].as_str() {
        Some("initialize") => sse(format!(
            "id: i-1\ndata: {}\n\n",
            json!({ "jsonrpc": "2.0", "id": id, "result": {
                "protocolVersion": "2025-11-25",
                "capabilities": { "tools": { "listChanged": true } },
                "serverInfo": { "name": "http-mock" } } })
        )),
        Some("tools/list") => axum::Json(json!({ "jsonrpc": "2.0", "id": id,
            "result": { "tools": [{ "name": "flaky", "inputSchema": { "type": "object" } }] } }))
        .into_response(),
        // Primes the stream with an event id, then drops it before the response.
        Some("tools/call") => sse("id: call-0\ndata:\n\n".into()),
        _ => StatusCode::ACCEPTED.into_response(),
    }
}

async fn on_get(State(s): State<S>, headers: HeaderMap) -> Response {
    let last = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    s.lock().unwrap().gets.push(last.clone());
    match last.as_deref() {
        // Resumption of the `tools/call` stream: the response follows.
        Some("call-0") => sse(format!(
            "id: call-1\ndata: {}\n\n",
            json!({ "jsonrpc": "2.0", "id": 2, "result": {
                "content": [{ "type": "text", "text": "resumed" }] } })
        )),
        // The standalone stream: a notification, then it stays open.
        None => {
            let first = format!(
                "id: g-1\ndata: {}\n\n",
                json!({ "jsonrpc": "2.0", "method": "notifications/tools/list_changed" })
            );
            let stream = futures_util::stream::once(async move { Ok::<_, std::io::Error>(first) })
                .chain(futures_util::stream::pending());
            Response::builder()
                .header("content-type", "text/event-stream")
                .body(Body::from_stream(stream))
                .unwrap()
        }
        Some(_) => StatusCode::METHOD_NOT_ALLOWED.into_response(),
    }
}

#[tokio::test]
async fn get_stream_delivers_notifications_and_broken_streams_resume() {
    let seen: S = Arc::default();
    let app = Router::new()
        .route("/mcp", post(on_post).get(on_get))
        .with_state(seen.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let transport = Arc::new(
        StreamableHttpTransport::new(HttpServerConfig {
            url: format!("http://{addr}/mcp"),
            ..Default::default()
        })
        .unwrap(),
    );
    let client = Arc::new(
        McpClient::connect("http", transport, ClientOptions::default())
            .await
            .unwrap(),
    );
    let mut changes = client.tools_changed();

    // `tools/list_changed` arrives on the standalone GET stream while nothing is in flight.
    tokio::time::timeout(Duration::from_secs(5), changes.changed())
        .await
        .expect("no tools/list_changed over the GET stream")
        .unwrap();

    // The `tools/call` stream breaks after its priming event and is resumed with a GET.
    let r = client
        .call_tool("flaky", json!({}), &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(r.to_text(), "resumed");
    let gets = seen.lock().unwrap().gets.clone();
    assert!(gets.contains(&None), "{gets:?}");
    assert!(gets.contains(&Some("call-0".into())), "{gets:?}");
    client.close().await;
}
