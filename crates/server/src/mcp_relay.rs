//! `oort-server mcp-relay`: a stdio MCP server that relays every message to a Streamable HTTP
//! MCP server (#124).
//!
//! ACP agents must accept stdio MCP servers, but HTTP ones only when they advertise
//! `mcpCapabilities.http`. For local agents that do not, Oort offers its internal bridge and the
//! forwarded Streamable HTTP servers through this relay: the agent starts it like any stdio MCP
//! server, and it talks HTTP to the target.
//!
//! The target is read from the environment, so that tokens never show in the process list:
//! - [`URL_ENV`]: the Streamable HTTP endpoint;
//! - [`HEADERS_ENV`]: optional extra request headers as a JSON object of strings.
//!
//! Each stdin line is one JSON-RPC message, `POST`ed to the endpoint. A JSON answer is written
//! to stdout as one line; an SSE answer (`text/event-stream`) is written one `data:` payload per
//! line; `202 Accepted` writes nothing. `initialize` runs first, alone: its `Mcp-Session-Id`
//! and protocol version are sent on every later request, and the session is closed with a
//! `DELETE` when stdin ends. Other requests run concurrently, so a slow tool call does not hold
//! up the rest.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, RwLock};

use oort_acp::protocol::{EnvVariable, McpServer, McpServerStdio};
use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio::task::JoinSet;

/// The subcommand of `oort-server` that runs the relay.
pub const SUBCOMMAND: &str = "mcp-relay";
pub const URL_ENV: &str = "OORT_MCP_RELAY_URL";
pub const HEADERS_ENV: &str = "OORT_MCP_RELAY_HEADERS";

const SESSION_HEADER: &str = "mcp-session-id";
const VERSION_HEADER: &str = "mcp-protocol-version";

/// The stdio MCP server entry that relays to `url` (with `headers`) through `command`, the
/// `oort-server` binary.
pub fn stdio_server(
    command: &Path,
    name: &str,
    url: &str,
    headers: &BTreeMap<String, String>,
) -> McpServer {
    let mut env = vec![EnvVariable::new(URL_ENV, url)];
    if !headers.is_empty() {
        env.push(EnvVariable::new(
            HEADERS_ENV,
            serde_json::to_string(headers).unwrap_or_default(),
        ));
    }
    McpServer::Stdio(
        McpServerStdio::new(name, command)
            .args(vec![SUBCOMMAND.to_string()])
            .env(env),
    )
}

/// Where the relay sends messages.
#[derive(Debug, Clone)]
pub struct Target {
    pub url: String,
    pub headers: BTreeMap<String, String>,
}

impl Target {
    pub fn from_env() -> Result<Self, String> {
        let url = std::env::var(URL_ENV).map_err(|_| format!("{URL_ENV} is not set"))?;
        let headers = match std::env::var(HEADERS_ENV) {
            Ok(raw) if !raw.trim().is_empty() => serde_json::from_str(&raw)
                .map_err(|e| format!("{HEADERS_ENV}: expected a JSON object of strings: {e}"))?,
            _ => BTreeMap::new(),
        };
        Ok(Self { url, headers })
    }
}

/// Entry point of `oort-server mcp-relay`: a single-threaded runtime on stdin / stdout, with
/// nothing of the server set up.
pub fn main() -> Result<(), Box<dyn std::error::Error>> {
    let target = Target::from_env()?;
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    rt.block_on(run(
        target,
        tokio::io::BufReader::new(tokio::io::stdin()),
        tokio::io::stdout(),
    ))?;
    Ok(())
}

/// What `initialize` established, sent with every later request.
#[derive(Default)]
struct Session {
    id: Option<String>,
    protocol_version: Option<String>,
}

struct Relay {
    client: reqwest::Client,
    url: String,
    headers: HeaderMap,
    session: RwLock<Session>,
    out: mpsc::UnboundedSender<String>,
}

