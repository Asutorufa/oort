//! Inference with ONNX Runtime.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ort::session::Session;
use ort::value::Tensor;
use tokenizers::Tokenizer;

use super::dylib::{ORT_DYLIB_NAME, ensure_ort_dylib, resolve_ort_dylib};

use super::{
    DEFAULT_ALLOW_MAX_DENY, DEFAULT_HEAD_LEN, ReviewerManifest, apply_confidence_gating,
    default_model_dir, serialize_canonical_request, softmax_with_temperature, truncate_head_tail,
};
use crate::{ApprovalReviewRequest, ReviewVerdict, ToolApprovalReviewer};

fn ort_environment(model_dir: &Path) -> Result<ort::environment::Environment, String> {
    static ENV: Mutex<Option<ort::environment::Environment>> = Mutex::new(None);
    let mut guard = ENV
        .lock()
        .map_err(|_| "ort environment mutex poisoned".to_string())?;
    if let Some(ref env) = *guard {
        return Ok(env.clone());
    }
    let dylib = resolve_ort_dylib(model_dir);
    let env = ort::init_from(&dylib)
        .map_err(|e| {
            format!(
                "failed to load ONNX Runtime library `{}` (set ORT_DYLIB_PATH or place {ORT_DYLIB_NAME} in {}): {e}",
                dylib.display(),
                model_dir.display()
            )
        })?
        .with_name("oort-local-reviewer")
        .build()
        .map_err(|e| format!("ort environment init error: {e}"))?;
    *guard = Some(env.clone());
    Ok(env)
}

pub struct LoadedReviewer {
    session: Mutex<Session>,
    tokenizer: Tokenizer,
    pub manifest: ReviewerManifest,
}

impl LoadedReviewer {
    pub fn load_from_dir(dir: &Path) -> Result<Self, String> {
        let manifest_path = dir.join("manifest.json");
        let tokenizer_path = dir.join("tokenizer.json");
        let onnx_path = dir.join("model.int8.onnx");

        let manifest_raw = std::fs::read_to_string(&manifest_path)
            .map_err(|e| format!("failed to read {}: {e}", manifest_path.display()))?;
        let manifest: ReviewerManifest = serde_json::from_str(&manifest_raw)
            .map_err(|e| format!("failed to parse {}: {e}", manifest_path.display()))?;

        let tokenizer = Tokenizer::from_file(&tokenizer_path)
            .map_err(|e| format!("failed to load {}: {e}", tokenizer_path.display()))?;

        let env = ort_environment(dir)?;
        let session = Session::builder(&env)
            .map_err(|e| format!("ort session builder error: {e}"))?
            .with_intra_threads(2)
            .map_err(|e| format!("ort intra_threads error: {e}"))?
            .commit_from_file(&onnx_path)
            .map_err(|e| format!("failed to load {}: {e}", onnx_path.display()))?;

        Ok(Self {
            session: Mutex::new(session),
            tokenizer,
            manifest,
        })
    }

    pub fn predict_probs(
        &self,
        req: &ApprovalReviewRequest,
    ) -> Result<(Vec<i64>, [f32; 3]), String> {
        let text = serialize_canonical_request(req);
        let encoding = self
            .tokenizer
            .encode(text, true)
            .map_err(|e| format!("tokenizer encode error: {e}"))?;

        let raw_ids: Vec<i64> = encoding.get_ids().iter().map(|&id| id as i64).collect();
        let raw_mask: Vec<i64> = encoding
            .get_attention_mask()
            .iter()
            .map(|&m| m as i64)
            .collect();

        let max_seq_len = self.manifest.max_seq_len.max(1);
        let (input_ids, attention_mask) =
            truncate_head_tail(&raw_ids, &raw_mask, max_seq_len, DEFAULT_HEAD_LEN);
        let seq_len = input_ids.len();

        let ids_tensor = Tensor::from_array(([1usize, seq_len], input_ids.clone()))
            .map_err(|e| format!("input_ids tensor error: {e}"))?;
        let mask_tensor = Tensor::from_array(([1usize, seq_len], attention_mask))
            .map_err(|e| format!("attention_mask tensor error: {e}"))?;

        let mut session = self
            .session
            .lock()
            .map_err(|_| "onnx session mutex poisoned".to_string())?;
        let outputs = session
            .run(ort::inputs![
                "input_ids" => ids_tensor,
                "attention_mask" => mask_tensor
            ])
            .map_err(|e| format!("onnx inference error: {e}"))?;

        let (_shape, logits_slice) = outputs["logits"]
            .try_extract_tensor::<f32>()
            .map_err(|e| format!("failed to extract logits tensor: {e}"))?;
        if logits_slice.len() < 3 {
            return Err(format!("expected 3 logits, got {}", logits_slice.len()));
        }
        let probs = softmax_with_temperature(
            [logits_slice[0], logits_slice[1], logits_slice[2]],
            self.manifest.temperature,
        );
        Ok((input_ids, probs))
    }
}

