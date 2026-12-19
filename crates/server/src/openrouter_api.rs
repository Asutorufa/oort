//! OpenRouter routing candidates for the provider editor: every provider OpenRouter routes to
//! (`GET {base}/providers`) and, for an `author/slug` model, the ones that serve it
//! (`GET {base}/models/{author}/{slug}/endpoints`). Both are public listings, so no key is
//! sent; answers are kept in memory for a few minutes.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Json, Path, Query, State};
use axum::routing::post;
use oort_agent::ProviderRecord;
use oort_llm::Vendor;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::api::ApiError;
use crate::config_api::ProviderInput;
use crate::manager::SessionManager;

type AppState = Arc<SessionManager>;

const CACHE_FOR: Duration = Duration::from_secs(5 * 60);
const DEFAULT_BASE: &str = "https://openrouter.ai/api/v1";

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/providers/openrouter/providers", post(for_form))
        .route("/providers/{id}/openrouter/providers", post(for_saved))
}

#[derive(Debug, Default, Deserialize)]
struct Params {
    /// `author/slug`: also list the providers serving this model.
    #[serde(default)]
    model: Option<String>,
}

/// A provider OpenRouter can route to.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RouteProvider {
    pub slug: String,
    pub name: String,
}

/// One provider serving the asked model.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ModelEndpoint {
    pub provider_name: String,
    /// The slug `provider.order` / `only` / `ignore` take (e.g. `deepinfra/fp8`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quantization: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Candidates {
    pub providers: Vec<RouteProvider>,
    /// Empty without a model, or when its listing failed (the editor still has `providers`).
    pub endpoints: Vec<ModelEndpoint>,
}

/// The saved provider's candidates (an optional body overrides unsaved fields like the URL).
async fn for_saved(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Query(p): Query<Params>,
    body: Bytes,
) -> Result<Json<Candidates>, ApiError> {
    let input: ProviderInput = crate::routes::optional_body(&body)?;
    let rec = input.apply(&m.registry().config.get_provider(&id).await?)?;
    candidates(&rec, p.model.as_deref()).await.map(Json)
}

/// The candidates of an unsaved provider form.
async fn for_form(
    Query(p): Query<Params>,
    Json(mut input): Json<ProviderInput>,
) -> Result<Json<Candidates>, ApiError> {
    if input.name.as_deref().is_none_or(|n| n.trim().is_empty()) {
        input.name = Some("unsaved".into());
    }
    let rec: ProviderRecord = input.create()?;
    candidates(&rec, p.model.as_deref()).await.map(Json)
}

/// The OpenRouter API root of a provider; other vendors are refused (their host is not
/// OpenRouter's).
pub fn base_of(rec: &ProviderRecord) -> Result<String, ApiError> {
    if rec.vendor != Vendor::Openrouter {
        return Err(ApiError::BadRequest(
            "routing candidates are only listed for OpenRouter providers".into(),
        ));
    }
    let base = rec
        .base_url
        .as_deref()
        .map(str::trim)
        .filter(|b| !b.is_empty())
        .unwrap_or(DEFAULT_BASE);
    Ok(base.trim_end_matches('/').to_string())
}

/// `author/slug` (a `:variant` suffix allowed), else `None`.
pub fn model_path(model: &str) -> Option<String> {
    let (author, slug) = model.trim().split_once('/')?;
    let ok = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'))
    };
    (ok(author) && ok(slug)).then(|| format!("{author}/{}", slug.split(':').next().unwrap_or(slug)))
}

async fn candidates(rec: &ProviderRecord, model: Option<&str>) -> Result<Candidates, ApiError> {
    let base = base_of(rec)?;
    let http = crate::registry::http_client(rec.defaults.timeout_secs.min(30))?;
    let providers = parse_providers(&fetch(&http, &format!("{base}/providers")).await?);
    let endpoints = match model.and_then(model_path) {
        // The provider list is enough to edit; a model that is not listed only loses the hints.
        Some(path) => match fetch(&http, &format!("{base}/models/{path}/endpoints")).await {
            Ok(v) => parse_endpoints(&v),
            Err(e) => {
                tracing::debug!(model = %path, error = %e, "OpenRouter endpoints not listed");
                Vec::new()
            }
        },
        None => Vec::new(),
    };
    Ok(Candidates {
        providers,
        endpoints,
    })
}

