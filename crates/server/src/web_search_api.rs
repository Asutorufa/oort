//! The built-in `web_search` tool's settings (#262) and the source the tool reads them from.
//!
//! - `GET / PUT /api/settings/web-search` — `{provider, api_key (masked), api_key_source,
//!   base_url, search_engine_id}`; a masked or empty key sent back keeps the stored one.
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

pub const PROVIDERS: [&str; 8] = [
    "auto",
    "duckduckgo",
    "tavily",
    "brave",
    "searxng",
    "serper",
    "google",
    "disabled",
];
/// Keys `auto` looks for in the environment, per backend.
const TAVILY_ENV: &str = "TAVILY_API_KEY";
const BRAVE_ENV: [&str; 2] = ["BRAVE_SEARCH_API_KEY", "BRAVE_API_KEY"];
const SERPER_ENV: &str = "SERPER_API_KEY";
const GOOGLE_ENV: &str = "GOOGLE_SEARCH_API_KEY";
/// The Search Engine ID (`cx`) when the settings name none.
const GOOGLE_CX_ENV: [&str; 2] = ["GOOGLE_SEARCH_ENGINE_ID", "GOOGLE_CSE_ID"];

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
    pub search_engine_id: Option<String>,
}

pub fn view(s: &WebSearchSettings) -> SettingsView {
    SettingsView {
        provider: s.provider.clone(),
        api_key: s.api_key.as_deref().map(secret::mask),
        api_key_source: secret::source(s.api_key.as_deref()),
        base_url: s.base_url.clone(),
        search_engine_id: s.search_engine_id.clone(),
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
    /// Google Custom Search's `cx`; empty removes it.
    #[serde(default)]
    search_engine_id: Option<String>,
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
        let search_engine_id = match self.search_engine_id {
            Some(c) => Some(c.trim().to_string()).filter(|c| !c.is_empty()),
            None => current.search_engine_id.clone(),
        };
        if let Some(c) = &search_engine_id
            && (c.len() > 128
                || !c
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, ':' | '-' | '_' | '.')))
        {
            return Err(ApiError::BadRequest(
                "the Search Engine ID (cx) is letters, digits and `:-_.` only".into(),
            ));
        }
        Ok(WebSearchSettings {
            provider,
            api_key,
            base_url,
            search_engine_id,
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
        search_engine_id: None,
    };
    let cx = s
        .search_engine_id
        .clone()
        .or_else(|| GOOGLE_CX_ENV.iter().find_map(|n| env(n)));
    let google = |api_key| SearchConfig {
        search_engine_id: cx.clone(),
        ..cfg(SearchBackend::Google, api_key, None)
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
        "serper" => cfg(SearchBackend::Serper, key.or_else(|| env(SERPER_ENV)), None),
        "google" => google(key.or_else(|| env(GOOGLE_ENV))),
        // auto: what is configured, else the free fallback.
        _ => {
            if let Some(base) = &s.base_url {
                cfg(SearchBackend::Searxng, None, Some(base.clone()))
            } else if let Some(k) = env(TAVILY_ENV) {
                cfg(SearchBackend::Tavily, Some(k), None)
            } else if let Some(k) = BRAVE_ENV.iter().find_map(|n| env(n)) {
                cfg(SearchBackend::Brave, Some(k), None)
            } else if let Some(k) = env(SERPER_ENV) {
                cfg(SearchBackend::Serper, Some(k), None)
            } else if let (Some(k), Some(_)) = (env(GOOGLE_ENV), &cx) {
                google(Some(k))
            } else {
                cfg(SearchBackend::Duckduckgo, None, None)
            }
        }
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
            search_engine_id: None,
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

    #[test]
    fn serper_and_google_resolve_keys_and_the_engine_id() {
        let env = |n: &str| match n {
            "SERPER_API_KEY" => Some("sk".to_string()),
            "GOOGLE_SEARCH_API_KEY" => Some("gk".to_string()),
            "MY_CX" => Some("unused".to_string()),
            _ => None,
        };
        let serper = WebSearchSettings {
            provider: "serper".into(),
            ..Default::default()
        };
        let c = resolve(&serper, env).unwrap();
        assert_eq!(
            (c.backend, c.api_key.as_deref()),
            (SearchBackend::Serper, Some("sk"))
        );
        let serper = input(serde_json::json!({ "api_key": "env:MY_CX" }))
            .apply(&serper)
            .unwrap();
        assert_eq!(
            resolve(&serper, env).unwrap().api_key.as_deref(),
            Some("unused")
        );

        let google =
            input(serde_json::json!({ "provider": "google", "search_engine_id": " a1b2:c3 " }))
                .apply(&WebSearchSettings::default())
                .unwrap();
        assert_eq!(google.search_engine_id.as_deref(), Some("a1b2:c3"));
        assert_eq!(view(&google).search_engine_id.as_deref(), Some("a1b2:c3"));
        let c = resolve(&google, env).unwrap();
        assert_eq!(
            (
                c.backend,
                c.api_key.as_deref(),
                c.search_engine_id.as_deref()
            ),
            (SearchBackend::Google, Some("gk"), Some("a1b2:c3"))
        );
        // A cx left out keeps the stored one; an empty one removes it; a bad one is refused.
        let kept = input(serde_json::json!({ "api_key": "AIza-1234567890" }))
            .apply(&google)
            .unwrap();
        assert_eq!(kept.search_engine_id, google.search_engine_id);
        assert_ne!(view(&kept).api_key, kept.api_key);
        let cleared = input(serde_json::json!({ "search_engine_id": "" }))
            .apply(&google)
            .unwrap();
        assert_eq!(cleared.search_engine_id, None);
        assert_eq!(resolve(&cleared, env).unwrap().search_engine_id, None);
        assert!(
            input(serde_json::json!({ "search_engine_id": "a b" }))
                .apply(&google)
                .is_err()
        );

        // auto: Serper after Tavily and Brave; Google only with a cx.
        let auto = WebSearchSettings::default();
        assert_eq!(resolve(&auto, env).unwrap().backend, SearchBackend::Serper);
        let google_only = |n: &str| match n {
            "GOOGLE_SEARCH_API_KEY" => Some("gk".to_string()),
            "GOOGLE_SEARCH_ENGINE_ID" => Some("cx9".to_string()),
            _ => None,
        };
        let c = resolve(&auto, google_only).unwrap();
        assert_eq!(
            (c.backend, c.search_engine_id.as_deref()),
            (SearchBackend::Google, Some("cx9"))
        );
        let no_cx = |n: &str| (n == "GOOGLE_SEARCH_API_KEY").then(|| "gk".to_string());
        assert_eq!(
            resolve(&auto, no_cx).unwrap().backend,
            SearchBackend::Duckduckgo
        );
    }
}
