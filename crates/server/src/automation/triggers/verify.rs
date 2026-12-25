//! Who sent a webhook: a shared secret in a header, or an HMAC of the body.

use axum::http::HeaderMap;
use base64::Engine;
use hmac::{Hmac, KeyInit, Mac};
use oort_storage::automation::Trigger;
use sha2::{Digest, Sha256};

use crate::api::ApiError;

pub const DEFAULT_SIGNATURE_HEADER: &str = "X-Hub-Signature-256";

/// The header and prefix a trigger expects its credentials with.
pub fn header_of(t: &Trigger) -> (String, String) {
    let custom = t.auth_header.clone().filter(|h| !h.trim().is_empty());
    let prefix = t.auth_prefix.clone();
    match t.auth_kind.as_str() {
        "hmac-sha256" => (
            custom.unwrap_or_else(|| DEFAULT_SIGNATURE_HEADER.into()),
            prefix.unwrap_or_else(|| "sha256=".into()),
        ),
        // A header of its own (`X-Gitlab-Token`) holds nothing but the token.
        _ => match custom {
            Some(h) => {
                let scheme = match h.eq_ignore_ascii_case("authorization") {
                    true => "Bearer ",
                    false => "",
                };
                (h, prefix.unwrap_or_else(|| scheme.into()))
            }
            None => (
                "Authorization".into(),
                prefix.unwrap_or_else(|| "Bearer ".into()),
            ),
        },
    }
}

/// Compares digests, so the time taken says nothing about the secret.
fn same(a: &str, b: &str) -> bool {
    let (a, b) = (Sha256::digest(a), Sha256::digest(b));
    a.iter().zip(b.iter()).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) || !s.is_ascii() {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}

/// Every failure reads the same for the sender; the reason goes to the log.
pub fn verify(t: &Trigger, headers: &HeaderMap, body: &[u8]) -> Result<(), ApiError> {
    if t.auth_kind == "plugin" {
        return Ok(());
    }
    let denied = |why: &str| {
        tracing::warn!(trigger = %t.id, why, "webhook refused");
        ApiError::Unauthorized("the request could not be verified".into())
    };
    let secret = t
        .secret_ref
        .as_deref()
        .and_then(|s| oort_agent::secret::resolve(s).ok())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| denied("the trigger's secret is not set"))?;
    let (header, prefix) = header_of(t);
    let given = headers
        .get(&header)
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| denied("the header is missing"))?;
    let given = given
        .strip_prefix(prefix.as_str())
        .ok_or_else(|| denied("the header has another prefix"))?
        .trim();
    let ok = if t.auth_kind == "hmac-sha256" {
        let signature =
            unhex(given).or_else(|| base64::engine::general_purpose::STANDARD.decode(given).ok());
        let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes())
            .map_err(|e| ApiError::Internal(e.to_string()))?;
        mac.update(body);
        signature.is_some_and(|s| mac.verify_slice(&s).is_ok())
    } else {
        same(given, &secret)
    };
    if ok {
        Ok(())
    } else {
        Err(denied("the credentials do not match"))
    }
}
