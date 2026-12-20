//! The built-in `web_search` tool's settings (#262) and the source the tool reads them from.
//!
//! - `GET / PUT /api/settings/web-search` — `{provider, api_key (masked), api_key_source,
//!   base_url}`; a masked or empty key sent back keeps the stored one.
//! - `POST /api/settings/web-search/test` — one search with the saved settings, or with
//!   unsaved ones in the body.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use axum::Router;
use axum::extract::{Json, State};
use axum::routing::{get, post};
use oort_agent::secret::{self, SecretSource};
use oort_storage::web_search::{WebSearchSettings, WebSearchStore};
use oort_tools::builtin::web_search::{
    SearchBackend, SearchConfig, SearchEndpoints, WebSearchSource, search,
};
use serde::{Deserialize, Serialize};

use crate::api::ApiError;
use crate::manager::SessionManager;

type AppState = Arc<SessionManager>;

pub const PROVIDERS: [&str; 6] = [
    "auto",
    "duckduckgo",
    "tavily",
    "brave",
    "searxng",
    "disabled",
];
/// Keys `auto` looks for in the environment, per backend.
const TAVILY_ENV: &str = "TAVILY_API_KEY";
const BRAVE_ENV: [&str; 2] = ["BRAVE_SEARCH_API_KEY", "BRAVE_API_KEY"];

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/settings/web-search", get(get_settings).put(put_settings))
        .route("/settings/web-search/test", post(test))
}

#[derive(Debug, Serialize, PartialEq)]
pub struct SettingsView {
    pub provider: String,
    pub api_key: Option<String>,
    pub api_key_source: SecretSource,
    pub base_url: Option<String>,
}

pub fn view(s: &WebSearchSettings) -> SettingsView {
    SettingsView {
        provider: s.provider.clone(),
        api_key: s.api_key.as_deref().map(secret::mask),
        api_key_source: secret::source(s.api_key.as_deref()),
        base_url: s.base_url.clone(),
    }
}

/// Any part of the settings; the rest is kept.
#[derive(Debug, Default, Deserialize)]
pub struct SettingsInput {
    #[serde(default)]
    provider: Option<String>,
    #[serde(default)]
    api_key: Option<String>,
    /// `true` removes the stored key (an empty one would keep it).
    #[serde(default)]
    clear_api_key: bool,
    #[serde(default)]
    base_url: Option<String>,
}

impl SettingsInput {
    pub fn apply(self, current: &WebSearchSettings) -> Result<WebSearchSettings, ApiError> {
        let provider = self.provider.unwrap_or_else(|| current.provider.clone());
        if !PROVIDERS.contains(&provider.as_str()) {
            return Err(ApiError::BadRequest(format!(
                "unknown web search provider `{provider}` (one of {})",
                PROVIDERS.join(", ")
            )));
        }
        let api_key = match self.clear_api_key {
            true => None,
            false => secret::merge(current.api_key.as_deref(), self.api_key.as_deref()),
        };
        let base_url = match self.base_url {
            Some(b) => Some(b.trim().trim_end_matches('/').to_string()).filter(|b| !b.is_empty()),
            None => current.base_url.clone(),
        };
        if let Some(b) = &base_url {
            let u = url::Url::parse(b)
                .map_err(|e| ApiError::BadRequest(format!("SearXNG URL: {e}")))?;
            if !matches!(u.scheme(), "http" | "https") || u.host_str().is_none() {
                return Err(ApiError::BadRequest(
                    "the SearXNG URL must be an http(s) address".into(),
                ));
            }
        }
        Ok(WebSearchSettings {
            provider,
            api_key,
            base_url,
        })
    }
}

/// The backend the settings mean right now, with the key resolved. `Err` in words for the
/// model (turned off, a key missing from the environment).
pub fn resolve(
    s: &WebSearchSettings,
    env: impl Fn(&str) -> Option<String>,
) -> Result<SearchConfig, String> {
    let key = match s.api_key.as_deref().filter(|k| !k.trim().is_empty()) {
        Some(k) => {
            Some(secret::resolve_with(k, &env).map_err(|e| format!("web search API key: {e}"))?)
        }
        None => None,
    };
    let cfg = |backend, api_key, base_url| SearchConfig {
        backend,
        api_key,
        base_url,
    };
    Ok(match s.provider.as_str() {
        "disabled" => return Err("web search is turned off in Settings → Web search".into()),
        "duckduckgo" => cfg(SearchBackend::Duckduckgo, None, None),
        "tavily" => cfg(SearchBackend::Tavily, key.or_else(|| env(TAVILY_ENV)), None),
        "brave" => cfg(
            SearchBackend::Brave,
            key.or_else(|| BRAVE_ENV.iter().find_map(|n| env(n))),
            None,
        ),
        "searxng" => cfg(SearchBackend::Searxng, None, s.base_url.clone()),
        // auto: what is configured, else the free fallback.
        _ => match (
            &s.base_url,
            env(TAVILY_ENV),
            BRAVE_ENV.iter().find_map(|n| env(n)),
        ) {
            (Some(base), _, _) => cfg(SearchBackend::Searxng, None, Some(base.clone())),
            (None, Some(k), _) => cfg(SearchBackend::Tavily, Some(k), None),
            (None, None, Some(k)) => cfg(SearchBackend::Brave, Some(k), None),
            _ => cfg(SearchBackend::Duckduckgo, None, None),
        },
    })
}

