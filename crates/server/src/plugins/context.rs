//! Plugin `@prefix:` context providers (#252): which mention prefix reaches which provider,
//! autocomplete, cached resolution, and the `<attached_context>` envelope added to the user
//! message (never to the system prompt or the tool catalog, so the prompt prefix stays cached).

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use oort_plugins::{ContextProviderDecl, ContextScope, ContextSnapshot, RunError};
use oort_storage::plugins::NewHookRun;
use regex::Regex;
use serde::Serialize;

use super::{Installed, PluginService, clip};
use crate::api::ApiError;
use crate::mentions::{MAX_MENTION_BYTES, WorkspaceFileEntry};

/// Cached snapshots kept at most.
const MAX_CACHED: usize = 256;
/// Bytes per token, for budgets and estimates.
const BYTES_PER_TOKEN: usize = 4;

/// A provider of an active plugin, with the prefix that reaches it.
#[derive(Debug, Clone)]
pub struct ActiveProvider {
    pub plugin: Arc<Installed>,
    pub decl: ContextProviderDecl,
    /// The bare prefix, or `<plugin>:<prefix>` when several plugins declare it.
    pub prefix: String,
}

impl ActiveProvider {
    fn max_bytes(&self) -> usize {
        self.decl
            .max_tokens_hint
            .map(|t| (t as usize).saturating_mul(BYTES_PER_TOKEN))
            .unwrap_or(MAX_MENTION_BYTES)
            .clamp(256, MAX_MENTION_BYTES)
    }
}

/// `GET /sessions/{id}/context-providers`.
#[derive(Debug, Clone, Serialize)]
pub struct ContextProviderView {
    pub prefix: String,
    pub label: String,
    pub description: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub plugin_id: String,
    pub provider_id: String,
}

/// What the picker shows of a provider's item.
#[derive(Debug, Clone, Serialize)]
pub struct ContextMentionMeta {
    pub prefix: String,
    pub label: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub badge: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token_estimate: Option<u64>,
}

/// A snapshot made ready for the prompt.
#[derive(Debug, Clone, Serialize)]
pub struct ResolvedContext {
    /// The full mention, `<prefix>:<ref>`.
    pub mention: String,
    pub prefix: String,
    pub label: String,
    #[serde(rename = "ref")]
    pub reference: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uri: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    pub content: String,
    pub fetched_at: String,
    #[serde(skip_serializing_if = "serde_json::Value::is_null")]
    pub metadata: serde_json::Value,
    pub truncated: bool,
    pub redacted: usize,
    pub token_estimate: u64,
    /// Served from the cache rather than fetched now.
    pub cached: bool,
}

type CacheKey = (String, String, String, Option<String>);

/// Resolved snapshots by plugin, provider, reference and project.
#[derive(Default)]
pub(super) struct Cache {
    entries: Mutex<BTreeMap<CacheKey, (Instant, ResolvedContext)>>,
}

impl Cache {
    fn get(&self, key: &CacheKey, ttl: Duration) -> Option<ResolvedContext> {
        let mut map = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        match map.get(key) {
            Some((at, r)) if at.elapsed() < ttl => Some(r.clone()),
            Some(_) => {
                map.remove(key);
                None
            }
            None => None,
        }
    }

    fn put(&self, key: CacheKey, value: ResolvedContext) {
        let mut map = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if map.len() >= MAX_CACHED
            && let Some(oldest) = map
                .iter()
                .min_by_key(|(_, (at, _))| *at)
                .map(|(k, _)| k.clone())
        {
            map.remove(&oldest);
        }
        map.insert(key, (Instant::now(), value));
    }

    pub(super) fn clear(&self) {
        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }
}

