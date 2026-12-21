use serde_json::Value;
use thiserror::Error;

/// Unified error type returned by all LLM clients in this crate.
#[derive(Debug, Error)]
pub enum Error {
    /// Transport-level HTTP error from `reqwest`.
    #[error("HTTP error: {0}")]
    Http(#[from] reqwest::Error),

    /// JSON serialization or deserialization error.
    #[error("Serialization error: {0}")]
    Serialization(#[from] serde_json::Error),

    /// URL construction or parsing error.
    #[error("Invalid URL: {0}")]
    InvalidUrl(#[from] url::ParseError),

    /// Error returned by an upstream LLM API (either non-2xx HTTP response or in-stream error event).
    #[error("{}", format_api_error(*.status, message, body.as_deref()))]
    Api {
        status: Option<u16>,
        message: String,
        body: Option<String>,
    },

    /// Error while reading or decoding a streaming response.
    #[error("Stream error: {0}")]
    Stream(String),

    /// Client or request configuration error (e.g. missing model or invalid header).
    #[error("Invalid configuration: {0}")]
    InvalidConfig(String),
}

fn format_api_error(status: Option<u16>, message: &str, body: Option<&str>) -> String {
    let headline = match status {
        Some(code) => format!("API error (HTTP {code}): {message}"),
        None => format!("API error: {message}"),
    };
    let Some(raw) = body.map(str::trim).filter(|s| !s.is_empty()) else {
        return headline;
    };
    // Avoid duplicating plain-text bodies that were already used verbatim as `message`.
    if raw == message.trim() {
        return headline;
    }
    let formatted = serde_json::from_str::<Value>(raw)
        .ok()
        .and_then(|v| serde_json::to_string_pretty(&v).ok())
        .unwrap_or_else(|| raw.to_string());
    format!("{headline}\n\n{}", truncate_chars(&formatted, 2_000))
}

impl Error {
    /// Constructs an `Error::Api` from an HTTP status code and raw response body,
    /// extracting the provider's error message when the body is JSON.
    pub fn from_http_response(status: reqwest::StatusCode, body: String) -> Self {
        let extracted = extract_error_message(&body).unwrap_or_else(|| {
            let trimmed = body.trim();
            if trimmed.is_empty() {
                status
                    .canonical_reason()
                    .unwrap_or("unknown error")
                    .to_string()
            } else {
                truncate_chars(trimmed, 2_000)
            }
        });

        Self::Api {
            status: Some(status.as_u16()),
            message: extracted,
            body: if body.is_empty() { None } else { Some(body) },
        }
    }

    /// Constructs an `Error::Api` without an HTTP status code (e.g. SSE error event).
    pub fn api(message: impl Into<String>) -> Self {
        Self::Api {
            status: None,
            message: message.into(),
            body: None,
        }
    }

    /// Returns the HTTP status code if this is an HTTP API error.
    pub fn status_code(&self) -> Option<u16> {
        match self {
            Self::Api { status, .. } => *status,
            Self::Http(err) => err.status().map(|s| s.as_u16()),
            _ => None,
        }
    }

    /// Returns `true` if this error is typically safe to retry (rate limit, 5xx, or timeout).
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::Api {
                status: Some(code), ..
            } => matches!(code, 408 | 429 | 500..=599),
            Self::Http(err) => err.is_timeout() || err.is_connect(),
            _ => false,
        }
    }
}

/// Attempts to extract a human-readable message from standard OpenAI, Anthropic, or Gemini JSON error payloads.
pub(crate) fn extract_error_message(body: &str) -> Option<String> {
    let value: Value = serde_json::from_str(body).ok()?;
    extract_error_message_from_value(&value)
}

pub(crate) fn extract_error_message_from_value(value: &Value) -> Option<String> {
    // Handles:
    // - OpenAI / Gemini: { "error": { "message": "...", "type": "..." } }
    // - Anthropic: { "type": "error", "error": { "type": "...", "message": "..." } }
    // - OpenAI Responses: { "response": { "error": { "message": "..." } } }
    // - Gemini array error: [ { "error": { "message": "..." } } ]
    if let Some(first) = value.as_array().and_then(|arr| arr.first()) {
        return extract_error_message_from_value(first);
    }

    let err_obj = value
        .pointer("/response/error")
        .or_else(|| value.get("error"));

    if let Some(obj) = err_obj {
        if let Some(msg) = obj.as_str()
            && !msg.trim().is_empty()
        {
            return Some(msg.trim().to_string());
        }
        let msg = obj
            .get("message")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let err_type = obj
            .get("type")
            .or_else(|| obj.get("status"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let base = match (err_type, msg) {
            (Some(t), Some(m)) => Some(format!("{t}: {m}")),
            (None, Some(m)) => Some(m.to_string()),
            (Some(t), None) => Some(t.to_string()),
            (None, None) => None,
        };
        let meta_detail = obj.get("metadata").and_then(extract_metadata_detail);
        return match (base, meta_detail) {
            (Some(b), Some(d)) => Some(format!("{b} ({d})")),
            (Some(b), None) => Some(b),
            (None, Some(d)) => Some(d),
            (None, None) => None,
        };
    }

    value
        .get("message")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
}

/// Extracts upstream provider details from gateway envelopes such as OpenRouter's
/// `error.metadata.{provider_name, raw}`.
fn extract_metadata_detail(meta: &Value) -> Option<String> {
    let provider = meta
        .get("provider_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let raw_detail = meta.get("raw").and_then(|raw| match raw {
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                None
            } else {
                extract_error_message(trimmed).or_else(|| Some(truncate_chars(trimmed, 500)))
            }
        }
        Value::Null => None,
        other => extract_error_message_from_value(other)
            .or_else(|| Some(truncate_chars(&other.to_string(), 500))),
    });
    match (provider, raw_detail) {
        (Some(p), Some(r)) => Some(format!("{p}: {r}")),
        (None, Some(r)) => Some(r),
        (Some(p), None) => Some(p.to_string()),
        (None, None) => None,
    }
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let shortened: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{shortened}…")
    } else {
        shortened
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_openai_error() {
        let body = r#"{"error":{"message":"Invalid API key","type":"invalid_request_error"}}"#;
        let err = Error::from_http_response(reqwest::StatusCode::UNAUTHORIZED, body.to_string());
        assert_eq!(err.status_code(), Some(401));
        assert!(!err.is_retryable());
        assert!(
            err.to_string()
                .contains("invalid_request_error: Invalid API key")
        );
    }

    #[test]
    fn test_extract_gemini_error() {
        let body =
            r#"{"error":{"code":429,"message":"Quota exceeded","status":"RESOURCE_EXHAUSTED"}}"#;
        let err =
            Error::from_http_response(reqwest::StatusCode::TOO_MANY_REQUESTS, body.to_string());
        assert_eq!(err.status_code(), Some(429));
        assert!(err.is_retryable());
        assert!(
            err.to_string()
                .contains("RESOURCE_EXHAUSTED: Quota exceeded")
        );
    }

    #[test]
    fn test_extract_plain_text_and_empty_error() {
        let err = Error::from_http_response(
            reqwest::StatusCode::INTERNAL_SERVER_ERROR,
            "backend crashed".to_string(),
        );
        assert!(err.is_retryable());
        assert!(err.to_string().contains("backend crashed"));

        let empty = Error::from_http_response(reqwest::StatusCode::BAD_GATEWAY, String::new());
        assert!(empty.is_retryable());
        assert!(empty.to_string().contains("Bad Gateway"));
    }

    #[test]
    fn test_extract_openrouter_metadata_and_raw_body() {
        let body = r#"{"error":{"message":"Provider returned error","code":503,"metadata":{"raw":"{\"error\":{\"message\":\"Model overloaded\",\"status\":\"UNAVAILABLE\"}}","provider_name":"Google"}}}"#;
        let err =
            Error::from_http_response(reqwest::StatusCode::SERVICE_UNAVAILABLE, body.to_string());
        let rendered = err.to_string();
        assert!(
            rendered.contains(
                "API error (HTTP 503): Provider returned error (Google: UNAVAILABLE: Model overloaded)"
            ),
            "{rendered}"
        );
        assert!(
            rendered.contains("\"provider_name\": \"Google\""),
            "{rendered}"
        );
    }

    #[test]
    fn test_plain_text_body_is_not_duplicated() {
        let err = Error::from_http_response(
            reqwest::StatusCode::INTERNAL_SERVER_ERROR,
            "backend crashed".to_string(),
        );
        assert_eq!(err.to_string(), "API error (HTTP 500): backend crashed");
    }
}