/// Reads the saved settings at every call, so a change applies to running chats.
pub struct SettingsSource(pub Arc<dyn WebSearchStore>);

#[async_trait]
impl WebSearchSource for SettingsSource {
    async fn config(&self) -> Result<SearchConfig, String> {
        let s = self
            .0
            .get_web_search_settings()
            .await
            .map_err(|e| format!("web search settings: {e}"))?;
        resolve(&s, |n| std::env::var(n).ok())
    }
}

async fn get_settings(State(m): State<AppState>) -> Result<Json<SettingsView>, ApiError> {
    Ok(Json(view(
        &m.registry().web_search.get_web_search_settings().await?,
    )))
}

async fn put_settings(
    State(m): State<AppState>,
    Json(input): Json<SettingsInput>,
) -> Result<Json<SettingsView>, ApiError> {
    let store = &m.registry().web_search;
    let next = input.apply(&store.get_web_search_settings().await?)?;
    Ok(Json(view(&store.save_web_search_settings(&next).await?)))
}

#[derive(Debug, Default, Deserialize)]
struct TestRequest {
    #[serde(flatten)]
    settings: SettingsInput,
    #[serde(default)]
    query: Option<String>,
}

#[derive(Debug, Serialize)]
struct TestResult {
    ok: bool,
    backend: Option<&'static str>,
    results: usize,
    error: Option<String>,
}

async fn test(
    State(m): State<AppState>,
    body: axum::body::Bytes,
) -> Result<Json<TestResult>, ApiError> {
    let req: TestRequest = crate::routes::optional_body(&body)?;
    let current = m.registry().web_search.get_web_search_settings().await?;
    let settings = req.settings.apply(&current)?;
    let query = req
        .query
        .unwrap_or_else(|| "Rust programming language".into());
    let cfg = match resolve(&settings, |n| std::env::var(n).ok()) {
        Ok(c) => c,
        Err(e) => {
            return Ok(Json(TestResult {
                ok: false,
                backend: None,
                results: 0,
                error: Some(e),
            }));
        }
    };
    let r = search(
        &cfg,
        &SearchEndpoints::default(),
        Duration::from_secs(15),
        &query,
        3,
    )
    .await;
    Ok(Json(TestResult {
        ok: r.is_ok(),
        backend: Some(cfg.backend.as_str()),
        results: r.as_ref().map_or(0, Vec::len),
        error: r.err(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(v: serde_json::Value) -> SettingsInput {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn keys_are_masked_kept_and_resolved() {
        let current = WebSearchSettings {
            provider: "tavily".into(),
            api_key: Some("tvly-abcdefghijklmnop".into()),
            base_url: None,
        };
        let shown = view(&current);
        assert_ne!(shown.api_key.as_deref(), current.api_key.as_deref());
        // The masked key sent back, or none, keeps the stored one.
        let next = input(serde_json::json!({ "provider": "brave", "api_key": shown.api_key }))
            .apply(&current)
            .unwrap();
        assert_eq!(next.api_key, current.api_key);
        assert_eq!(
            input(serde_json::json!({})).apply(&current).unwrap(),
            current
        );
        let next = input(serde_json::json!({ "api_key": "env:MY_KEY" }))
            .apply(&current)
            .unwrap();
        assert_eq!(view(&next).api_key.as_deref(), Some("env:MY_KEY"));
        assert_eq!(view(&next).api_key_source, SecretSource::Env);
        let cleared = input(serde_json::json!({ "clear_api_key": true }))
            .apply(&current)
            .unwrap();
        assert_eq!(cleared.api_key, None);
        assert!(
            input(serde_json::json!({ "provider": "bing" }))
                .apply(&current)
                .is_err()
        );
        assert!(
            input(serde_json::json!({ "base_url": "ftp://x" }))
                .apply(&current)
                .is_err()
        );

        let env = |n: &str| (n == "MY_KEY").then(|| "resolved".to_string());
        let cfg = resolve(&next, env).unwrap();
        assert_eq!(
            (cfg.backend, cfg.api_key.as_deref()),
            (SearchBackend::Tavily, Some("resolved"))
        );
        let missing = WebSearchSettings {
            api_key: Some("env:NOPE".into()),
            ..next
        };
        assert!(resolve(&missing, env).is_err());
    }

    #[test]
    fn auto_picks_what_is_configured() {
        let auto = WebSearchSettings::default();
        let none = |_: &str| None;
        assert_eq!(
            resolve(&auto, none).unwrap().backend,
            SearchBackend::Duckduckgo
        );
        let brave = |n: &str| (n == "BRAVE_API_KEY").then(|| "b".to_string());
        assert_eq!(resolve(&auto, brave).unwrap().backend, SearchBackend::Brave);
        let tavily = |n: &str| (n == TAVILY_ENV).then(|| "t".to_string());
        assert_eq!(
            resolve(&auto, tavily).unwrap().backend,
            SearchBackend::Tavily
        );
        let searx = WebSearchSettings {
            base_url: Some("http://searx.lan".into()),
            ..auto.clone()
        };
        assert_eq!(
            resolve(&searx, tavily).unwrap().backend,
            SearchBackend::Searxng
        );
        let off = WebSearchSettings {
            provider: "disabled".into(),
            ..auto
        };
        assert!(resolve(&off, none).is_err());
    }
}
