//! Stands in for the classifier in builds without the `local-reviewer` feature.

use std::path::PathBuf;

use async_trait::async_trait;

use super::default_model_dir;
use crate::{ApprovalReviewRequest, ReviewVerdict, ToolApprovalReviewer};

pub struct OnnxLocalReviewer {
    _model_dir: PathBuf,
}

impl OnnxLocalReviewer {
    pub fn new(model_dir: Option<PathBuf>) -> Self {
        Self {
            _model_dir: model_dir.unwrap_or_else(default_model_dir),
        }
    }

    pub fn with_thresholds(self, _allow: Option<f32>, _deny: Option<f32>) -> Self {
        self
    }

    pub fn clone_with_thresholds(&self, _allow: Option<f32>, _deny: Option<f32>) -> Self {
        Self {
            _model_dir: self._model_dir.clone(),
        }
    }

    pub async fn reload(&self) -> Result<(), String> {
        Err("local-reviewer feature is not enabled in this build".into())
    }
}

#[async_trait]
impl ToolApprovalReviewer for OnnxLocalReviewer {
    async fn review(&self, _req: &ApprovalReviewRequest) -> Result<ReviewVerdict, String> {
        Ok(ReviewVerdict::Ask {
            reason: "local_onnx reviewer requires `--features local-reviewer`".into(),
        })
    }
}
