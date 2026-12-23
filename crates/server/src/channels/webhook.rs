//! `/api/channels/{id}/webhook` (#282): HTTP requests of a platform, handed to the channel's
//! process as they came. Oort checks only that the channel takes them; verifying who sent one
//! (a signature, a token) is the plugin's part.

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, RawQuery, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use base64::Engine;
use serde_json::{Map, Value, json};
use tokio::sync::Semaphore;

use super::adapter::{ChannelError, LOOPBACK, WEB};
use crate::api::ApiError;
use crate::manager::SessionManager;

/// Most a request may carry: base64 and the JSON around it fit one line of the protocol.
const MAX_BODY: usize = 2 * 1024 * 1024;
/// Platforms give up after about ten seconds themselves.
pub(super) const TIMEOUT: Duration = Duration::from_secs(10);
/// Requests waiting for a plugin at the same time, over all channels.
const MAX_WAITING: usize = 32;

const BASE64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

pub struct Limit(Semaphore);

impl Default for Limit {
    fn default() -> Self {
        Self(Semaphore::new(MAX_WAITING))
    }
}

pub(super) fn routes() -> Router<Arc<SessionManager>> {
    let handler = || get(root).post(root).layer(DefaultBodyLimit::max(MAX_BODY));
    let below = || get(rest).post(rest).layer(DefaultBodyLimit::max(MAX_BODY));
    Router::new()
        .route("/channels/{id}/webhook", handler())
        .route("/channels/{id}/webhook/{*rest}", below())
}

/// Where a platform sends its requests for a channel.
pub(super) fn url(m: &SessionManager, channel: &str) -> String {
    let base = m.registry().public_base_url();
    format!("{base}/api/channels/{channel}/webhook")
}

async fn root(
    State(m): State<Arc<SessionManager>>,
    Path(id): Path<String>,
    method: Method,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    forward(&m, &id, "/", method, query, headers, body).await
}

async fn rest(
    State(m): State<Arc<SessionManager>>,
    Path((id, rest)): Path<(String, String)>,
    method: Method,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let path = format!("/{rest}");
    forward(&m, &id, &path, method, query, headers, body).await
}

/// The request as the plugin gets it. A name given twice keeps its last value (`raw_query` has
/// them all); cookies are Oort's own business.
fn request(
    path: &str,
    method: &Method,
    query: Option<&str>,
    headers: &HeaderMap,
    body: &[u8],
) -> Value {
    let raw = query.unwrap_or_default();
    let query: Map<String, Value> = url_pairs(raw).collect();
    let mut all = Map::new();
    for (k, v) in headers {
        if *k == header::COOKIE {
            continue;
        }
        let v = String::from_utf8_lossy(v.as_bytes());
        let text = match all.get(k.as_str()).and_then(Value::as_str) {
            Some(before) => format!("{before}, {v}"),
            None => v.into_owned(),
        };
        all.insert(k.as_str().into(), Value::String(text));
    }
    let mut out = json!({
        "method": method.as_str(),
        "path": path,
        "query": query,
        "raw_query": raw,
        "headers": all,
    });
    match std::str::from_utf8(body) {
        Ok(text) => out["body"] = text.into(),
        Err(_) => out["body_b64"] = BASE64.encode(body).into(),
    }
    out
}

