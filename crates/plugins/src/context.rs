//! `[[context_providers]]` (#252): plugin commands behind `@prefix:` mentions in the Composer.
//!
//! A provider answers two read-only methods, as one JSON object in and one out (`oneshot`), or
//! one NDJSON line each way matched by `id` (`persistent`):
//!
//! - `suggest` `{ query, project_id, session_id, limit }` → `{ "items": [{ id, title, subtitle?,
//!   icon?, badge?, token_estimate? }] }`
//! - `resolve` `{ id, project_id, session_id, max_bytes }` → `{ title, uri?, mime_type?,
//!   content, fetched_at?, metadata? }`
//!
//! Either may answer `{ "error": "..." }` instead.

use std::collections::BTreeSet;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::bundle::Plugin;
use crate::hooks::HookRunner;
use crate::manifest::HookMode;
use crate::process::RunError;
use crate::valid_id;

/// Mention prefixes Oort resolves itself.
pub const RESERVED_CONTEXT_PREFIXES: [&str; 5] = ["doc", "mcp", "session", "file", "ctx"];

/// `suggest` runs while the user types: it must never stall the Composer for long.
const MAX_SUGGEST_TIMEOUT_MS: u64 = 5_000;
const MAX_RESOLVE_TIMEOUT_MS: u64 = 120_000;
/// Most suggestions kept from one answer.
const MAX_SUGGESTIONS: usize = 50;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContextProviderDecl {
    /// Identifier within this plugin (`[a-z0-9-]`).
    pub id: String,
    /// What follows `@` in the Composer (`gh` → `@gh:pr/248`).
    pub prefix: String,
    /// Shown in the picker; the prefix when empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default)]
    pub description: String,
    /// An emoji or short text shown next to the provider's items.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub command: String,
    #[serde(default)]
    pub mode: HookMode,
    /// How long a resolved snapshot is reused (0: fetched for every message).
    #[serde(default)]
    pub cache_ttl_secs: u64,
    /// Budget for one resolved snapshot, in tokens (~4 bytes each).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens_hint: Option<u64>,
    #[serde(default = "default_suggest_timeout")]
    pub suggest_timeout_ms: u64,
    #[serde(default = "default_resolve_timeout")]
    pub resolve_timeout_ms: u64,
}

fn default_suggest_timeout() -> u64 {
    1_500
}

fn default_resolve_timeout() -> u64 {
    10_000
}

impl ContextProviderDecl {
    pub fn display_name(&self) -> &str {
        self.label
            .as_deref()
            .filter(|l| !l.trim().is_empty())
            .unwrap_or(&self.prefix)
    }
}

/// Valid prefixes: `[a-z0-9_-]{1,32}`, starting with a letter or digit.
pub fn valid_prefix(prefix: &str) -> bool {
    (1..=32).contains(&prefix.len())
        && prefix
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
        && prefix
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
}

pub(crate) fn validate(decls: &[ContextProviderDecl]) -> Result<(), String> {
    let (mut ids, mut prefixes) = (BTreeSet::new(), BTreeSet::new());
    for p in decls {
        if !valid_id(&p.id) {
            return Err(format!("invalid context provider id `{}`", p.id));
        }
        if !ids.insert(&p.id) {
            return Err(format!("context provider `{}` is declared twice", p.id));
        }
        if !valid_prefix(&p.prefix) {
            return Err(format!(
                "context provider `{}`: prefix `{}` must be 1-32 characters of [a-z0-9_-]",
                p.id, p.prefix
            ));
        }
        if RESERVED_CONTEXT_PREFIXES.contains(&p.prefix.as_str()) {
            return Err(format!(
                "context provider `{}`: prefix `{}` is built into Oort",
                p.id, p.prefix
            ));
        }
        if !prefixes.insert(&p.prefix) {
            return Err(format!("context prefix `{}` is declared twice", p.prefix));
        }
        match shell_words::split(&p.command) {
            Ok(argv) if !argv.is_empty() => {}
            Ok(_) => return Err(format!("context provider `{}` needs a `command`", p.id)),
            Err(e) => return Err(format!("context provider `{}` command: {e}", p.id)),
        }
        if !(1..=MAX_SUGGEST_TIMEOUT_MS).contains(&p.suggest_timeout_ms) {
            return Err(format!(
                "context provider `{}`: `suggest_timeout_ms` must be 1-{MAX_SUGGEST_TIMEOUT_MS}",
                p.id
            ));
        }
        if !(1..=MAX_RESOLVE_TIMEOUT_MS).contains(&p.resolve_timeout_ms) {
            return Err(format!(
                "context provider `{}`: `resolve_timeout_ms` must be 1-{MAX_RESOLVE_TIMEOUT_MS}",
                p.id
            ));
        }
        if p.max_tokens_hint == Some(0) {
            return Err(format!(
                "context provider `{}`: `max_tokens_hint` must be positive",
                p.id
            ));
        }
    }
    Ok(())
}

/// One autocomplete item of `suggest`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextSuggestion {
    /// What `resolve` gets back; also what follows the prefix in the mention.
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_estimate: Option<u64>,
}

