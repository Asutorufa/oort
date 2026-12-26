//! What a model of a provider takes: its thinking levels and its limits.

use std::collections::BTreeMap;

use axum::body::Bytes;
use axum::extract::{Json, Path, Query, State};
use oort_agent::{ProviderRecord, ReasoningEffort as Effort};
use oort_catalog::overlay::provider_id;
use oort_llm::{ThinkingOptions, ThinkingSent};
use serde::{Deserialize, Serialize};

use super::AppState;
use crate::api::ApiError;
use crate::config_api::ProviderInput;
use crate::registry::Registry;

const EFFORTS: [Effort; 7] = [
    Effort::Off,
    Effort::Minimal,
    Effort::Low,
    Effort::Medium,
    Effort::High,
    Effort::XHigh,
    Effort::Max,
];

/// Saved when thinking is turned on for a model without levels, so that a model with levels does
/// something sensible with it later.
const ON: Effort = Effort::Medium;

#[derive(Debug, Deserialize)]
pub(super) struct Params {
    model: String,
}

#[derive(Debug, Serialize)]
pub(super) struct ModelInfo {
    context_window: Option<u64>,
    max_output_tokens: Option<u64>,
    supports_vision: Option<bool>,
    thinking: Thinking,
}

#[derive(Debug, PartialEq, Serialize)]
struct Thinking {
    /// What to offer beside `default`; empty when there is nothing to choose.
    options: Vec<Effort>,
    /// The one level in `options` means "on".
    switch: bool,
    /// What is sent instead of a setting saved for another model. Always one of `options`, or
    /// `default` when nothing is sent.
    sent: BTreeMap<&'static str, Effort>,
}

impl Thinking {
    fn new(options: Option<&ThinkingOptions>) -> Self {
        let Some(o) = options else {
            return Self {
                options: EFFORTS.to_vec(),
                switch: false,
                sent: EFFORTS.map(|e| (e.as_str(), e)).into(),
            };
        };
        let mut offered = Vec::new();
        offered.extend(o.off.then_some(Effort::Off));
        offered.extend(o.levels.iter().map(|l| Effort::from(*l)));
        offered.extend(o.switch.then_some(ON));
        let sent = |e: Effort| match o.sent(e.thinking().and_then(|t| t.effort)) {
            ThinkingSent::Default => Effort::Default,
            ThinkingSent::Off => Effort::Off,
            ThinkingSent::On => ON,
            ThinkingSent::Level(l) => l.into(),
        };
        Self {
            options: offered,
            switch: o.switch,
            sent: EFFORTS.map(|e| (e.as_str(), sent(e))).into(),
        }
    }
}

fn info(rec: &ProviderRecord, model: &str) -> Result<Json<ModelInfo>, ApiError> {
    let id = provider_id(rec.vendor_id(), rec.base_url.as_deref());
    let catalog = oort_catalog::current();
    let limit = catalog.limit(id, model).unwrap_or_default();
    let supports_vision = catalog.supports_vision(id, model);
    let known = |n: Option<u64>| n.filter(|n| *n > 0);
    Ok(Json(ModelInfo {
        context_window: known(limit.context),
        max_output_tokens: known(limit.output),
        supports_vision,
        thinking: Thinking::new(Registry::thinking_options(rec, model)?.as_ref()),
    }))
}

pub(super) async fn saved(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Query(p): Query<Params>,
) -> Result<Json<ModelInfo>, ApiError> {
    info(&m.registry().config.get_provider(&id).await?, &p.model)
}

/// With the unsaved changes of the provider's form.
pub(super) async fn for_edit(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Query(p): Query<Params>,
    body: Bytes,
) -> Result<Json<ModelInfo>, ApiError> {
    let input: ProviderInput = crate::routes::optional_body(&body)?;
    let rec = input.apply(&m.registry().config.get_provider(&id).await?)?;
    info(&rec, &p.model)
}

pub(super) async fn for_form(
    Query(p): Query<Params>,
    Json(mut input): Json<ProviderInput>,
) -> Result<Json<ModelInfo>, ApiError> {
    if input.name.as_deref().is_none_or(|n| n.trim().is_empty()) {
        input.name = Some("unsaved".into());
    }
    info(&input.create()?, &p.model)
}
