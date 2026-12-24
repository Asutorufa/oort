use std::sync::Arc;
use std::time::Instant;

use async_trait::async_trait;
use oort_agent::{ModelClient, ProviderKind, ProviderRecord, RetryingModel};
use oort_llm::{
    AnthropicClient, ChatRequest, ClientIdentity, GeminiClient, LlmClient, Message, OpenAIClient,
    OpenAIResponsesClient, ProviderOptions, RoutedClient, Vendor,
};
use oort_storage::analytics::CallPurpose;
use oort_storage::approval_rules::{ApprovalReviewerKind, ApprovalReviewerSettings};

use super::*;
use crate::api::ApiError;
use crate::approval::ReviewerFactory;
use crate::attachments::AttachmentModel;
use crate::config::SessionConfig;
use crate::metering::{Meter, MeteredModel};
use crate::mock_model::MockModel;
use oort_reviewer::{ChatModelReviewer, JudgementApiReviewer, NoopReviewer, ToolApprovalReviewer};

impl Registry {
    /// Validates that a client can be built (keys resolve, headers are valid) without calling it.
    pub fn check_provider(rec: &ProviderRecord, model: &str) -> Result<(), ApiError> {
        Self::build(rec, model).map(|_| ())
    }

    pub(super) fn build(rec: &ProviderRecord, model: &str) -> Result<Built, ApiError> {
        let key = rec
            .api_key
            .as_deref()
            .filter(|k| !k.is_empty())
            .map(secret::resolve)
            .transpose()
            .map_err(secret_err)?;
        let need_key = || {
            key.clone().ok_or_else(|| {
                ApiError::BadRequest(format!("provider `{}` has no API key", rec.name))
            })
        };
        let headers = secret::resolve_map(&rec.extra_headers).map_err(secret_err)?;
        let base = rec
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|b| !b.is_empty());
        let base = match base {
            Some(b) => Some(b),
            None => vendor_base_url(rec)?,
        };
        let header_err = |e: oort_llm::Error| ApiError::BadRequest(format!("extra header: {e}"));
        let http = http_client(rec.defaults.timeout_secs)?;
        let identity = ClientIdentity {
            app_name: Some("Oort".into()),
            app_url: Some("https://github.com/Asutorufa/oort".into()),
            ..Default::default()
        };
        let mut options = ProviderOptions::default();
        options.identity = identity;
        options.catalog_id = rec.catalog_id.clone();
        macro_rules! configure {
            ($client:expr) => {{
                let mut c = $client
                    .with_http_client(http.clone())
                    .with_vendor(rec.vendor)
                    .with_options(options.clone())
                    .with_extra_body(rec.extra_body.clone());
                if let Some(b) = base {
                    c = c.with_base_url(b);
                }
                for (k, v) in &headers {
                    c = c.with_header(k, v).map_err(header_err)?;
                }
                c
            }};
        }
        Ok(match rec.kind {
            ProviderKind::Mock => Built::Mock,
            ProviderKind::Openai => llm(configure!(OpenAIResponsesClient::new(need_key()?, model))),
            ProviderKind::OpenaiCompatible => {
                if base.is_none() {
                    return Err(ApiError::BadRequest(
                        "openai_compatible providers need a base_url".into(),
                    ));
                }
                let key = key.clone().unwrap_or_default();
                if matches!(
                    rec.vendor,
                    Vendor::OpencodeZen | Vendor::OpencodeGo | Vendor::CommandCode
                ) {
                    // These serve different models over different protocols.
                    let mut c = RoutedClient::new(rec.vendor, key, model)
                        .with_http_client(http.clone())
                        .with_options(options.clone())
                        .with_extra_body(rec.extra_body.clone());
                    if let Some(b) = base {
                        c = c.with_base_url(b);
                    }
                    for (k, v) in &headers {
                        c = c.with_header(k, v).map_err(header_err)?;
                    }
                    llm(c)
                } else {
                    llm(configure!(OpenAIClient::new(key, model)))
                }
            }
            ProviderKind::Anthropic => llm(configure!(AnthropicClient::new(need_key()?, model))),
            ProviderKind::Gemini => llm(configure!(GeminiClient::new(need_key()?, model))),
        })
    }

    pub(super) fn model_from(&self, built: Built) -> Arc<dyn ModelClient> {
        match built {
            Built::Mock => Arc::new(MockModel {
                word_delay: self.mock_word_delay,
            }),
            Built::Llm(p) => Arc::new(RetryingModel::new(
                Arc::new(*p),
                3,
                Duration::from_millis(500),
            )),
        }
    }

    /// Generation defaults of a session's provider (built-in defaults when unknown).
    pub async fn provider_defaults(&self, cfg: &SessionConfig) -> oort_agent::ProviderDefaults {
        self.provider_record(cfg)
            .await
            .map(|p| p.defaults)
            .unwrap_or_default()
    }

    /// Provider record of a session, if it references a configured provider.
    pub async fn provider_record(&self, cfg: &SessionConfig) -> Option<ProviderRecord> {
        match &cfg.provider_id {
            Some(id) => self.config.get_provider(id).await.ok(),
            None => None,
        }
    }

    /// What can be chosen about the thinking of `model`; `None` for the offline provider.
    pub fn thinking_options(
        rec: &ProviderRecord,
        model: &str,
    ) -> Result<Option<oort_llm::ThinkingOptions>, ApiError> {
        // Nothing is sent, so the form can ask before it has a key.
        let rec = ProviderRecord {
            api_key: Some("unused".into()),
            ..rec.clone()
        };
        Ok(match Self::build(&rec, model)? {
            Built::Mock => None,
            Built::Llm(p) => Some(p.thinking_options()),
        })
    }

    /// Model ids the provider offers, sorted (`mock` for the offline provider).
    pub async fn list_models(&self, rec: &ProviderRecord) -> Result<Vec<String>, ApiError> {
        let model = rec.default_model.trim();
        match Self::build(rec, model)? {
            Built::Mock => Ok(vec!["mock".into()]),
            Built::Llm(p) => {
                let mut models: Vec<String> = p
                    .list_models()
                    .await
                    .map_err(|e| ApiError::BadGateway(format!("list models: {e}")))?
                    .into_iter()
                    .map(|m| m.strip_prefix("models/").map(str::to_string).unwrap_or(m))
                    .collect();
                models.sort();
                models.dedup();
                Ok(models)
            }
        }
    }

    /// The automatic retry setting of a session's provider (off when unknown).
    pub async fn auto_retry(&self, cfg: &SessionConfig) -> oort_agent::AutoRetry {
        match &cfg.provider_id {
            Some(id) => self
                .config
                .get_provider(id)
                .await
                .map(|p| p.auto_retry)
                .unwrap_or_default(),
            None => Default::default(),
        }
    }

    /// Whether `id` is a subagent of a private chat, which the ledger cannot find out itself.
    async fn is_private_subagent(&self, id: &str) -> bool {
        if !oort_agent::is_private_session(id) {
            return false;
        }
        match self.private.get() {
            Some(db) => oort_agent::SessionStore::load_state(db.as_ref(), id)
                .await
                .is_ok_and(|s| s.meta.lineage.parent_session_id.is_some()),
            None => false,
        }
    }

    /// Who a session's model calls are booked on.
    pub(super) async fn meter(&self, cfg: &SessionConfig, session_id: &str) -> Meter {
        let record = self.provider_record(cfg).await;
        let (vendor, kind) = match &record {
            Some(p) => (p.vendor_id().to_string(), p.kind),
            // Legacy sessions only know the protocol they were created with.
            None => (
                match cfg.provider.as_str() {
                    "anthropic" => "anthropic",
                    "openai" | "openai_responses" => "openai",
                    "gemini" => "gemini",
                    _ => "custom",
                }
                .to_string(),
                ProviderKind::parse(&cfg.provider).unwrap_or(ProviderKind::Openai),
            ),
        };
        Meter {
            store: self.analytics.clone(),
            session_id: Some(session_id.to_string()),
            is_subagent: self.is_private_subagent(session_id).await,
            provider_id: cfg.provider_id.clone(),
            vendor,
            base_url: record.and_then(|p| p.base_url),
            kind,
            model: cfg.model.clone(),
        }
    }

    /// The model client of a session (current provider record, or env keys for legacy ones),
    /// recording what its calls cost.
    pub async fn session_model(
        &self,
        cfg: &SessionConfig,
        session_id: &str,
        purpose: CallPurpose,
    ) -> Result<Arc<dyn ModelClient>, ApiError> {
        let model = AttachmentModel::wrap(
            self.model_from(self.session_client(cfg).await?),
            self.attachments.clone(),
        );
        // The user's sticker markers gain emoji, label and text on the way out (#45).
        let model = oort_stickers::StickerModel::wrap(model, self.stickers.clone());
        Ok(MeteredModel::wrap(
            model,
            self.meter(cfg, session_id).await,
            purpose,
        ))
    }

    /// A metered client outside any session (sticker tagging): the given enabled provider, or
    /// the first enabled one. Returns the model id used and whether it is the offline mock.
    pub async fn standalone_model(
        &self,
        provider_id: Option<&str>,
        model: Option<&str>,
        purpose: CallPurpose,
    ) -> Result<(Arc<dyn ModelClient>, String, bool), ApiError> {
        let rec = match provider_id.map(str::trim).filter(|s| !s.is_empty()) {
            Some(id) => self.config.get_provider(id).await?,
            None => self
                .config
                .list_providers()
                .await?
                .into_iter()
                .find(|p| p.is_enabled)
                .ok_or_else(|| ApiError::BadRequest("no enabled provider".into()))?,
        };
        if !rec.is_enabled {
            return Err(ApiError::BadRequest(format!(
                "provider `{}` is disabled",
                rec.name
            )));
        }
        let model_id = model
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .unwrap_or(rec.default_model.trim())
            .to_string();
        let built = Self::build(&rec, &model_id)?;
        let mock = matches!(built, Built::Mock);
        let raw: Arc<dyn ModelClient> = match built {
            Built::Llm(p) => Arc::new(*p),
            mock => self.model_from(mock),
        };
        let meter = Meter {
            store: self.analytics.clone(),
            session_id: None,
            is_subagent: false,
            provider_id: Some(rec.id.clone()),
            vendor: rec.vendor_id().to_string(),
            base_url: rec.base_url.clone(),
            kind: rec.kind,
            model: model_id.clone(),
        };
        Ok((MeteredModel::wrap(raw, meter, purpose), model_id, mock))
    }

    /// The client of title requests: one attempt, no retries. `None` for the offline mock,
    /// whose scripted replies are not titles.
    pub async fn title_model(
        &self,
        cfg: &SessionConfig,
        session_id: &str,
    ) -> Result<Option<Arc<dyn ModelClient>>, ApiError> {
        Ok(match self.session_client(cfg).await? {
            Built::Mock => None,
            Built::Llm(p) => Some(MeteredModel::wrap(
                Arc::new(*p),
                self.meter(cfg, session_id).await,
                CallPurpose::Title,
            )),
        })
    }

    /// The client of side asks: one attempt, no retries (someone is watching, and can ask
    /// again). The offline mock answers too, so the feature can be tried without a key.
    pub async fn side_ask_model(
        &self,
        cfg: &SessionConfig,
        session_id: &str,
    ) -> Result<Arc<dyn ModelClient>, ApiError> {
        let model: Arc<dyn ModelClient> = match self.session_client(cfg).await? {
            Built::Llm(p) => Arc::new(*p),
            mock => self.model_from(mock),
        };
        Ok(MeteredModel::wrap(
            model,
            self.meter(cfg, session_id).await,
            CallPurpose::SideAsk,
        ))
    }

    pub(super) async fn session_client(&self, cfg: &SessionConfig) -> Result<Built, ApiError> {
        let built = match &cfg.provider_id {
            Some(id) => {
                let rec = self.config.get_provider(id).await.map_err(|e| match e {
                    oort_agent::StoreError::NotFound(_) => {
                        ApiError::Conflict(format!("provider {id} of this session was deleted"))
                    }
                    other => other.into(),
                })?;
                if !rec.is_enabled {
                    return Err(ApiError::Conflict(format!(
                        "provider `{}` is disabled",
                        rec.name
                    )));
                }
                Self::build(&rec, &cfg.model)?
            }
            None => legacy_client(&cfg.provider, &cfg.model)?,
        };
        Ok(built)
    }

    /// Connectivity test: `list_models` (free), plus a 1-token chat when `ping` is set.
    pub async fn test_provider(&self, rec: &ProviderRecord, ping: bool) -> ProviderTest {
        let started = Instant::now();
        let model = Some(rec.default_model.trim().to_string()).filter(|m| !m.is_empty());
        let fail = |error: String, started: Instant| ProviderTest {
            ok: false,
            latency_ms: started.elapsed().as_millis() as u64,
            model_checked: model.clone(),
            model_found: None,
            models: vec![],
            error: Some(error),
        };
        let built = match Self::build(rec, model.as_deref().unwrap_or_default()) {
            Ok(b) => b,
            Err(e) => return fail(e.to_string(), started),
        };
        let client = match built {
            Built::Mock => {
                return ProviderTest {
                    ok: true,
                    latency_ms: started.elapsed().as_millis() as u64,
                    model_found: model.as_ref().map(|m| m == "mock"),
                    model_checked: model,
                    models: vec!["mock".into()],
                    error: None,
                };
            }
            Built::Llm(p) => *p,
        };
        let models = match client.list_models().await {
            Ok(mut m) => {
                m.sort();
                m
            }
            Err(e) => return fail(format!("list models: {e}"), started),
        };
        let model_found = model.as_ref().map(|m| {
            models
                .iter()
                .any(|x| x == m || x.strip_prefix("models/") == Some(m.as_str()))
        });
        if ping {
            let Some(m) = &model else {
                return fail("ping needs a default model".into(), started);
            };
            let mut req = ChatRequest::new(vec![Message::user("ping")]).with_model(m);
            req.max_tokens = Some(1);
            if let Err(e) = client.chat(req).await {
                return ProviderTest {
                    models,
                    model_found,
                    ..fail(format!("ping: {e}"), started)
                };
            }
        }
        ProviderTest {
            ok: true,
            latency_ms: started.elapsed().as_millis() as u64,
            model_checked: model,
            model_found,
            models,
            error: None,
        }
    }
}
/// Pre-workbench sessions: kinds as they were then, keys from `*_API_KEY` / `*_BASE_URL`.
fn legacy_client(provider: &str, model: &str) -> Result<Built, ApiError> {
    let key = |name: &str| {
        std::env::var(name)
            .map_err(|_| ApiError::BadRequest(format!("{name} is not set on the server")))
    };
    let base = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    macro_rules! with_base {
        ($c:expr, $var:literal) => {{
            let mut c = $c;
            if let Some(b) = base($var) {
                c = c.with_base_url(b);
            }
            c
        }};
    }
    Ok(match provider {
        "mock" => Built::Mock,
        "anthropic" => llm(with_base!(
            AnthropicClient::new(key("ANTHROPIC_API_KEY")?, model),
            "ANTHROPIC_BASE_URL"
        )),
        "openai" => llm(with_base!(
            OpenAIClient::new(key("OPENAI_API_KEY")?, model),
            "OPENAI_BASE_URL"
        )),
        "openai_responses" => llm(with_base!(
            OpenAIResponsesClient::new(key("OPENAI_API_KEY")?, model),
            "OPENAI_BASE_URL"
        )),
        "gemini" => llm(with_base!(
            GeminiClient::new(key("GEMINI_API_KEY")?, model),
            "GEMINI_BASE_URL"
        )),
        other => {
            return Err(ApiError::Internal(format!(
                "unknown legacy provider {other:?}"
            )));
        }
    })
}