fn cache() -> &'static Mutex<HashMap<String, (Instant, Value)>> {
    static CACHE: OnceLock<Mutex<HashMap<String, (Instant, Value)>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// GETs a JSON listing, from the cache when it is fresh.
async fn fetch(http: &reqwest::Client, url: &str) -> Result<Value, ApiError> {
    if let Some((at, v)) = cache().lock().unwrap_or_else(|e| e.into_inner()).get(url)
        && at.elapsed() < CACHE_FOR
    {
        return Ok(v.clone());
    }
    let bad = |e: String| ApiError::BadGateway(format!("OpenRouter: {e}"));
    let resp = http
        .get(url)
        .header("accept", "application/json")
        .send()
        .await
        .map_err(|e| bad(e.to_string()))?;
    if !resp.status().is_success() {
        return Err(bad(format!("HTTP {} for {url}", resp.status())));
    }
    let v: Value = resp.json().await.map_err(|e| bad(e.to_string()))?;
    let mut c = cache().lock().unwrap_or_else(|e| e.into_inner());
    c.retain(|_, (at, _)| at.elapsed() < CACHE_FOR);
    c.insert(url.to_string(), (Instant::now(), v.clone()));
    Ok(v)
}

/// `{data: [{slug, name}]}`, sorted by name.
pub fn parse_providers(v: &Value) -> Vec<RouteProvider> {
    let mut out: Vec<RouteProvider> = v["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| {
            let slug = p["slug"].as_str()?.trim().to_string();
            let name = p["name"].as_str().unwrap_or(&slug).trim().to_string();
            (!slug.is_empty()).then_some(RouteProvider { slug, name })
        })
        .collect();
    out.sort_by_key(|p| p.name.to_lowercase());
    out.dedup_by(|a, b| a.slug == b.slug);
    out
}

/// `{data: {endpoints: [{provider_name, tag, quantization}]}}`.
pub fn parse_endpoints(v: &Value) -> Vec<ModelEndpoint> {
    let text = |e: &Value, k: &str| {
        e[k].as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "unknown")
            .map(str::to_string)
    };
    v["data"]["endpoints"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| {
            Some(ModelEndpoint {
                provider_name: text(e, "provider_name")?,
                tag: text(e, "tag"),
                quantization: text(e, "quantization"),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn listings_parse_and_models_are_checked() {
        let p = parse_providers(&json!({ "data": [
            { "slug": "together", "name": "Together" },
            { "slug": "deepinfra", "name": "DeepInfra" },
            { "name": "no slug" },
            { "slug": "together", "name": "Together" },
        ]}));
        assert_eq!(
            p.iter().map(|p| p.slug.as_str()).collect::<Vec<_>>(),
            ["deepinfra", "together"]
        );
        let e = parse_endpoints(&json!({ "data": { "endpoints": [
            { "provider_name": "DeepInfra", "tag": "deepinfra/fp8", "quantization": "fp8" },
            { "provider_name": "Lambda", "quantization": "unknown" },
            { "tag": "x" },
        ]}}));
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].tag.as_deref(), Some("deepinfra/fp8"));
        assert_eq!(e[1].quantization, None);
        assert_eq!(
            model_path("meta-llama/llama-3.1-70b-instruct:free").as_deref(),
            Some("meta-llama/llama-3.1-70b-instruct")
        );
        for bad in ["gpt-4o", "a/b/c", "../x/y", "a/", " /b"] {
            assert_eq!(model_path(bad), None, "{bad}");
        }
    }
}
