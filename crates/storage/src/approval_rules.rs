//! Persistent tool approval rules and optional reviewer settings.

use std::path::{Component, Path, PathBuf};

use async_trait::async_trait;
use chrono::{DateTime, SecondsFormat, Utc};
use oort_agent::StoreError;
use serde::{Deserialize, Serialize};
use sqlx::Row;

use crate::{SqliteSessionStore, backend, now_ms};

/// Scope of an approval rule. `Session` rules are ephemeral in-memory only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalRuleScope {
    Global,
    Workspace,
    Session,
}

impl ApprovalRuleScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Workspace => "workspace",
            Self::Session => "session",
        }
    }

    pub fn parse(s: &str) -> Result<Self, StoreError> {
        match s {
            "global" => Ok(Self::Global),
            "workspace" => Ok(Self::Workspace),
            "session" => Ok(Self::Session),
            _ => Err(StoreError::Corrupt(format!(
                "unknown approval rule scope {s:?}"
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalMatchType {
    Prefix,
    Glob,
    Regex,
    Exact,
}

impl ApprovalMatchType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Prefix => "prefix",
            Self::Glob => "glob",
            Self::Regex => "regex",
            Self::Exact => "exact",
        }
    }

    pub fn parse(s: &str) -> Result<Self, StoreError> {
        match s {
            "prefix" => Ok(Self::Prefix),
            "glob" => Ok(Self::Glob),
            "regex" => Ok(Self::Regex),
            "exact" => Ok(Self::Exact),
            _ => Err(StoreError::Corrupt(format!(
                "unknown approval match_type {s:?}"
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalRuleAction {
    Allow,
    Deny,
}

impl ApprovalRuleAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Deny => "deny",
        }
    }

    pub fn parse(s: &str) -> Result<Self, StoreError> {
        match s {
            "allow" => Ok(Self::Allow),
            "deny" => Ok(Self::Deny),
            _ => Err(StoreError::Corrupt(format!(
                "unknown approval action {s:?}"
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalRule {
    pub id: String,
    pub scope: ApprovalRuleScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_root: Option<String>,
    pub tool_name: String,
    pub match_type: ApprovalMatchType,
    pub pattern: String,
    pub action: ApprovalRuleAction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub hit_count: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used_at: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewApprovalRule {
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

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchApprovalRule {
    pub scope: Option<ApprovalRuleScope>,
    pub workspace_root: Option<Option<String>>,
    pub tool_name: Option<String>,
    pub match_type: Option<ApprovalMatchType>,
    pub pattern: Option<String>,
    pub action: Option<ApprovalRuleAction>,
    pub note: Option<Option<String>>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalReviewerKind {
    #[default]
    Disabled,
    ChatModel,
    Systemone,
    Webhook,
    LocalOnnx,
}

impl ApprovalReviewerKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::ChatModel => "chat_model",
            Self::Systemone => "systemone",
            Self::Webhook => "webhook",
            Self::LocalOnnx => "local_onnx",
        }
    }

    pub fn parse(s: &str) -> Result<Self, StoreError> {
        match s {
            "disabled" => Ok(Self::Disabled),
            "chat_model" => Ok(Self::ChatModel),
            "systemone" => Ok(Self::Systemone),
            "webhook" => Ok(Self::Webhook),
            "local_onnx" => Ok(Self::LocalOnnx),
            _ => Err(StoreError::Corrupt(format!(
                "unknown approval reviewer kind {s:?}"
            ))),
        }
    }
}

pub const DEFAULT_REVIEWER_MAX_ARG_BYTES: usize = 4096;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApprovalReviewerSettings {
    pub enabled: bool,
    pub kind: ApprovalReviewerKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint_url: Option<String>,
    pub max_arg_bytes: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_threshold: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deny_threshold: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
}

impl Default for ApprovalReviewerSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            kind: ApprovalReviewerKind::Disabled,
            provider_id: None,
            model: None,
            endpoint_url: None,
            max_arg_bytes: DEFAULT_REVIEWER_MAX_ARG_BYTES,
            allow_threshold: None,
            deny_threshold: None,
            updated_at: None,
        }
    }
}

/// Normalizes a workspace root path lexically so `/a/b/` and `/a/b/.` match identically.
pub fn normalize_workspace_root(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let path = Path::new(trimmed);
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(comp.as_os_str());
                }
            }
            _ => out.push(comp.as_os_str()),
        }
    }
    let s = out.to_string_lossy().replace('\\', "/");
    if s.len() > 1 {
        s.trim_end_matches('/').to_string()
    } else {
        s
    }
}

fn now_rfc3339() -> String {
    let dt = DateTime::<Utc>::from_timestamp_millis(now_ms()).unwrap_or_default();
    dt.to_rfc3339_opts(SecondsFormat::Millis, true)
}

#[async_trait]
pub trait ApprovalRuleStore: Send + Sync {
    /// Lists approval rules. When `workspace_root` is `Some(ws)`, returns global rules plus
    /// workspace rules matching the normalized `ws`. When `None`, returns all stored rules.
    async fn list_approval_rules(
        &self,
        workspace_root: Option<&str>,
    ) -> Result<Vec<ApprovalRule>, StoreError>;

    async fn get_approval_rule(&self, id: &str) -> Result<Option<ApprovalRule>, StoreError>;

    async fn create_approval_rule(
        &self,
        input: NewApprovalRule,
    ) -> Result<ApprovalRule, StoreError>;

    async fn update_approval_rule(
        &self,
        id: &str,
        patch: PatchApprovalRule,
    ) -> Result<Option<ApprovalRule>, StoreError>;

    async fn delete_approval_rule(&self, id: &str) -> Result<bool, StoreError>;

    async fn record_approval_rule_hit(&self, id: &str) -> Result<(), StoreError>;

    async fn get_approval_reviewer_settings(&self) -> Result<ApprovalReviewerSettings, StoreError>;

    async fn save_approval_reviewer_settings(
        &self,
        settings: ApprovalReviewerSettings,
    ) -> Result<ApprovalReviewerSettings, StoreError>;

    async fn record_approval_feedback(
        &self,
        feedback: NewApprovalFeedback,
    ) -> Result<(), StoreError>;

    async fn count_untrained_approval_feedback(&self) -> Result<i64, StoreError>;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewApprovalFeedback {
    pub normalized_input: String,
    pub skeleton_hash: String,
    pub local_pred: String,
    pub local_prob_allow: f32,
    pub local_prob_deny: f32,
    pub source: String,
    pub final_label: String,
    pub sample_weight: f32,
}

fn row_to_rule(r: &sqlx::sqlite::SqliteRow) -> Result<ApprovalRule, StoreError> {
    Ok(ApprovalRule {
        id: r.get("id"),
        scope: ApprovalRuleScope::parse(r.get::<&str, _>("scope"))?,
        workspace_root: r.get("workspace_root"),
        tool_name: r.get("tool_name"),
        match_type: ApprovalMatchType::parse(r.get::<&str, _>("match_type"))?,
        pattern: r.get("pattern"),
        action: ApprovalRuleAction::parse(r.get::<&str, _>("action"))?,
        note: r.get("note"),
        hit_count: r.get("hit_count"),
        last_used_at: r.get("last_used_at"),
        created_at: r.get("created_at"),
    })
}

#[async_trait]
impl ApprovalRuleStore for SqliteSessionStore {
    async fn list_approval_rules(
        &self,
        workspace_root: Option<&str>,
    ) -> Result<Vec<ApprovalRule>, StoreError> {
        let rows = match workspace_root
            .map(normalize_workspace_root)
            .filter(|s| !s.is_empty())
        {
            Some(ws) => sqlx::query(
                "SELECT id, scope, workspace_root, tool_name, match_type, pattern, action, \
                            note, hit_count, last_used_at, created_at \
                     FROM approval_rules \
                     WHERE scope = 'global' OR (scope = 'workspace' AND workspace_root = ?) \
                     ORDER BY created_at ASC, id ASC",
            )
            .bind(ws)
            .fetch_all(&self.read_pool)
            .await
            .map_err(backend)?,
            None => sqlx::query(
                "SELECT id, scope, workspace_root, tool_name, match_type, pattern, action, \
                            note, hit_count, last_used_at, created_at \
                     FROM approval_rules \
                     ORDER BY created_at ASC, id ASC",
            )
            .fetch_all(&self.read_pool)
            .await
            .map_err(backend)?,
        };
        rows.iter().map(row_to_rule).collect()
    }

    async fn get_approval_rule(&self, id: &str) -> Result<Option<ApprovalRule>, StoreError> {
        let row = sqlx::query(
            "SELECT id, scope, workspace_root, tool_name, match_type, pattern, action, \
                    note, hit_count, last_used_at, created_at \
             FROM approval_rules WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(&self.read_pool)
        .await
        .map_err(backend)?;
        row.as_ref().map(row_to_rule).transpose()
    }

    async fn create_approval_rule(
        &self,
        input: NewApprovalRule,
    ) -> Result<ApprovalRule, StoreError> {
        if input.scope == ApprovalRuleScope::Session {
            return Err(StoreError::Corrupt(
                "session-scoped rules are ephemeral and cannot be stored in SQLite".into(),
            ));
        }
        let workspace_root = match input.scope {
            ApprovalRuleScope::Global => None,
            ApprovalRuleScope::Workspace => {
                let ws = input
                    .workspace_root
                    .as_deref()
                    .map(normalize_workspace_root)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        StoreError::Corrupt("workspace_root is required for workspace rules".into())
                    })?;
                Some(ws)
            }
            ApprovalRuleScope::Session => unreachable!(),
        };
        let id = uuid::Uuid::now_v7().to_string();
        let created_at = now_rfc3339();
        let note = input
            .note
            .map(|n| n.trim().to_string())
            .filter(|n| !n.is_empty());

        self.run_write("create_approval_rule", || async {
            sqlx::query(
                "INSERT INTO approval_rules \
             (id, scope, workspace_root, tool_name, match_type, pattern, action, note, hit_count, last_used_at, created_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, 0, NULL, ?)",
            )
            .bind(&id)
            .bind(input.scope.as_str())
            .bind(&workspace_root)
            .bind(input.tool_name.trim())
            .bind(input.match_type.as_str())
            .bind(&input.pattern)
            .bind(input.action.as_str())
            .bind(&note)
            .bind(&created_at)
            .execute(&self.write_pool)
            .await
            .map_err(backend)
        })
        .await?;

        Ok(ApprovalRule {
            id,
            scope: input.scope,
            workspace_root,
            tool_name: input.tool_name.trim().to_string(),
            match_type: input.match_type,
            pattern: input.pattern,
            action: input.action,
            note,
            hit_count: 0,
            last_used_at: None,
            created_at,
        })
    }

    async fn update_approval_rule(
        &self,
        id: &str,
        patch: PatchApprovalRule,
    ) -> Result<Option<ApprovalRule>, StoreError> {
        let Some(mut rule) = self.get_approval_rule(id).await? else {
            return Ok(None);
        };
        if let Some(scope) = patch.scope {
            if scope == ApprovalRuleScope::Session {
                return Err(StoreError::Corrupt(
                    "cannot change persisted rule scope to session".into(),
                ));
            }
            rule.scope = scope;
        }
        if let Some(ws_opt) = patch.workspace_root {
            rule.workspace_root = ws_opt
                .as_deref()
                .map(normalize_workspace_root)
                .filter(|s| !s.is_empty());
        }
        if rule.scope == ApprovalRuleScope::Global {
            rule.workspace_root = None;
        } else if rule.workspace_root.is_none() {
            return Err(StoreError::Corrupt(
                "workspace_root is required for workspace rules".into(),
            ));
        }
        if let Some(tool_name) = patch.tool_name {
            rule.tool_name = tool_name.trim().to_string();
        }
        if let Some(match_type) = patch.match_type {
            rule.match_type = match_type;
        }
        if let Some(pattern) = patch.pattern {
            rule.pattern = pattern;
        }
        if let Some(action) = patch.action {
            rule.action = action;
        }
        if let Some(note_opt) = patch.note {
            rule.note = note_opt
                .map(|n| n.trim().to_string())
                .filter(|n| !n.is_empty());
        }

        self.run_write("update_approval_rule", || async {
            sqlx::query(
                "UPDATE approval_rules \
             SET scope = ?, workspace_root = ?, tool_name = ?, match_type = ?, pattern = ?, action = ?, note = ? \
             WHERE id = ?",
            )
            .bind(rule.scope.as_str())
            .bind(&rule.workspace_root)
            .bind(&rule.tool_name)
            .bind(rule.match_type.as_str())
            .bind(&rule.pattern)
            .bind(rule.action.as_str())
            .bind(&rule.note)
            .bind(&rule.id)
            .execute(&self.write_pool)
            .await
            .map_err(backend)
        })
        .await?;

        Ok(Some(rule))
    }

    async fn delete_approval_rule(&self, id: &str) -> Result<bool, StoreError> {
        let res = self
            .run_write("delete_approval_rule", || async {
                sqlx::query("DELETE FROM approval_rules WHERE id = ?")
                    .bind(id)
                    .execute(&self.write_pool)
                    .await
                    .map_err(backend)
            })
            .await?;
        Ok(res.rows_affected() > 0)
    }

    async fn record_approval_rule_hit(&self, id: &str) -> Result<(), StoreError> {
        let now = now_rfc3339();
        self.run_write("record_approval_rule_hit", || async {
            sqlx::query(
                "UPDATE approval_rules SET hit_count = hit_count + 1, last_used_at = ? WHERE id = ?",
            )
            .bind(&now)
            .bind(id)
            .execute(&self.write_pool)
            .await
            .map_err(backend)
        })
        .await?;
        Ok(())
    }

    async fn get_approval_reviewer_settings(&self) -> Result<ApprovalReviewerSettings, StoreError> {
        let row = sqlx::query(
            "SELECT enabled, kind, provider_id, model, endpoint_url, max_arg_bytes, allow_threshold, deny_threshold, updated_at \
             FROM approval_reviewer_settings WHERE id = 1",
        )
        .fetch_optional(&self.read_pool)
        .await
        .map_err(backend)?;
        let Some(r) = row else {
            return Ok(ApprovalReviewerSettings::default());
        };
        Ok(ApprovalReviewerSettings {
            enabled: r.get::<i64, _>("enabled") != 0,
            kind: ApprovalReviewerKind::parse(r.get::<&str, _>("kind"))?,
            provider_id: r.get("provider_id"),
            model: r.get("model"),
            endpoint_url: r.get("endpoint_url"),
            max_arg_bytes: r.get::<i64, _>("max_arg_bytes").max(256) as usize,
            allow_threshold: r.get::<Option<f64>, _>("allow_threshold").map(|v| v as f32),
            deny_threshold: r.get::<Option<f64>, _>("deny_threshold").map(|v| v as f32),
            updated_at: r.get("updated_at"),
        })
    }

    async fn save_approval_reviewer_settings(
        &self,
        mut settings: ApprovalReviewerSettings,
    ) -> Result<ApprovalReviewerSettings, StoreError> {
        if settings.kind == ApprovalReviewerKind::Disabled {
            settings.enabled = false;
        }
        if settings.max_arg_bytes == 0 {
            settings.max_arg_bytes = DEFAULT_REVIEWER_MAX_ARG_BYTES;
        }
        settings.provider_id = settings
            .provider_id
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        settings.model = settings
            .model
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        settings.endpoint_url = settings
            .endpoint_url
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let updated_at = now_rfc3339();
        settings.updated_at = Some(updated_at.clone());

        self.run_write("save_approval_reviewer_settings", || async {
            sqlx::query(
                "UPDATE approval_reviewer_settings \
             SET enabled = ?, kind = ?, provider_id = ?, model = ?, endpoint_url = ?, max_arg_bytes = ?, allow_threshold = ?, deny_threshold = ?, updated_at = ? \
             WHERE id = 1",
            )
            .bind(if settings.enabled { 1_i64 } else { 0_i64 })
            .bind(settings.kind.as_str())
            .bind(&settings.provider_id)
            .bind(&settings.model)
            .bind(&settings.endpoint_url)
            .bind(settings.max_arg_bytes as i64)
            .bind(settings.allow_threshold.map(f64::from))
            .bind(settings.deny_threshold.map(f64::from))
            .bind(&updated_at)
            .execute(&self.write_pool)
            .await
            .map_err(backend)
        })
        .await?;

        Ok(settings)
    }

    async fn record_approval_feedback(
        &self,
        feedback: NewApprovalFeedback,
    ) -> Result<(), StoreError> {
        let id = uuid::Uuid::now_v7().to_string();
        let now = now_rfc3339();
        self.run_write("record_approval_feedback", || async {
            sqlx::query(
                "INSERT INTO approval_feedback \
             (id, normalized_input, skeleton_hash, local_pred, local_prob_allow, local_prob_deny, source, final_label, sample_weight, created_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(&id)
            .bind(&feedback.normalized_input)
            .bind(&feedback.skeleton_hash)
            .bind(&feedback.local_pred)
            .bind(f64::from(feedback.local_prob_allow))
            .bind(f64::from(feedback.local_prob_deny))
            .bind(&feedback.source)
            .bind(&feedback.final_label)
            .bind(f64::from(feedback.sample_weight))
            .bind(&now)
            .execute(&self.write_pool)
            .await
            .map_err(backend)
        })
        .await?;
        Ok(())
    }

    async fn count_untrained_approval_feedback(&self) -> Result<i64, StoreError> {
        let row = sqlx::query(
            "SELECT COUNT(*) AS cnt FROM approval_feedback WHERE trained_in_version IS NULL",
        )
        .fetch_one(&self.read_pool)
        .await
        .map_err(backend)?;
        Ok(row.get::<i64, _>("cnt"))
    }
}
