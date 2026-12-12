//! REST API for managing persistent tool approval rules, dry-run evaluation, and optional
//! `ToolApprovalReviewer` configuration.

use std::sync::Arc;

use axum::Router;
use axum::extract::{Json, Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, patch, post};
use oort_storage::approval_rules::{
    ApprovalMatchType, ApprovalReviewerKind, ApprovalReviewerSettings, ApprovalRule,
    ApprovalRuleAction, ApprovalRuleScope, NewApprovalRule, PatchApprovalRule,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::api::ApiError;
use crate::approval::ReviewerFactory;
use crate::approval_reviewer::{ApprovalReviewRequest, ReviewVerdict};
use crate::approval_rules::{
    StaticEvalOutcome, evaluate_rules, extract_target, suggest_rule_pattern, validate_rule_pattern,
};
use crate::manager::SessionManager;

type AppState = Arc<SessionManager>;
type ApiResult<T> = Result<Json<T>, ApiError>;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/approval-rules", get(list_rules).post(create_rule))
        .route("/approval-rules/evaluate", post(evaluate_dry_run))
        .route(
            "/approval-rules/{id}",
            patch(patch_rule).delete(delete_rule),
        )
        .route(
            "/approval-reviewer",
            get(get_reviewer_settings).put(save_reviewer_settings),
        )
        .route(
            "/approval-rules/reviewer/status",
            get(get_local_reviewer_status),
        )
        .route(
            "/approval-rules/reviewer/download",
            post(download_local_reviewer),
        )
        .route(
            "/approval-rules/reviewer/reload",
            post(reload_local_reviewer),
        )
}

#[derive(Deserialize, Default)]
struct ListRulesQuery {
    workspace: Option<String>,
}

async fn list_rules(
    State(m): State<AppState>,
    Query(q): Query<ListRulesQuery>,
) -> ApiResult<Vec<ApprovalRule>> {
    let rules = m
        .registry()
        .approval_rules
        .list_approval_rules(q.workspace.as_deref())
        .await?;
    Ok(Json(rules))
}

#[derive(Deserialize)]
pub struct CreateApprovalRuleRequest {
    pub scope: ApprovalRuleScope,
    #[serde(default)]
    pub workspace_root: Option<String>,
    pub tool_name: String,
    pub match_type: ApprovalMatchType,
    pub pattern: String,
    pub action: ApprovalRuleAction,
    #[serde(default)]
    pub note: Option<String>,
}

