//! The vendor and model catalog ([`oort_catalog`]) of the running server: keeping it up to date,
//! and what the provider editor reads from it.

use std::sync::Arc;

use axum::Router;
use axum::extract::{Json, Path, Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use oort_agent::{ProviderKind, ProviderRecord};
use oort_catalog::overlay::{CatalogVendor, Protocol, provider_id};
use serde::{Deserialize, Serialize};

use crate::api::ApiError;
use crate::manager::SessionManager;

mod model_info;
mod sync;

pub use sync::{CatalogSync, DEFAULT_URL, SyncStatus, default_dir};

type AppState = Arc<SessionManager>;

/// The context window of sessions whose model and provider do not say otherwise. Also the most a
/// session gets by itself: a larger one compacts later and costs more, so it is the user's choice.
const DEFAULT_CONTEXT_WINDOW: u64 = 200_000;

pub fn default_context_window(provider: &ProviderRecord, model: &str) -> u64 {
    let id = provider_id(provider.vendor_id(), provider.base_url.as_deref());
    oort_catalog::current()
        .limit(id, model)
        .and_then(|l| l.context)
        .filter(|c| *c >= 1024)
        .map_or(DEFAULT_CONTEXT_WINDOW, |c| c.min(DEFAULT_CONTEXT_WINDOW))
}

/// The endpoint to save with a provider that names a vendor of the catalog but no URL. Looked up
/// only then: a later catalog must not be able to send the key elsewhere.
pub(crate) fn base_url(catalog_id: &str) -> Option<String> {
    let catalog = oort_catalog::current();
    let vendors = catalog.vendors();
    let vendor = vendors.iter().find(|v| v.provider.id == catalog_id)?;
    Some(vendor.base_url.to_string())
}

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/catalog/vendors", get(vendors))
        .route("/catalog/vendors/{id}/logo", get(logo))
        .route("/catalog/models", get(models))
        .route("/catalog/refresh", post(refresh))
        .route("/providers/model-info", post(model_info::for_form))
        .route(
            "/providers/{id}/model-info",
            get(model_info::saved).post(model_info::for_edit),
        )
}

#[derive(Debug, Serialize)]
struct VendorView {
    id: String,
    name: String,
    base_url: String,
    /// The recommended one first.
    kinds: Vec<ProviderKind>,
    /// Environment variable its key is usually kept in.
    env: Option<String>,
    doc: Option<String>,
    default_model: Option<String>,
}

impl From<&CatalogVendor<'_>> for VendorView {
    fn from(v: &CatalogVendor<'_>) -> Self {
        let kind = |p: &Protocol| match p {
            Protocol::OpenaiResponses => ProviderKind::Openai,
            Protocol::OpenaiChat => ProviderKind::OpenaiCompatible,
            Protocol::Anthropic => ProviderKind::Anthropic,
            Protocol::Gemini => ProviderKind::Gemini,
        };
        // Links are opened in the user's browser.
        let web = |url: &String| url.starts_with("https://");
        Self {
            id: v.provider.id.clone(),
            name: v.provider.name.clone(),
            base_url: v.base_url.to_string(),
            kinds: v.protocols.iter().map(kind).collect(),
            env: v.provider.env.first().cloned(),
            doc: v.provider.doc.clone().filter(web),
            default_model: v.provider.suggested_model().map(|m| m.id.clone()),
        }
    }
}

#[derive(Debug, Serialize)]
struct VendorsView {
    vendors: Vec<VendorView>,
    #[serde(flatten)]
    status: SyncStatus,
}

/// The vendors beyond the built-in ones.
async fn vendors(State(m): State<AppState>) -> Json<VendorsView> {
    Json(view(&m).await)
}

async fn view(m: &SessionManager) -> VendorsView {
    let catalog = oort_catalog::current();
    VendorsView {
        vendors: catalog.vendors().iter().map(Into::into).collect(),
        status: m.registry().catalog.status().await,
    }
}

async fn refresh(State(m): State<AppState>) -> Result<Json<VendorsView>, ApiError> {
    let sync = &m.registry().catalog;
    sync.refresh()
        .await
        .map_err(|e| ApiError::BadGateway(format!("models.dev: {e}")))?;
    Ok(Json(view(&m).await))
}

#[derive(Debug, Deserialize)]
struct ModelsQuery {
    vendor: String,
    /// Tells the regions of a vendor apart.
    #[serde(default)]
    base_url: Option<String>,
}

#[derive(Debug, Serialize)]
struct ModelView {
    id: String,
    name: String,
    context_window: Option<u64>,
    max_output_tokens: Option<u64>,
}

/// What the catalog knows about a vendor's models. The vendor's own list stays the one to choose
/// from; this only describes it, and stands in when there is none.
async fn models(Query(q): Query<ModelsQuery>) -> Json<Vec<ModelView>> {
    let catalog = oort_catalog::current();
    let provider =
        provider_id(&q.vendor, q.base_url.as_deref()).and_then(|id| catalog.provider(id));
    let models = provider.into_iter().flat_map(|p| p.models.values());
    Json(
        models
            .map(|m| ModelView {
                id: m.id.clone(),
                name: m.name.clone(),
                context_window: m.limit.context.filter(|n| *n > 0),
                max_output_tokens: m.limit.output.filter(|n| *n > 0),
            })
            .collect(),
    )
}

async fn logo(State(m): State<AppState>, Path(id): Path<String>) -> Result<Response, ApiError> {
    let known = oort_catalog::current().provider(&id).is_some();
    let svg = match known {
        true => m.registry().catalog.logo(&id).await,
        false => None,
    }
    .ok_or_else(|| ApiError::NotFound(format!("no logo of `{id}`")))?;
    Ok((
        [
            (header::CONTENT_TYPE, "image/svg+xml"),
            (header::CACHE_CONTROL, "private, max-age=86400"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            // Someone else's SVG: opened by itself it must not run anything.
            (
                header::CONTENT_SECURITY_POLICY,
                "default-src 'none'; style-src 'unsafe-inline'; sandbox",
            ),
        ],
        svg,
    )
        .into_response())
}