/// Relays the messages read from `input` until it ends, writing the answers to `output`.
pub async fn run(
    target: Target,
    input: impl AsyncBufRead + Unpin,
    mut output: impl AsyncWrite + Unpin + Send + 'static,
) -> std::io::Result<()> {
    let mut headers = HeaderMap::new();
    for (k, v) in &target.headers {
        let (Ok(name), Ok(value)) = (
            HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::from_str(v),
        ) else {
            eprintln!("oort mcp-relay: skipping invalid header `{k}`");
            continue;
        };
        headers.insert(name, value);
    }
    let (out, mut lines) = mpsc::unbounded_channel::<String>();
    let writer = tokio::spawn(async move {
        while let Some(line) = lines.recv().await {
            if output.write_all(line.as_bytes()).await.is_err()
                || output.write_all(b"\n").await.is_err()
                || output.flush().await.is_err()
            {
                break;
            }
        }
    });
    let relay = Arc::new(Relay {
        client: reqwest::Client::new(),
        url: target.url,
        headers,
        session: RwLock::default(),
        out,
    });
    let mut tasks = JoinSet::new();
    let mut input = input.lines();
    while let Some(line) = input.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        let msg: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                relay.emit(error(Value::Null, -32700, format!("parse error: {e}")));
                continue;
            }
        };
        if msg.get("method").and_then(Value::as_str) == Some("initialize") {
            // Everything after `initialize` needs its session id.
            relay.forward(msg).await;
        } else {
            let relay = Arc::clone(&relay);
            tasks.spawn(async move { relay.forward(msg).await });
        }
        // Drop finished tasks as we go.
        while tasks.try_join_next().is_some() {}
    }
    while tasks.join_next().await.is_some() {}
    relay.close().await;
    // Every task has finished, so this is the last sender: the writer drains and ends.
    drop(relay);
    let _ = writer.await;
    Ok(())
}

fn error(id: Value, code: i64, message: String) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

impl Relay {
    fn emit(&self, msg: Value) {
        let _ = self.out.send(msg.to_string());
    }

    fn request(&self, method: reqwest::Method) -> reqwest::RequestBuilder {
        let mut req = self
            .client
            .request(method, &self.url)
            .headers(self.headers.clone());
        let session = self.session.read().unwrap_or_else(|e| e.into_inner());
        if let Some(id) = &session.id {
            req = req.header(SESSION_HEADER, id);
        }
        if let Some(v) = &session.protocol_version {
            req = req.header(VERSION_HEADER, v);
        }
        req
    }

    /// Sends one message and writes what comes back. A failed request is answered with a
    /// JSON-RPC error so that the agent does not wait for it forever.
    async fn forward(&self, msg: Value) {
        let id = msg
            .get("id")
            .cloned()
            .filter(|_| msg.get("method").is_some());
        let is_initialize = msg.get("method").and_then(Value::as_str) == Some("initialize");
        if let Err(message) = self.exchange(&msg, is_initialize).await
            && let Some(id) = id
        {
            self.emit(error(id, -32603, message));
        }
    }

    async fn exchange(&self, msg: &Value, is_initialize: bool) -> Result<(), String> {
        let mut res = self
            .request(reqwest::Method::POST)
            .header(ACCEPT, "application/json, text/event-stream")
            .header(CONTENT_TYPE, "application/json")
            .body(msg.to_string())
            .send()
            .await
            .map_err(|e| format!("MCP relay: {e}"))?;
        let status = res.status();
        if !status.is_success() {
            let body = res.text().await.unwrap_or_default();
            let body: String = body.chars().take(300).collect();
            return Err(format!("MCP relay: HTTP {status}: {body}"));
        }
        if is_initialize
            && let Some(id) = res
                .headers()
                .get(SESSION_HEADER)
                .and_then(|v| v.to_str().ok())
        {
            self.session.write().unwrap_or_else(|e| e.into_inner()).id = Some(id.to_string());
        }
        let is_sse = res
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|ct| ct.starts_with("text/event-stream"));
        if is_sse {
            let mut parser = SseParser::default();
            let mut answered = false;
            while let Some(chunk) = res.chunk().await.map_err(|e| format!("MCP relay: {e}"))? {
                for data in parser.push(&String::from_utf8_lossy(&chunk)) {
                    answered |= self.deliver(&data, is_initialize);
                }
            }
            for data in parser.finish() {
                answered |= self.deliver(&data, is_initialize);
            }
            if !answered && msg.get("id").is_some() && msg.get("method").is_some() {
                return Err("MCP relay: the event stream ended without an answer".into());
            }
            return Ok(());
        }
        let body = res.text().await.map_err(|e| format!("MCP relay: {e}"))?;
        if body.trim().is_empty() {
            return Ok(());
        }
        if !self.deliver(&body, is_initialize) && msg.get("id").is_some() {
            return Err("MCP relay: the server answered with something that is not JSON".into());
        }
        Ok(())
    }

    /// Writes one JSON-RPC payload as a single line. Returns whether it was JSON.
    fn deliver(&self, data: &str, is_initialize: bool) -> bool {
        let Ok(v) = serde_json::from_str::<Value>(data) else {
            eprintln!("oort mcp-relay: dropping a payload that is not JSON");
            return false;
        };
        if is_initialize
            && let Some(version) = v.pointer("/result/protocolVersion").and_then(Value::as_str)
        {
            self.session
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .protocol_version = Some(version.to_string());
        }
        self.emit(v);
        true
    }

    /// Ends the server-side session, if the server gave one.
    async fn close(&self) {
        if self
            .session
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .id
            .is_none()
        {
            return;
        }
        if let Err(e) = self.request(reqwest::Method::DELETE).send().await {
            eprintln!("oort mcp-relay: closing the MCP session failed: {e}");
        }
    }
}