pub struct OnnxLocalReviewer {
    model_dir: PathBuf,
    loaded: Arc<tokio::sync::RwLock<Option<Arc<LoadedReviewer>>>>,
    allow_threshold: Option<f32>,
    deny_threshold: Option<f32>,
}

impl OnnxLocalReviewer {
    pub fn new(model_dir: Option<PathBuf>) -> Self {
        Self {
            model_dir: model_dir.unwrap_or_else(default_model_dir),
            loaded: Arc::new(tokio::sync::RwLock::new(None)),
            allow_threshold: None,
            deny_threshold: None,
        }
    }

    pub fn with_thresholds(mut self, allow: Option<f32>, deny: Option<f32>) -> Self {
        self.allow_threshold = allow;
        self.deny_threshold = deny;
        self
    }

    /// Returns a lightweight handle sharing the underlying loaded model cache with custom thresholds.
    pub fn clone_with_thresholds(&self, allow: Option<f32>, deny: Option<f32>) -> Self {
        Self {
            model_dir: self.model_dir.clone(),
            loaded: Arc::clone(&self.loaded),
            allow_threshold: allow,
            deny_threshold: deny,
        }
    }

    pub async fn ensure_loaded(&self) -> Result<Arc<LoadedReviewer>, String> {
        {
            let guard = self.loaded.read().await;
            if let Some(ref existing) = *guard {
                return Ok(Arc::clone(existing));
            }
        }
        ensure_ort_dylib(&self.model_dir).await?;
        let dir = self.model_dir.clone();
        let loaded = tokio::task::spawn_blocking(move || LoadedReviewer::load_from_dir(&dir))
            .await
            .map_err(|e| format!("onnx load task panicked: {e}"))??;
        let arc = Arc::new(loaded);
        let mut guard = self.loaded.write().await;
        *guard = Some(Arc::clone(&arc));
        Ok(arc)
    }

    pub async fn reload(&self) -> Result<(), String> {
        ensure_ort_dylib(&self.model_dir).await?;
        let dir = self.model_dir.clone();
        let loaded = tokio::task::spawn_blocking(move || LoadedReviewer::load_from_dir(&dir))
            .await
            .map_err(|e| format!("onnx reload task panicked: {e}"))??;
        let mut guard = self.loaded.write().await;
        *guard = Some(Arc::new(loaded));
        Ok(())
    }
}

#[async_trait]
impl ToolApprovalReviewer for OnnxLocalReviewer {
    async fn review(&self, req: &ApprovalReviewRequest) -> Result<ReviewVerdict, String> {
        let loaded = match self.ensure_loaded().await {
            Ok(l) => l,
            Err(err) => {
                tracing::warn!(error = %err, "OnnxLocalReviewer unavailable, failing safe to ask");
                return Ok(ReviewVerdict::Ask {
                    reason: format!("local onnx unavailable: {err}"),
                });
            }
        };
        let allow_t = self
            .allow_threshold
            .unwrap_or(loaded.manifest.default_thresholds.allow);
        let deny_t = self
            .deny_threshold
            .unwrap_or(loaded.manifest.default_thresholds.deny);
        let req_cloned = req.clone();
        let (_ids, probs) = tokio::task::spawn_blocking(move || loaded.predict_probs(&req_cloned))
            .await
            .map_err(|e| format!("onnx inference task panicked: {e}"))??;
        Ok(apply_confidence_gating(
            probs,
            allow_t,
            DEFAULT_ALLOW_MAX_DENY,
            deny_t,
        ))
    }
}
