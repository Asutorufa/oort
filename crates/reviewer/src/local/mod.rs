//! Local ~0.02B-0.03B ONNX safety classifier (`OnnxLocalReviewer`) for zero-token tool approval.
//!
//! Canonical serialization, path normalization, head+tail truncation, and confidence-threshold
//! gating are always compiled so unit tests can verify Python/Rust parity even without the
//! `local-reviewer` Cargo feature. Actual ONNX Runtime (`ort`) and `tokenizers` inference is
//! gated behind `#[cfg(feature = "local-reviewer")]`.

use serde::{Deserialize, Serialize};

mod bundle;
#[cfg(feature = "local-reviewer")]
mod dylib;
mod gating;
#[cfg(feature = "local-reviewer")]
mod onnx;
mod serialize;
#[cfg(not(feature = "local-reviewer"))]
mod stub;
#[cfg(test)]
mod tests;

pub use bundle::{
    DEFAULT_MODEL_DOWNLOAD_URL, default_model_dir, download_default_model, effective_model_dir,
    read_manifest, sha256_file_hex, validate_model_download_url,
};
pub use gating::{apply_confidence_gating, softmax_with_temperature, truncate_head_tail};
#[cfg(feature = "local-reviewer")]
pub use onnx::{LoadedReviewer, OnnxLocalReviewer};
pub use serialize::{infer_target_scope, normalize_text_paths, serialize_canonical_request};
#[cfg(not(feature = "local-reviewer"))]
pub use stub::OnnxLocalReviewer;

pub const DEFAULT_ALLOW_THRESHOLD: f32 = 0.96;
pub const DEFAULT_ALLOW_MAX_DENY: f32 = 0.01;
pub const DEFAULT_DENY_THRESHOLD: f32 = 0.90;
pub const DEFAULT_MAX_SEQ_LEN: usize = 512;
pub const DEFAULT_HEAD_LEN: usize = 384;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThresholdDefaults {
    pub allow: f32,
    pub deny: f32,
}

impl Default for ThresholdDefaults {
    fn default() -> Self {
        Self {
            allow: DEFAULT_ALLOW_THRESHOLD,
            deny: DEFAULT_DENY_THRESHOLD,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewerManifest {
    pub schema_version: u32,
    pub model_id: String,
    pub max_seq_len: usize,
    pub temperature: f32,
    pub labels: Vec<String>,
    #[serde(default)]
    pub default_thresholds: ThresholdDefaults,
    #[serde(default)]
    pub sha256: String,
}
