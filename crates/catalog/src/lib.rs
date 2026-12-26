//! Vendors, models and prices from [models.dev](https://models.dev), with what Oort adds.
//!
//! The base catalog is models.dev's `api.json`, always replaced as a whole: the server installs a
//! newer one with [`install`], and until then the snapshot in this crate is used. What Oort knows
//! beyond it (its own vendor names, endpoints models.dev leaves out) is in [`overlay`] and never
//! changes the base.
//!
//! This is advice, not a gate: a model that is not listed must keep working.

use std::collections::BTreeMap;
use std::io::Read;
use std::sync::{Arc, PoisonError, RwLock};

use serde::Deserialize;

mod lookup;
pub mod overlay;
mod thinking;

pub use lookup::is_variant_of;
pub use thinking::{Level, ThinkingSupport};

static BUNDLED: &[u8] = include_bytes!("../data/models-dev.json.gz");
static CURRENT: RwLock<Option<Arc<Catalog>>> = RwLock::new(None);

#[derive(Debug, thiserror::Error)]
pub enum CatalogError {
    #[error("not a models.dev catalog: {0}")]
    Json(#[from] serde_json::Error),
    #[error("cannot read the catalog: {0}")]
    Io(#[from] std::io::Error),
    #[error("the catalog has no provider `{0}`")]
    Incomplete(&'static str),
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Provider {
    pub id: String,
    pub name: String,
    /// Endpoint. Missing when the provider's SDK package hardcodes it.
    #[serde(default)]
    pub api: Option<String>,
    /// The AI SDK package, which is how models.dev names the wire protocol.
    #[serde(default)]
    pub npm: Option<String>,
    /// Environment variables of the API key.
    #[serde(default)]
    pub env: Vec<String>,
    #[serde(default)]
    pub doc: Option<String>,
    #[serde(default)]
    pub models: BTreeMap<String, Model>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Model {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub reasoning: bool,
    /// Missing: nothing is known about them.
    #[serde(default)]
    pub reasoning_options: Option<Vec<thinking::ReasoningOption>>,
    #[serde(default)]
    pub limit: Limit,
    #[serde(default)]
    pub cost: Option<Cost>,
    #[serde(default)]
    pub tool_call: bool,
    #[serde(default)]
    pub modalities: Option<Modalities>,
    /// `alpha`, `beta` or `deprecated`.
    #[serde(default)]
    pub status: Option<String>,
    /// `YYYY-MM-DD`, or a part of it.
    #[serde(default)]
    pub release_date: String,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Modalities {
    #[serde(default)]
    pub input: Vec<String>,
    #[serde(default)]
    pub output: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
pub struct Limit {
    #[serde(default)]
    pub context: Option<u64>,
    #[serde(default)]
    pub output: Option<u64>,
}

/// List prices in USD per million tokens. Those of a longer context (`tiers`) are not modelled.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct Cost {
    pub input: f64,
    pub output: f64,
    #[serde(default)]
    pub cache_read: Option<f64>,
    #[serde(default)]
    pub cache_write: Option<f64>,
}

#[derive(Debug, Default)]
pub struct Catalog {
    providers: BTreeMap<String, Provider>,
}

impl Catalog {
    /// Reads an `api.json`. Providers that cannot be read are left out, so that one odd entry does
    /// not cost the others; without the largest ones it is not taken for a catalog.
    pub fn parse(json: &[u8]) -> Result<Self, CatalogError> {
        let providers = match serde_json::from_slice(json) {
            Ok(all) => all,
            Err(first) => {
                let raw: BTreeMap<String, serde_json::Value> = serde_json::from_slice(json)?;
                tracing::warn!(error = %first, "unreadable entries in the models.dev catalog");
                raw.into_iter()
                    .filter_map(|(id, p)| Some((id, serde_json::from_value(p).ok()?)))
                    .collect()
            }
        };
        let catalog = Self { providers };
        for id in ["anthropic", "google", "openai"] {
            if catalog.provider(id).is_none_or(|p| p.models.is_empty()) {
                return Err(CatalogError::Incomplete(id));
            }
        }
        Ok(catalog)
    }

    /// The snapshot in this crate.
    pub fn bundled() -> Result<Self, CatalogError> {
        let mut json = Vec::new();
        flate2::read::GzDecoder::new(BUNDLED).read_to_end(&mut json)?;
        Self::parse(&json)
    }

    /// By models.dev id.
    pub fn provider(&self, id: &str) -> Option<&Provider> {
        self.providers.get(id)
    }

    pub fn providers(&self) -> impl Iterator<Item = &Provider> {
        self.providers.values()
    }
}

/// The catalog in use.
pub fn current() -> Arc<Catalog> {
    if let Some(c) = &*CURRENT.read().unwrap_or_else(PoisonError::into_inner) {
        return c.clone();
    }
    let mut slot = CURRENT.write().unwrap_or_else(PoisonError::into_inner);
    slot.get_or_insert_with(|| {
        Arc::new(Catalog::bundled().unwrap_or_else(|e| {
            tracing::error!(error = %e, "the bundled model catalog is unusable");
            Catalog::default()
        }))
    })
    .clone()
}

/// Replaces the catalog in use.
pub fn install(catalog: Catalog) {
    *CURRENT.write().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(catalog));
}

#[cfg(test)]
mod tests;