/// What `resolve` fetched.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContextSnapshot {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uri: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    pub content: String,
    /// When the provider read it (RFC 3339); the server's time when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetched_at: Option<String>,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub metadata: Value,
}

/// Who asks, for the provider's own scoping.
#[derive(Debug, Clone, Default)]
pub struct ContextScope {
    pub project_id: Option<String>,
    pub session_id: Option<String>,
}

fn request(method: &str, decl: &ContextProviderDecl, params: Value) -> Value {
    json!({ "method": method, "provider": decl.id, "params": params })
}

/// `{ "error": ... }` is a refusal; anything else must be an object.
fn answer(v: Value) -> Result<Value, RunError> {
    if let Some(e) = v.get("error").filter(|e| !e.is_null()) {
        let msg = e
            .as_str()
            .map(str::to_string)
            .or_else(|| e.get("message").and_then(Value::as_str).map(str::to_string))
            .unwrap_or_else(|| e.to_string());
        return Err(RunError::Refused(msg));
    }
    // A persistent answer may wrap its fields in `result`.
    let v = match v {
        Value::Object(mut o) if o.get("result").is_some_and(Value::is_object) => {
            o.remove("result").unwrap_or_default()
        }
        other => other,
    };
    if v.is_object() {
        Ok(v)
    } else {
        Err(RunError::BadAnswer("expected a JSON object".into()))
    }
}

impl HookRunner {
    /// Asks a provider for autocomplete items matching `query`.
    pub async fn suggest_context(
        &self,
        plugin: &Plugin,
        decl: &ContextProviderDecl,
        scope: &ContextScope,
        query: &str,
        limit: usize,
    ) -> Result<Vec<ContextSuggestion>, RunError> {
        let input = request(
            "suggest",
            decl,
            json!({
                "query": query,
                "project_id": scope.project_id,
                "session_id": scope.session_id,
                "limit": limit,
            }),
        );
        let timeout = Duration::from_millis(decl.suggest_timeout_ms);
        let v = answer(
            self.call_json(plugin, decl.mode, &decl.command, input, timeout)
                .await?,
        )?;
        let items = v.get("items").cloned().unwrap_or(Value::Array(Vec::new()));
        let mut items: Vec<ContextSuggestion> = serde_json::from_value(items)
            .map_err(|e| RunError::BadAnswer(format!("`items`: {e}")))?;
        items.retain(|i| !i.id.trim().is_empty() && !i.id.chars().any(char::is_whitespace));
        items.truncate(limit.clamp(1, MAX_SUGGESTIONS));
        Ok(items)
    }

    /// Fetches the content behind `id`.
    pub async fn resolve_context(
        &self,
        plugin: &Plugin,
        decl: &ContextProviderDecl,
        scope: &ContextScope,
        id: &str,
        max_bytes: usize,
    ) -> Result<ContextSnapshot, RunError> {
        let input = request(
            "resolve",
            decl,
            json!({
                "id": id,
                "project_id": scope.project_id,
                "session_id": scope.session_id,
                "max_bytes": max_bytes,
            }),
        );
        let timeout = Duration::from_millis(decl.resolve_timeout_ms);
        let mut v = answer(
            self.call_json(plugin, decl.mode, &decl.command, input, timeout)
                .await?,
        )?;
        // The request id of a persistent answer is not part of the snapshot.
        if let Some(o) = v.as_object_mut() {
            o.remove("id");
        }
        serde_json::from_value(v).map_err(|e| RunError::BadAnswer(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decl(prefix: &str) -> ContextProviderDecl {
        ContextProviderDecl {
            id: "gh".into(),
            prefix: prefix.into(),
            label: None,
            description: String::new(),
            icon: None,
            command: "./provider".into(),
            mode: HookMode::Oneshot,
            cache_ttl_secs: 0,
            max_tokens_hint: None,
            suggest_timeout_ms: default_suggest_timeout(),
            resolve_timeout_ms: default_resolve_timeout(),
        }
    }

    #[test]
    fn checks_prefixes() {
        assert!(validate(&[decl("gh")]).is_ok());
        for bad in ["", "GH", "-x", "a:b", "doc", "session", &"x".repeat(33)] {
            assert!(validate(&[decl(bad)]).is_err(), "{bad}");
        }
        let mut b = decl("gh");
        b.id = "other".into();
        let e = validate(&[decl("gh"), b]).unwrap_err();
        assert!(e.contains("declared twice"), "{e}");
        let mut slow = decl("gh");
        slow.suggest_timeout_ms = 10_000;
        assert!(validate(&[slow]).is_err());
    }

    #[test]
    fn reads_answers() {
        assert_eq!(
            answer(json!({"error": "nope"})).unwrap_err(),
            RunError::Refused("nope".into())
        );
        assert_eq!(
            answer(json!({"error": {"message": "bad"}})).unwrap_err(),
            RunError::Refused("bad".into())
        );
        assert_eq!(
            answer(json!({"id": "req_1", "result": {"items": []}})).unwrap(),
            json!({"items": []})
        );
        assert!(answer(json!([1])).is_err());
        assert!(answer(json!({"items": [], "error": null})).is_ok());
    }
}