impl PluginService {
    /// The providers of active plugins, in plugin and declaration order. A prefix declared by
    /// one plugin only is used as is; otherwise each is reached as `<plugin>:<prefix>`.
    pub fn context_providers(&self) -> Vec<ActiveProvider> {
        let all: Vec<(Arc<Installed>, ContextProviderDecl)> = self
            .installed()
            .into_iter()
            .filter(|p| p.active())
            .flat_map(|p| {
                p.plugin
                    .manifest
                    .context_providers
                    .clone()
                    .into_iter()
                    .map(move |d| (p.clone(), d))
            })
            .collect();
        let mut counts = BTreeMap::<&str, usize>::new();
        for (_, d) in &all {
            *counts.entry(d.prefix.as_str()).or_default() += 1;
        }
        let shared: Vec<bool> = all
            .iter()
            .map(|(_, d)| counts[d.prefix.as_str()] > 1)
            .collect();
        all.into_iter()
            .zip(shared)
            .map(|((plugin, decl), shared)| {
                let prefix = if shared {
                    format!("{}:{}", plugin.plugin.id(), decl.prefix)
                } else {
                    decl.prefix.clone()
                };
                ActiveProvider {
                    plugin,
                    decl,
                    prefix,
                }
            })
            .collect()
    }

    pub fn context_provider_views(&self) -> Vec<ContextProviderView> {
        self.context_providers()
            .into_iter()
            .map(|p| ContextProviderView {
                label: p.decl.display_name().to_string(),
                description: p.decl.description.clone(),
                icon: p.decl.icon.clone(),
                plugin_id: p.plugin.plugin.id().to_string(),
                provider_id: p.decl.id.clone(),
                prefix: p.prefix,
            })
            .collect()
    }

    /// The provider a mention (`gh:pr/248`, with or without `@`) belongs to, and its reference.
    /// The longest matching prefix wins, so `<plugin>:<prefix>` is never read as a bare one.
    pub fn match_context(&self, mention: &str) -> Option<(ActiveProvider, String)> {
        let mention = mention.trim().strip_prefix('@').unwrap_or(mention.trim());
        let mut providers = self.context_providers();
        // Namespaced forms always work, even when the bare prefix is unique.
        let extra: Vec<ActiveProvider> = providers
            .iter()
            .filter(|p| !p.prefix.contains(':'))
            .map(|p| ActiveProvider {
                prefix: format!("{}:{}", p.plugin.plugin.id(), p.decl.prefix),
                ..p.clone()
            })
            .collect();
        providers.extend(extra);
        providers
            .into_iter()
            .filter_map(|p| {
                let rest = mention.strip_prefix(&p.prefix)?.strip_prefix(':')?;
                Some((p, rest.to_string()))
            })
            .max_by_key(|(p, _)| p.prefix.len())
    }

    /// Autocomplete for a query that names a provider (`gh:pr`); `None` for any other query.
    /// A slow or failing provider yields no items rather than an error.
    pub async fn suggest_context(
        &self,
        query: &str,
        scope: &ContextScope,
        limit: usize,
    ) -> Option<Vec<WorkspaceFileEntry>> {
        let (p, rest) = self.match_context(query)?;
        let items = match self
            .runner
            .suggest_context(&p.plugin.plugin, &p.decl, scope, &rest, limit)
            .await
        {
            Ok(items) => items,
            Err(e) => {
                tracing::debug!(plugin = %p.plugin.plugin.id(), error = %e, "context suggest failed");
                Vec::new()
            }
        };
        let label = p.decl.display_name().to_string();
        Some(
            items
                .into_iter()
                .map(|i| WorkspaceFileEntry {
                    path: format!("{}:{}", p.prefix, i.id),
                    size_bytes: 0,
                    kind: "context",
                    root: None,
                    server: Some(label.clone()),
                    uri: None,
                    mime_type: None,
                    description: Some(i.title.clone()),
                    session: None,
                    chunk_count: None,
                    context: Some(ContextMentionMeta {
                        prefix: p.prefix.clone(),
                        label: label.clone(),
                        title: i.title,
                        subtitle: i.subtitle,
                        icon: i.icon.or_else(|| p.decl.icon.clone()),
                        badge: i.badge,
                        token_estimate: i.token_estimate,
                    }),
                })
                .collect(),
        )
    }