#[async_trait]
impl ReviewerFactory for Registry {
    async fn build_reviewer(
        &self,
        settings: &ApprovalReviewerSettings,
        session_id: Option<&str>,
        session_cfg: Option<&SessionConfig>,
    ) -> Result<Arc<dyn ToolApprovalReviewer>, String> {
        if !settings.enabled || settings.kind == ApprovalReviewerKind::Disabled {
            return Ok(Arc::new(NoopReviewer));
        }
        match settings.kind {
            ApprovalReviewerKind::Disabled => Ok(Arc::new(NoopReviewer)),
            ApprovalReviewerKind::Systemone | ApprovalReviewerKind::Webhook => Ok(Arc::new(
                JudgementApiReviewer::new(settings.endpoint_url.clone(), settings.model.clone()),
            )),
            ApprovalReviewerKind::LocalOnnx => Ok(self.get_or_build_local_reviewer(settings)),
            ApprovalReviewerKind::ChatModel => {
                if let Some(provider_id) = settings.provider_id.as_deref().filter(|s| !s.is_empty())
                {
                    let rec = self.config.get_provider(provider_id).await.map_err(|e| {
                        format!("failed to load reviewer provider {provider_id}: {e}")
                    })?;
                    if !rec.is_enabled {
                        return Err(format!("reviewer provider `{}` is disabled", rec.name));
                    }
                    let model_id = settings
                        .model
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&rec.default_model)
                        .to_string();
                    let built = Self::build(&rec, &model_id).map_err(|e| e.to_string())?;
                    let raw_model: Arc<dyn ModelClient> = match built {
                        Built::Llm(p) => Arc::new(*p),
                        mock => self.model_from(mock),
                    };
                    let meter = Meter {
                        store: self.analytics.clone(),
                        session_id: session_id.map(Into::into),
                        is_subagent: match session_id {
                            Some(id) => self.is_private_subagent(id).await,
                            None => false,
                        },
                        provider_id: Some(rec.id.clone()),
                        vendor: rec.vendor_id().to_string(),
                        base_url: rec.base_url.clone(),
                        kind: rec.kind,
                        model: model_id.clone(),
                    };
                    let metered = MeteredModel::wrap(raw_model, meter, CallPurpose::ApprovalReview);
                    Ok(Arc::new(ChatModelReviewer::new(metered, model_id)))
                } else if let Some(cfg) = session_cfg {
                    // Default: reuse the current conversation's provider & model.
                    let model_id = settings
                        .model
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&cfg.model)
                        .to_string();
                    let built = self.session_client(cfg).await.map_err(|e| e.to_string())?;
                    let raw_model: Arc<dyn ModelClient> = match built {
                        Built::Llm(p) => Arc::new(*p),
                        mock => self.model_from(mock),
                    };
                    let mut meter = self.meter(cfg, session_id.unwrap_or_default()).await;
                    meter.model = model_id.clone();
                    let metered = MeteredModel::wrap(raw_model, meter, CallPurpose::ApprovalReview);
                    Ok(Arc::new(ChatModelReviewer::new(metered, model_id)))
                } else {
                    // Dry-run without an active session: pick the first enabled provider if any.
                    let providers = self
                        .config
                        .list_providers()
                        .await
                        .map_err(|e| format!("failed to list providers: {e}"))?;
                    let rec = providers
                        .into_iter()
                        .find(|p| p.is_enabled)
                        .ok_or_else(|| {
                            "no active session or enabled provider available for dry-run review"
                                .to_string()
                        })?;
                    let model_id = settings
                        .model
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&rec.default_model)
                        .to_string();
                    let built = Self::build(&rec, &model_id).map_err(|e| e.to_string())?;
                    let raw_model: Arc<dyn ModelClient> = match built {
                        Built::Llm(p) => Arc::new(*p),
                        mock => self.model_from(mock),
                    };
                    let meter = Meter {
                        store: self.analytics.clone(),
                        session_id: None,
                        is_subagent: false,
                        provider_id: Some(rec.id.clone()),
                        vendor: rec.vendor_id().to_string(),
                        base_url: rec.base_url.clone(),
                        kind: rec.kind,
                        model: model_id.clone(),
                    };
                    let metered = MeteredModel::wrap(raw_model, meter, CallPurpose::ApprovalReview);
                    Ok(Arc::new(ChatModelReviewer::new(metered, model_id)))
                }
            }
        }
    }
}
