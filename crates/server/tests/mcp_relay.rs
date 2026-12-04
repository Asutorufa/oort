//! `oort-server mcp-relay` (#124) against a stub Streamable HTTP MCP server: custom headers,
//! `Mcp-Session-Id` and protocol version propagation, SSE answers, `202` notifications, an
//! HTTP error turned into a JSON-RPC error, and the closing `DELETE`.

use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

#[derive(Default)]
struct Seen {
    deleted: Vec<String>,
    /// Requests after `initialize` that lacked the session id or protocol version.
    missing: Vec<String>,
}

fn header<'a>(h: &'a HeaderMap, name: &str) -> &'a str {
    h.get(name).and_then(|v| v.to_str().ok()).unwrap_or("")
}

async fn stub(seen: Arc<Mutex<Seen>>, headers: HeaderMap, body: String) -> Response {
    if header(&headers, "authorization") != "Bearer relay-secret" {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let msg: Value = serde_json::from_str(&body).unwrap();
    let method = msg["method"].as_str().unwrap_or_default().to_string();
    if method == "initialize" {
        let body = json!({ "jsonrpc": "2.0", "id": msg["id"], "result": {
            "protocolVersion": "2025-06-18", "capabilities": { "tools": {} },
            "serverInfo": { "name": "stub", "version": "1" } } });
        return ([("mcp-session-id", "sess-1")], axum::Json(body)).into_response();
    }
    if header(&headers, "mcp-session-id") != "sess-1"
        || header(&headers, "mcp-protocol-version") != "2025-06-18"
    {
        seen.lock().unwrap().missing.push(method.clone());
    }
    match method.as_str() {
        "notifications/initialized" => StatusCode::ACCEPTED.into_response(),
        // An SSE answer: a progress notification, then the result, split over two `data:` lines.
        "tools/call" => {
            let id = &msg["id"];
            let sse = format!(
                ": hi\nevent: message\ndata: {}\n\nevent: message\ndata: {{\"jsonrpc\":\"2.0\",\"id\":{id},\ndata: \"result\":{{\"content\":[]}}}}\n\n",
                json!({ "jsonrpc": "2.0", "method": "notifications/progress",
                        "params": { "progressToken": 1, "progress": 0.5 } })
            );
            ([("content-type", "text/event-stream")], sse).into_response()
        }
        "tools/list" => axum::Json(json!({ "jsonrpc": "2.0", "id": msg["id"],
            "result": { "tools": [{ "name": "echo" }] } }))
        .into_response(),
        _ => (StatusCode::INTERNAL_SERVER_ERROR, "boom").into_response(),
    }
}

#[tokio::test]
async fn the_relay_speaks_streamable_http_for_a_stdio_client() {
    let seen = Arc::new(Mutex::new(Seen::default()));
    let (s1, s2) = (seen.clone(), seen.clone());
    let app = Router::new().route(
        "/mcp",
        post(move |h: HeaderMap, b: String| stub(s1.clone(), h, b)).delete(
            move |h: HeaderMap| async move {
                s2.lock()
                    .unwrap()
                    .deleted
                    .push(header(&h, "mcp-session-id").to_string());
                StatusCode::OK
            },
        ),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let mut child = Command::new(env!("CARGO_BIN_EXE_oort-server"))
        .arg("mcp-relay")
        .env("OORT_MCP_RELAY_URL", &url)
        .env(
            "OORT_MCP_RELAY_HEADERS",
            r#"{"Authorization":"Bearer relay-secret"}"#,
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut next = async || -> Value {
        let line = tokio::time::timeout(Duration::from_secs(10), out.next_line())
            .await
            .expect("relay answered")
            .unwrap()
            .expect("relay still running");
        serde_json::from_str(&line).unwrap()
    };
    let mut raw = async |line: &str| {
        stdin
            .write_all(format!("{line}\n").as_bytes())
            .await
            .unwrap();
    };

    raw(&json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }).to_string())
        .await;
    assert_eq!(next().await["result"]["serverInfo"]["name"], "stub");
    raw(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }).to_string()).await;
    raw(&json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }).to_string()).await;
    assert_eq!(next().await["result"]["tools"][0]["name"], "echo");
    raw(&json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call",
                 "params": { "name": "echo", "arguments": {} } })
    .to_string())
    .await;
    assert_eq!(next().await["method"], "notifications/progress");
    let result = next().await;
    assert_eq!(result["id"], 3, "{result}");
    assert!(result["result"]["content"].is_array(), "{result}");
    raw(&json!({ "jsonrpc": "2.0", "id": 4, "method": "resources/list" }).to_string()).await;
    let failed = next().await;
    assert_eq!(failed["id"], 4);
    assert_eq!(failed["error"]["code"], -32603);
    assert!(
        failed["error"]["message"].as_str().unwrap().contains("500"),
        "{failed}"
    );
    raw("{oops").await;
    assert_eq!(next().await["error"]["code"], -32700);

    drop(raw);
    drop(stdin);
    let status = tokio::time::timeout(Duration::from_secs(10), child.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(status.success());
    let seen = seen.lock().unwrap();
    assert_eq!(seen.deleted, ["sess-1"]);
    assert!(seen.missing.is_empty(), "{:?}", seen.missing);
    server.abort();
}