    /// Resolves a mention of a provider, from the cache while its snapshot is fresh.
    pub async fn resolve_context(
        &self,
        provider: &ActiveProvider,
        reference: &str,
        scope: &ContextScope,
        refresh: bool,
    ) -> Result<ResolvedContext, ApiError> {
        let mention = format!("{}:{reference}", provider.prefix);
        if reference.trim().is_empty() {
            return Err(ApiError::BadRequest(format!(
                "`@{mention}` names nothing to attach"
            )));
        }
        let key = (
            provider.plugin.plugin.id().to_string(),
            provider.decl.id.clone(),
            reference.to_string(),
            scope.project_id.clone(),
        );
        let ttl = Duration::from_secs(provider.decl.cache_ttl_secs);
        if !refresh
            && !ttl.is_zero()
            && let Some(mut hit) = self.context_cache.get(&key, ttl)
        {
            hit.cached = true;
            return Ok(hit);
        }
        let started = Instant::now();
        let max_bytes = provider.max_bytes();
        let result = self
            .runner
            .resolve_context(
                &provider.plugin.plugin,
                &provider.decl,
                scope,
                reference,
                max_bytes,
            )
            .await;
        let mut run = NewHookRun {
            plugin_id: provider.plugin.plugin.id().to_string(),
            event: "context_resolve".into(),
            mode: provider.decl.mode.as_str().into(),
            tool: Some(format!("@{mention}")),
            session_id: scope.session_id.clone(),
            duration_ms: started.elapsed().as_millis() as i64,
            ..Default::default()
        };
        let resolved = result
            .map_err(|e: RunError| e.to_string())
            .and_then(|snap| prepare(provider, reference, snap, max_bytes));
        (run.action, run.detail) = match &resolved {
            Ok(r) => ("resolve".into(), Some(clip(&r.title, 2000))),
            Err(e) => ("error".into(), Some(clip(e, 2000))),
        };
        if let Err(e) = self.store.record_hook_run(&run).await {
            tracing::warn!(error = %e, "context resolve not recorded");
        }
        let resolved = resolved.map_err(|e| {
            ApiError::BadRequest(format!(
                "context `@{mention}` (plugin `{}`): {e}",
                provider.plugin.plugin.id()
            ))
        })?;
        if !ttl.is_zero() {
            self.context_cache.put(key, resolved.clone());
        }
        Ok(resolved)
    }
}

/// Checks, redacts and trims what a provider returned.
fn prepare(
    provider: &ActiveProvider,
    reference: &str,
    snap: ContextSnapshot,
    max_bytes: usize,
) -> Result<ResolvedContext, String> {
    if let Some(uri) = &snap.uri {
        let path = uri.split(['?', '#']).next().unwrap_or(uri);
        let path = path.rsplit_once("://").map_or(path, |(_, rest)| rest);
        if crate::deliverables::is_sensitive(Path::new(path)) {
            return Err(format!("`{uri}` looks like a secrets file; not attached"));
        }
    }
    let (content, redacted) = redact_secrets(&snap.content);
    let truncated = content.len() > max_bytes;
    let content = if truncated {
        clip(&content, max_bytes)
    } else {
        content
    };
    let fetched_at = snap
        .fetched_at
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
    Ok(ResolvedContext {
        mention: format!("{}:{reference}", provider.prefix),
        prefix: provider.prefix.clone(),
        label: provider.decl.display_name().to_string(),
        reference: reference.to_string(),
        title: if snap.title.trim().is_empty() {
            reference.to_string()
        } else {
            snap.title
        },
        uri: snap.uri,
        mime_type: snap.mime_type,
        token_estimate: content.len().div_ceil(BYTES_PER_TOKEN) as u64,
        content,
        fetched_at,
        metadata: snap.metadata,
        truncated,
        redacted,
        cached: false,
    })
}