/// The `data:` payloads of a `text/event-stream`, fed in arbitrary chunks.
#[derive(Default)]
pub struct SseParser {
    pending: String,
    data: Vec<String>,
}

impl SseParser {
    /// Feeds a chunk; returns the payloads of the events it completed.
    pub fn push(&mut self, chunk: &str) -> Vec<String> {
        self.pending.push_str(chunk);
        let mut done = vec![];
        while let Some(end) = self.pending.find('\n') {
            let line: String = self.pending.drain(..=end).collect();
            let line = line.trim_end_matches(['\n', '\r']);
            if line.is_empty() {
                if !self.data.is_empty() {
                    done.push(self.data.join("\n"));
                    self.data.clear();
                }
            } else if let Some(rest) = line.strip_prefix("data:") {
                self.data
                    .push(rest.strip_prefix(' ').unwrap_or(rest).to_string());
            }
            // `event:`, `id:`, `retry:` and comments carry nothing to relay.
        }
        done
    }

    /// The last event, when the stream ends without a blank line after it.
    pub fn finish(&mut self) -> Vec<String> {
        let mut done = self.push("\n");
        if !self.data.is_empty() {
            done.push(self.data.join("\n"));
            self.data.clear();
        }
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sse_payloads_survive_any_chunking() {
        let stream = ": keep-alive\r\nevent: message\r\nid: 1\r\ndata: {\"a\":\r\ndata: 1}\r\n\r\ndata: {\"b\":2}\n\ndata: {\"c\":3}";
        for size in [1, 2, 5, 7, stream.len()] {
            let mut p = SseParser::default();
            let mut got = vec![];
            for chunk in stream.as_bytes().chunks(size) {
                got.extend(p.push(std::str::from_utf8(chunk).unwrap()));
            }
            got.extend(p.finish());
            assert_eq!(
                got,
                ["{\"a\":\n1}", "{\"b\":2}", "{\"c\":3}"],
                "chunk size {size}"
            );
        }
    }

    #[test]
    fn the_stdio_entry_keeps_the_target_out_of_the_arguments() {
        let headers = BTreeMap::from([("Authorization".to_string(), "Bearer x".to_string())]);
        let McpServer::Stdio(s) = stdio_server(
            Path::new("/usr/bin/oort-server"),
            "oort",
            "http://127.0.0.1:1/api/acp/mcp/secret",
            &headers,
        ) else {
            panic!("not a stdio server");
        };
        assert_eq!(s.args, [SUBCOMMAND]);
        let env: BTreeMap<_, _> = s
            .env
            .iter()
            .map(|e| (e.name.as_str(), e.value.as_str()))
            .collect();
        assert_eq!(env[URL_ENV], "http://127.0.0.1:1/api/acp/mcp/secret");
        assert_eq!(env[HEADERS_ENV], r#"{"Authorization":"Bearer x"}"#);
    }
}