async fn create_rule(
    State(m): State<AppState>,
    Json(req): Json<CreateApprovalRuleRequest>,
) -> Result<(StatusCode, Json<ApprovalRule>), ApiError> {
    if req.scope == ApprovalRuleScope::Session {
        return Err(ApiError::BadRequest(
            "session-scoped rules are ephemeral; use global or workspace".into(),
        ));
    }
    if req.tool_name.trim().is_empty() {
        return Err(ApiError::BadRequest("tool_name cannot be empty".into()));
    }
    if req.scope == ApprovalRuleScope::Workspace
        && req
            .workspace_root
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .is_empty()
    {
        return Err(ApiError::BadRequest(
            "workspace_root is required for workspace rules".into(),
        ));
    }
    validate_rule_pattern(req.match_type, &req.pattern).map_err(ApiError::BadRequest)?;

    let created = m
        .registry()
        .approval_rules
        .create_approval_rule(NewApprovalRule {
            scope: req.scope,
            workspace_root: req.workspace_root,
            tool_name: req.tool_name,
            match_type: req.match_type,
            pattern: req.pattern,
            action: req.action,
            note: req.note,
        })
        .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

#[derive(Deserialize, Default)]
pub struct PatchApprovalRuleRequest {
    pub scope: Option<ApprovalRuleScope>,
    pub workspace_root: Option<Option<String>>,
    pub tool_name: Option<String>,
    pub match_type: Option<ApprovalMatchType>,
    pub pattern: Option<String>,
    pub action: Option<ApprovalRuleAction>,
    pub note: Option<Option<String>>,
}

async fn patch_rule(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<PatchApprovalRuleRequest>,
) -> ApiResult<ApprovalRule> {
    let existing = m
        .registry()
        .approval_rules
        .get_approval_rule(&id)
        .await?
        .ok_or_else(|| ApiError::NotFound(format!("approval rule `{id}` not found")))?;

    if req.scope == Some(ApprovalRuleScope::Session) {
        return Err(ApiError::BadRequest(
            "cannot change persisted rule scope to session".into(),
        ));
    }
    if let Some(tool) = &req.tool_name
        && tool.trim().is_empty()
    {
        return Err(ApiError::BadRequest("tool_name cannot be empty".into()));
    }
    let next_mt = req.match_type.unwrap_or(existing.match_type);
    let next_pat = req.pattern.as_deref().unwrap_or(&existing.pattern);
    validate_rule_pattern(next_mt, next_pat).map_err(ApiError::BadRequest)?;

    let updated = m
        .registry()
        .approval_rules
        .update_approval_rule(
            &id,
            PatchApprovalRule {
                scope: req.scope,
                workspace_root: req.workspace_root,
                tool_name: req.tool_name,
                match_type: req.match_type,
                pattern: req.pattern,
                action: req.action,
                note: req.note,
            },
        )
        .await?
        .ok_or_else(|| ApiError::NotFound(format!("approval rule `{id}` not found")))?;
    Ok(Json(updated))
}

async fn delete_rule(
    State(m): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let deleted = m
        .registry()
        .approval_rules
        .delete_approval_rule(&id)
        .await?;
    if !deleted {
        return Err(ApiError::NotFound(format!(
            "approval rule `{id}` not found"
        )));
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct EvaluateApprovalRequest {
    pub tool_name: String,
    #[serde(default)]
    pub args: Value,
    #[serde(default)]
    pub workspace_root: Option<String>,
    /// When true, also runs the configured `ToolApprovalReviewer` if static rules do not match.
    #[serde(default)]
    pub include_reviewer: bool,
}

#[derive(Serialize)]
pub struct EvaluateApprovalResponse {
    /// `"allow"`, `"deny"`, or `"ask"`.
    pub decision: String,
    /// `"invariant"`, `"rule"`, `"reviewer"`, or `"fallback"`.
    pub source: String,
    pub target: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matched_rule_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reviewer_verdict: Option<ReviewVerdict>,
    pub suggested_match_type: ApprovalMatchType,
    pub suggested_pattern: String,
}

async fn evaluate_dry_run(
    State(m): State<AppState>,
    Json(req): Json<EvaluateApprovalRequest>,
) -> ApiResult<EvaluateApprovalResponse> {
    let tool_name = req.tool_name.trim();
    if tool_name.is_empty() {
        return Err(ApiError::BadRequest("tool_name cannot be empty".into()));
    }
    let (suggested_match_type, suggested_pattern) =
        suggest_rule_pattern(tool_name, &req.args, req.workspace_root.as_deref());

    if tool_name == oort_tools::ASK_USER
        || tool_name == oort_tools::PROPOSE_PLAN
        || (oort_tools::ALWAYS_ASK.contains(&tool_name) && tool_name != "run_command")
    {
        return Ok(Json(EvaluateApprovalResponse {
            decision: "ask".into(),
            source: "invariant".into(),
            target: extract_target(tool_name, &req.args, req.workspace_root.as_deref()),
            matched_rule_id: None,
            reason: Some(format!("`{tool_name}` always requires human interaction")),
            reviewer_verdict: None,
            suggested_match_type,
            suggested_pattern,
        }));
    }

    let rules = m
        .registry()
        .approval_rules
        .list_approval_rules(req.workspace_root.as_deref())
        .await?;
    let outcome = evaluate_rules(
        tool_name,
        &req.args,
        req.workspace_root.as_deref(),
        &[],
        &rules,
    );

    let (target, fallback_reason) = match outcome {
        StaticEvalOutcome::Deny {
            target,
            matched_rule_id,
            reason,
            ..
        } => {
            return Ok(Json(EvaluateApprovalResponse {
                decision: "deny".into(),
                source: "rule".into(),
                target,
                matched_rule_id: Some(matched_rule_id),
                reason: Some(reason),
                reviewer_verdict: None,
                suggested_match_type,
                suggested_pattern,
            }));
        }
        StaticEvalOutcome::Allow {
            target,
            matched_rule_ids,
            scope,
        } => {
            return Ok(Json(EvaluateApprovalResponse {
                decision: "allow".into(),
                source: "rule".into(),
                target,
                matched_rule_id: matched_rule_ids.into_iter().next(),
                reason: Some(format!("matched {} allow rule", scope.as_str())),
                reviewer_verdict: None,
                suggested_match_type,
                suggested_pattern,
            }));
        }
        StaticEvalOutcome::BypassedAllow { target, reason } => (target, Some(reason)),
        StaticEvalOutcome::NoMatch { target } => (target, None),
    };

    if req.include_reviewer {
        let settings = m
            .registry()
            .approval_rules
            .get_approval_reviewer_settings()
            .await?;
        if settings.enabled && settings.kind != ApprovalReviewerKind::Disabled {
            let args_preview = serde_json::to_string(&req.args).unwrap_or_default();
            if args_preview.len() > settings.max_arg_bytes {
                return Ok(Json(EvaluateApprovalResponse {
                    decision: "ask".into(),
                    source: "reviewer".into(),
                    target,
                    matched_rule_id: None,
                    reason: Some(format!(
                        "arguments ({} bytes) exceed reviewer cap ({} bytes)",
                        args_preview.len(),
                        settings.max_arg_bytes
                    )),
                    reviewer_verdict: None,
                    suggested_match_type,
                    suggested_pattern,
                }));
            }
            match m.registry().build_reviewer(&settings, None, None).await {
                Ok(reviewer) => {
                    let review_req = ApprovalReviewRequest {
                        session_id: "dry-run".into(),
                        workspace_root: req.workspace_root.clone(),
                        tool_name: tool_name.to_string(),
                        arguments_preview: args_preview,
                        read_only_hint: false,
                    };
                    match reviewer.review(&review_req).await {
                        Ok(verdict) => {
                            return Ok(Json(EvaluateApprovalResponse {
                                decision: verdict.as_str().to_string(),
                                source: "reviewer".into(),
                                target,
                                matched_rule_id: None,
                                reason: Some(verdict.reason().to_string()),
                                reviewer_verdict: Some(verdict),
                                suggested_match_type,
                                suggested_pattern,
                            }));
                        }
                        Err(e) => {
                            return Ok(Json(EvaluateApprovalResponse {
                                decision: "ask".into(),
                                source: "reviewer".into(),
                                target,
                                matched_rule_id: None,
                                reason: Some(format!("reviewer failed (fail-safe ask): {e}")),
                                reviewer_verdict: None,
                                suggested_match_type,
                                suggested_pattern,
                            }));
                        }
                    }
                }
                Err(e) => {
                    return Ok(Json(EvaluateApprovalResponse {
                        decision: "ask".into(),
                        source: "reviewer".into(),
                        target,
                        matched_rule_id: None,
                        reason: Some(format!("reviewer unavailable (fail-safe ask): {e}")),
                        reviewer_verdict: None,
                        suggested_match_type,
                        suggested_pattern,
                    }));
                }
            }
        }
    }

    Ok(Json(EvaluateApprovalResponse {
        decision: "ask".into(),
        source: "fallback".into(),
        target,
        matched_rule_id: None,
        reason: fallback_reason.or_else(|| Some("no matching rule; prompts user".into())),
        reviewer_verdict: None,
        suggested_match_type,
        suggested_pattern,
    }))
}

async fn get_reviewer_settings(State(m): State<AppState>) -> ApiResult<ApprovalReviewerSettings> {
    let settings = m
        .registry()
        .approval_rules
        .get_approval_reviewer_settings()
        .await?;
    Ok(Json(settings))
}

#[derive(Deserialize)]
pub struct SaveReviewerSettingsRequest {
    pub enabled: bool,
    pub kind: ApprovalReviewerKind,
    #[serde(default)]
    pub provider_id: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub endpoint_url: Option<String>,
    #[serde(default = "default_max_arg_bytes")]
    pub max_arg_bytes: usize,
    #[serde(default)]
    pub allow_threshold: Option<f32>,
    #[serde(default)]
    pub deny_threshold: Option<f32>,
}

fn default_max_arg_bytes() -> usize {
    oort_storage::approval_rules::DEFAULT_REVIEWER_MAX_ARG_BYTES
}

async fn save_reviewer_settings(
    State(m): State<AppState>,
    Json(req): Json<SaveReviewerSettingsRequest>,
) -> ApiResult<ApprovalReviewerSettings> {
    if req.max_arg_bytes < 256 || req.max_arg_bytes > 65_536 {
        return Err(ApiError::BadRequest(
            "max_arg_bytes must be between 256 and 65536".into(),
        ));
    }
    if let Some(t) = req.allow_threshold
        && !(0.50..=0.999).contains(&t)
    {
        return Err(ApiError::BadRequest(
            "allow_threshold must be between 0.50 and 0.999".into(),
        ));
    }
    if let Some(t) = req.deny_threshold
        && !(0.50..=0.999).contains(&t)
    {
        return Err(ApiError::BadRequest(
            "deny_threshold must be between 0.50 and 0.999".into(),
        ));
    }
    let saved = m
        .registry()
        .approval_rules
        .save_approval_reviewer_settings(ApprovalReviewerSettings {
            enabled: req.enabled,
            kind: req.kind,
            provider_id: req.provider_id,
            model: req.model,
            endpoint_url: req.endpoint_url,
            max_arg_bytes: req.max_arg_bytes,
            allow_threshold: req.allow_threshold,
            deny_threshold: req.deny_threshold,
            updated_at: None,
        })
        .await?;
    Ok(Json(saved))
}

#[derive(Serialize)]
pub struct LocalReviewerStatusResponse {
    pub feature_enabled: bool,
    pub installed: bool,
    pub model_dir: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub manifest: Option<crate::local_reviewer::ReviewerManifest>,
    pub feedback_pending_count: i64,
}

async fn get_local_reviewer_status(
    State(m): State<AppState>,
) -> ApiResult<LocalReviewerStatusResponse> {
    let reg = m.registry();
    let settings = reg.approval_rules.get_approval_reviewer_settings().await?;
    let dir = crate::local_reviewer::effective_model_dir(
        settings.endpoint_url.as_deref(),
        reg.reviewer_model_dir.as_deref(),
    );
    let installed = dir.join("model.int8.onnx").exists()
        && dir.join("tokenizer.json").exists()
        && dir.join("manifest.json").exists();
    let manifest = if installed {
        crate::local_reviewer::read_manifest(&dir).ok()
    } else {
        None
    };
    let feedback_pending_count = reg
        .approval_rules
        .count_untrained_approval_feedback()
        .await
        .unwrap_or(0);
    Ok(Json(LocalReviewerStatusResponse {
        feature_enabled: cfg!(feature = "local-reviewer"),
        installed,
        model_dir: dir.display().to_string(),
        manifest,
        feedback_pending_count,
    }))
}

#[derive(Deserialize, Default)]
pub struct LocalReviewerPathRequest {
    #[serde(default)]
    pub model_dir: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
}

#[derive(Serialize)]
pub struct LocalReviewerActionResponse {
    pub ok: bool,
    pub model_dir: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub manifest: Option<crate::local_reviewer::ReviewerManifest>,
}

async fn download_local_reviewer(
    State(m): State<AppState>,
    Json(req): Json<LocalReviewerPathRequest>,
) -> ApiResult<LocalReviewerActionResponse> {
    if let Some(ref raw_url) = req.url {
        crate::local_reviewer::validate_model_download_url(raw_url)
            .map_err(ApiError::BadRequest)?;
    }
    let reg = m.registry();
    let settings = reg.approval_rules.get_approval_reviewer_settings().await?;
    let dir = req
        .model_dir
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            crate::local_reviewer::effective_model_dir(
                settings.endpoint_url.as_deref(),
                reg.reviewer_model_dir.as_deref(),
            )
        });
    let manifest = crate::local_reviewer::download_default_model(&dir, req.url.as_deref())
        .await
        .map_err(ApiError::Internal)?;
    let _ = reg.reload_local_reviewer(Some(dir.clone())).await;
    Ok(Json(LocalReviewerActionResponse {
        ok: true,
        model_dir: dir.display().to_string(),
        manifest: Some(manifest),
    }))
}

async fn reload_local_reviewer(
    State(m): State<AppState>,
    req: Option<Json<LocalReviewerPathRequest>>,
) -> ApiResult<LocalReviewerActionResponse> {
    let model_dir = req
        .and_then(|Json(r)| r.model_dir)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(std::path::PathBuf::from);
    let dir = m
        .registry()
        .reload_local_reviewer(model_dir)
        .await
        .map_err(ApiError::BadRequest)?;
    let manifest = crate::local_reviewer::read_manifest(&dir).ok();
    Ok(Json(LocalReviewerActionResponse {
        ok: true,
        model_dir: dir.display().to_string(),
        manifest,
    }))
}