fn url_pairs(raw: &str) -> impl Iterator<Item = (String, Value)> {
    reqwest::Url::parse(&format!("http://x/?{raw}"))
        .map(|u| {
            u.query_pairs()
                .map(|(k, v)| (k.into_owned(), Value::String(v.into_owned())))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
        .into_iter()
}

/// Headers the connection, or Oort, decides about.
fn reserved(name: &HeaderName) -> bool {
    matches!(
        name.as_str(),
        "connection"
            | "content-length"
            | "content-security-policy"
            | "keep-alive"
            | "proxy-authenticate"
            | "set-cookie"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
            | "x-content-type-options"
    )
}

/// The plugin's answer as an HTTP response. It comes from Oort's own origin, so a browser must
/// not run anything in it.
fn response(answer: &Value) -> Result<Response, String> {
    let status = answer
        .get("status")
        .map_or(Some(200), Value::as_u64)
        .and_then(|s| u16::try_from(s).ok())
        .filter(|s| (200..600).contains(s))
        .and_then(|s| StatusCode::from_u16(s).ok())
        .ok_or("the plugin's `status` is not an HTTP status")?;
    let mut headers = HeaderMap::new();
    let given = answer.get("headers").and_then(Value::as_object);
    for (k, v) in given.into_iter().flatten() {
        let (Ok(k), Some(Ok(v))) = (
            HeaderName::try_from(k.as_str()),
            v.as_str().map(HeaderValue::from_str),
        ) else {
            return Err(format!("the plugin's header `{k}` is not valid"));
        };
        if !reserved(&k) {
            headers.insert(k, v);
        }
    }
    let body = match (answer.get("body"), answer.get("body_b64")) {
        (_, Some(b)) => b
            .as_str()
            .and_then(|b| BASE64.decode(b).ok())
            .ok_or("the plugin's `body_b64` is not base64")?,
        (Some(Value::String(s)), None) => s.clone().into_bytes(),
        (None | Some(Value::Null), None) => vec![],
        (Some(json), None) => {
            headers
                .entry(header::CONTENT_TYPE)
                .or_insert(HeaderValue::from_static("application/json"));
            json.to_string().into_bytes()
        }
    };
    headers
        .entry(header::CONTENT_TYPE)
        .or_insert(HeaderValue::from_static("text/plain; charset=utf-8"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; sandbox"),
    );
    Ok((status, headers, body).into_response())
}

fn plain(status: StatusCode, why: &str) -> Response {
    (status, axum::Json(json!({ "error": why }))).into_response()
}

async fn forward(
    m: &SessionManager,
    id: &str,
    path: &str,
    method: Method,
    query: Option<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let hub = &m.registry().channels;
    // One answer for a channel that is not there, is off or takes none.
    let none = || ApiError::NotFound("webhook".into());
    let ch = hub.store.get_channel(id).await?.ok_or_else(none)?;
    let takes = ch.kind != WEB
        && ch.kind != LOOPBACK
        && super::adapter::kinds(&m.registry().plugins.installed())
            .iter()
            .any(|k| k.kind == ch.kind && k.capabilities.webhook);
    if !ch.enabled || !takes {
        return Err(none());
    }
    let Ok(_slot) = hub.webhooks.0.try_acquire() else {
        return Ok(plain(StatusCode::SERVICE_UNAVAILABLE, "too many requests"));
    };
    let Ok(adapter) = hub.adapter(&ch) else {
        return Ok(plain(
            StatusCode::SERVICE_UNAVAILABLE,
            "the channel is not running",
        ));
    };
    let req = request(path, &method, query.as_deref(), &headers, &body);
    let answer = match adapter.webhook(&req).await {
        Ok(a) => a,
        Err(e) => {
            tracing::warn!(channel = %ch.name, error = %e, "webhook not handled");
            // The reason may tell a stranger too much: it is in the log.
            return Ok(match e {
                ChannelError::Timeout => {
                    plain(StatusCode::GATEWAY_TIMEOUT, "the channel took too long")
                }
                ChannelError::NotRunning => plain(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "the channel is not running",
                ),
                _ => plain(StatusCode::BAD_GATEWAY, "the channel failed"),
            });
        }
    };
    Ok(response(&answer).unwrap_or_else(|e| {
        tracing::warn!(channel = %ch.name, error = %e, "webhook answer not usable");
        plain(StatusCode::BAD_GATEWAY, "the channel failed")
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_are_handed_over_whole_but_for_cookies() {
        let mut h = HeaderMap::new();
        h.append("x-sig", HeaderValue::from_static("a"));
        h.append("x-sig", HeaderValue::from_static("b"));
        h.insert(header::COOKIE, HeaderValue::from_static("secret"));
        let r = request("/hook", &Method::POST, Some("a=1&b=x%20y&a=2"), &h, b"{}");
        assert_eq!(
            r,
            json!({ "method": "POST", "path": "/hook", "query": {"a": "2", "b": "x y"},
                "raw_query": "a=1&b=x%20y&a=2", "headers": {"x-sig": "a, b"}, "body": "{}" })
        );
        let r = request("/", &Method::GET, None, &HeaderMap::new(), &[0xff]);
        assert_eq!(
            (r["body_b64"].as_str(), r.get("body")),
            (Some("/w=="), None)
        );
    }

    #[test]
    fn answers_cannot_script_the_page_or_set_cookies() {
        let r = response(&json!({ "status": 201, "body": "<script>",
            "headers": {"Content-Type": "text/html", "Set-Cookie": "a=b", "X-Y": "z"} }))
        .unwrap();
        assert_eq!(r.status(), 201);
        let h = r.headers();
        assert_eq!(h["content-security-policy"], "default-src 'none'; sandbox");
        assert_eq!(
            (h.get("set-cookie"), &h["x-y"]),
            (None, &"z".parse().unwrap())
        );
        let r = response(&json!({ "body": {"a": 1} })).unwrap();
        assert_eq!(r.headers()["content-type"], "application/json");
        for bad in [
            json!({"status": 42}),
            json!({"status": "x"}),
            json!({"body_b64": "?"}),
        ] {
            assert!(response(&bad).is_err(), "{bad}");
        }
    }
}