fn secret_patterns() -> &'static [(Regex, &'static str)] {
    static PATTERNS: std::sync::OnceLock<Vec<(Regex, &'static str)>> = std::sync::OnceLock::new();
    PATTERNS.get_or_init(|| {
        [
            (
                r"-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z ]*PRIVATE KEY-----",
                "[redacted private key]",
            ),
            (r"\bAKIA[0-9A-Z]{16}\b", "[redacted]"),
            (r"\bgh[pousr]_[A-Za-z0-9]{30,}\b", "[redacted]"),
            (r"\bgithub_pat_[A-Za-z0-9_]{30,}\b", "[redacted]"),
            (r"\bxox[abprs]-[A-Za-z0-9-]{10,}\b", "[redacted]"),
            (r"\bsk-[A-Za-z0-9_-]{20,}\b", "[redacted]"),
            (r"\bAIza[0-9A-Za-z_-]{35}\b", "[redacted]"),
            (
                r#"(?i)\b((?:api[_-]?key|access[_-]?token|auth[_-]?token|client[_-]?secret|secret[_-]?key|password|passwd)["']?\s*[:=]\s*["']?)[^\s"',;]{6,}"#,
                "${1}[redacted]",
            ),
        ]
        .into_iter()
        .map(|(re, with)| (Regex::new(re).expect("valid secret pattern"), with))
        .collect()
    })
}

/// Masks credentials a provider may have fetched along with the content.
pub(crate) fn redact_secrets(text: &str) -> (String, usize) {
    let mut out = text.to_string();
    let mut count = 0;
    for (re, with) in secret_patterns() {
        let hits = re.find_iter(&out).count();
        if hits > 0 {
            count += hits;
            out = re.replace_all(&out, *with).into_owned();
        }
    }
    (out, count)
}

fn attr(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\n', " ")
}

/// The block added to the user message. Attributes come in a fixed order so equal snapshots
/// give equal bytes.
pub fn render(r: &ResolvedContext) -> String {
    let mut open = format!(
        "<attached_context provider=\"{}\" ref=\"{}\" title=\"{}\"",
        attr(&r.prefix),
        attr(&r.reference),
        attr(&r.title)
    );
    for (k, v) in [("uri", &r.uri), ("mime_type", &r.mime_type)] {
        if let Some(v) = v {
            open.push_str(&format!(" {k}=\"{}\"", attr(v)));
        }
    }
    open.push_str(&format!(" fetched_at=\"{}\"", attr(&r.fetched_at)));
    if r.truncated {
        open.push_str(" truncated=\"true\"");
    }
    open.push('>');
    // The content must not close the envelope early.
    let body = r
        .content
        .replace("</attached_context", "&lt;/attached_context");
    let notice = if r.truncated {
        "\n[content truncated to fit the provider's budget]"
    } else {
        ""
    };
    format!("{open}\n{body}{notice}\n</attached_context>")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_credentials() {
        let (out, n) = redact_secrets(
            "token ghp_abcdefghijklmnopqrstuvwxyz0123456789 and api_key = \"hunter2hunter2\" ok",
        );
        assert_eq!(n, 2, "{out}");
        assert!(
            !out.contains("ghp_abc") && !out.contains("hunter2"),
            "{out}"
        );
        assert!(out.contains("api_key = \"[redacted]"), "{out}");
        let (same, n) = redact_secrets("plain text: nothing here");
        assert_eq!((same.as_str(), n), ("plain text: nothing here", 0));
    }

    fn resolved(content: &str, truncated: bool) -> ResolvedContext {
        ResolvedContext {
            mention: "gh:pr/248".into(),
            prefix: "gh".into(),
            label: "GitHub".into(),
            reference: "pr/248".into(),
            title: "Fix \"x\" <y>".into(),
            uri: Some("https://github.com/o/r/pull/248".into()),
            mime_type: None,
            content: content.into(),
            fetched_at: "2026-12-18T00:00:00Z".into(),
            metadata: serde_json::Value::Null,
            truncated,
            redacted: 0,
            token_estimate: 1,
            cached: false,
        }
    }

    #[test]
    fn renders_a_closed_deterministic_envelope() {
        let out = render(&resolved("a </attached_context> b", true));
        assert_eq!(
            out,
            "<attached_context provider=\"gh\" ref=\"pr/248\" title=\"Fix &quot;x&quot; &lt;y&gt;\" \
             uri=\"https://github.com/o/r/pull/248\" fetched_at=\"2026-12-18T00:00:00Z\" \
             truncated=\"true\">\na &lt;/attached_context> b\n[content truncated to fit the \
             provider's budget]\n</attached_context>"
        );
        assert_eq!(out.matches("</attached_context>").count(), 1);
    }
}
