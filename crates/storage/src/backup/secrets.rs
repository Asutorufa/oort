//! Literal secrets: redacted on the way out, restored from the existing rows on the way in.

use std::collections::BTreeMap;

use oort_agent::secret::env_name;
use oort_agent::{McpAuth, McpServerRecord, ProviderRecord};

use super::REDACTED;

fn redact(v: &str) -> String {
    if v.is_empty() || env_name(v).is_some() {
        v.to_string()
    } else {
        REDACTED.to_string()
    }
}

fn redact_map(m: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    m.iter().map(|(k, v)| (k.clone(), redact(v))).collect()
}

/// MCP `env` values are mostly plain settings; only keys that look secret are redacted.
fn redact_env(m: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    m.iter()
        .map(|(k, v)| {
            let v = if looks_secret(k) {
                redact(v)
            } else {
                v.clone()
            };
            (k.clone(), v)
        })
        .collect()
}

fn looks_secret(key: &str) -> bool {
    let k = key.to_ascii_lowercase();
    [
        "key",
        "token",
        "secret",
        "password",
        "passwd",
        "auth",
        "credential",
        "cookie",
    ]
    .iter()
    .any(|w| k.contains(w))
}

pub(super) fn redact_provider(mut p: ProviderRecord) -> ProviderRecord {
    p.api_key = p.api_key.as_deref().map(redact);
    p.extra_headers = redact_map(&p.extra_headers);
    p
}

pub(super) fn redact_mcp(mut m: McpServerRecord) -> McpServerRecord {
    m.headers = redact_map(&m.headers);
    m.env = redact_env(&m.env);
    if let McpAuth::Bearer { token } = &m.auth {
        m.auth = McpAuth::Bearer {
            token: redact(token),
        };
    }
    m
}

/// Replaces [`REDACTED`] values with the existing row's value for the same key, or drops them.
fn restore_map(
    incoming: &BTreeMap<String, String>,
    existing: Option<&BTreeMap<String, String>>,
) -> BTreeMap<String, String> {
    incoming
        .iter()
        .filter_map(|(k, v)| {
            if v == REDACTED {
                existing
                    .and_then(|e| e.get(k))
                    .map(|old| (k.clone(), old.clone()))
            } else {
                Some((k.clone(), v.clone()))
            }
        })
        .collect()
}

pub(super) fn restore_provider(
    mut p: ProviderRecord,
    existing: Option<&ProviderRecord>,
) -> ProviderRecord {
    if p.api_key.as_deref() == Some(REDACTED) {
        p.api_key = existing.and_then(|e| e.api_key.clone());
    }
    p.extra_headers = restore_map(&p.extra_headers, existing.map(|e| &e.extra_headers));
    p
}

pub(super) fn restore_mcp(
    mut m: McpServerRecord,
    existing: Option<&McpServerRecord>,
) -> McpServerRecord {
    m.headers = restore_map(&m.headers, existing.map(|e| &e.headers));
    m.env = restore_map(&m.env, existing.map(|e| &e.env));
    if matches!(&m.auth, McpAuth::Bearer { token } if token == REDACTED) {
        m.auth = match existing.map(|e| &e.auth) {
            Some(a @ McpAuth::Bearer { .. }) => a.clone(),
            _ => McpAuth::None,
        };
    }
    m
}
