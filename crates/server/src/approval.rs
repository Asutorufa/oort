//! Live-updatable tool approval policy, deterministic rules, and optional reviewer pipeline.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::Instant;

use async_trait::async_trait;
use oort_agent::{
    AgentEvent, AgentState, ApprovalPolicyKind, LoopHook, ToolDecision, WaitingInfo, WaitingKind,
};
use oort_llm::ToolCall;
use oort_storage::approval_rules::{
    ApprovalReviewerKind, ApprovalReviewerSettings, ApprovalRule, ApprovalRuleScope,
    ApprovalRuleStore,
};
use tokio::sync::mpsc;

use crate::approval_reviewer::{
    ApprovalReviewRequest, JudgementApiReviewer, NoopReviewer, ReviewVerdict, ToolApprovalReviewer,
};
use crate::approval_rules::{StaticEvalOutcome, evaluate_rules, extract_target};
use crate::config::SessionConfig;

/// Resolves a configured reviewer backend into a `ToolApprovalReviewer` instance.
#[async_trait]
pub trait ReviewerFactory: Send + Sync {
    async fn build_reviewer(
        &self,
        settings: &ApprovalReviewerSettings,
        session_id: Option<&str>,
        session_cfg: Option<&SessionConfig>,
    ) -> Result<Arc<dyn ToolApprovalReviewer>, String>;
}

/// Default factory that returns `NoopReviewer` / `JudgementApiReviewer` (used in tests or when no
/// model registry is attached).
pub struct DefaultReviewerFactory;

#[async_trait]
impl ReviewerFactory for DefaultReviewerFactory {
    async fn build_reviewer(
        &self,
        settings: &ApprovalReviewerSettings,
        _session_id: Option<&str>,
        _session_cfg: Option<&SessionConfig>,
    ) -> Result<Arc<dyn ToolApprovalReviewer>, String> {
        match settings.kind {
            ApprovalReviewerKind::Disabled => Ok(Arc::new(NoopReviewer)),
            ApprovalReviewerKind::Systemone | ApprovalReviewerKind::Webhook => Ok(Arc::new(
                JudgementApiReviewer::new(settings.endpoint_url.clone(), settings.model.clone()),
            )),
            ApprovalReviewerKind::LocalOnnx => {
                let model_dir = settings
                    .endpoint_url
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map(std::path::PathBuf::from);
                Ok(Arc::new(
                    crate::local_reviewer::OnnxLocalReviewer::new(model_dir)
                        .with_thresholds(settings.allow_threshold, settings.deny_threshold),
                ))
            }
            ApprovalReviewerKind::ChatModel => {
                Err("no model registry configured for chat_model reviewer".into())
            }
        }
    }
}

/// Shared, live-updatable approval state of one session (policy + ephemeral session rules +
/// reviewer verdict deduplication cache).
#[derive(Debug, Default)]
pub struct ApprovalHandle {
    policy: RwLock<ApprovalPolicyKind>,
    session_rules: RwLock<Vec<ApprovalRule>>,
    verdict_cache: RwLock<HashMap<(String, String), ReviewVerdict>>,
}

impl ApprovalHandle {
    pub fn new(policy: ApprovalPolicyKind) -> Arc<Self> {
        Arc::new(Self {
            policy: RwLock::new(policy),
            session_rules: RwLock::new(Vec::new()),
            verdict_cache: RwLock::new(HashMap::new()),
        })
    }

    pub fn get(&self) -> ApprovalPolicyKind {
        *self.policy.read().unwrap_or_else(|e| e.into_inner())
    }

    pub fn set(&self, policy: ApprovalPolicyKind) {
        *self.policy.write().unwrap_or_else(|e| e.into_inner()) = policy;
    }

    pub fn add_session_rule(&self, mut rule: ApprovalRule) {
        rule.scope = ApprovalRuleScope::Session;
        self.session_rules
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .push(rule);
    }

    pub fn session_rules(&self) -> Vec<ApprovalRule> {
        self.session_rules
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn cached_verdict(&self, key: &(String, String)) -> Option<ReviewVerdict> {
        self.verdict_cache
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .cloned()
    }

    pub fn cache_verdict(&self, key: (String, String), verdict: ReviewVerdict) {
        self.verdict_cache
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, verdict);
    }
}

/// Decides each tool call using:
/// 1. Hard-coded safety invariants (`ask_user`, `ALWAYS_ASK`, approval widgets)
/// 2. Session policy (`auto_all`, `auto_readonly` for read-only tools)
/// 3. Deterministic Allow/Deny rules (with shell-chaining guardrails)
/// 4. Optional stateless `ToolApprovalReviewer` (with 4 KiB size guard & session dedup cache)
/// 5. Fail-safe fallback to human `NeedHumanApproval`
pub struct DynamicApproval {
    handle: Arc<ApprovalHandle>,
    session_id: String,
    session_cfg: Option<SessionConfig>,
    workspace_root: Option<String>,
    rules_store: Option<Arc<dyn ApprovalRuleStore>>,
    reviewer_factory: Arc<dyn ReviewerFactory>,
    events: Option<mpsc::Sender<AgentEvent>>,
    /// Offline sandboxed `run_command` calls may be approved without a human (#103).
    sandbox: Option<oort_sandbox::SandboxHandle>,
    /// The session's roots: calls on remote SSH roots skip allow rules (#100).
    workspace: Option<Arc<oort_tools::WorkspaceSet>>,
}

/// Builtin tools that act on a workspace root (`root` + `path` / `cwd` arguments).
const ROOTED_TOOLS: [&str; 6] = [
    "read_file",
    "search_in_file",
    "write_file",
    "edit_file",
    "glob",
    "grep_files",
];

impl DynamicApproval {
    pub fn with_sandbox(mut self, sandbox: oort_sandbox::SandboxHandle) -> Self {
        self.sandbox = Some(sandbox);
        self
    }

    pub fn simple(handle: Arc<ApprovalHandle>) -> Self {
        Self {
            handle,
            session_id: String::new(),
            session_cfg: None,
            workspace_root: None,
            rules_store: None,
            reviewer_factory: Arc::new(DefaultReviewerFactory),
            events: None,
            sandbox: None,
            workspace: None,
        }
    }

    pub fn new(
        handle: Arc<ApprovalHandle>,
        session_id: String,
        session_cfg: Option<SessionConfig>,
        workspace_root: Option<String>,
        rules_store: Arc<dyn ApprovalRuleStore>,
        reviewer_factory: Arc<dyn ReviewerFactory>,
        events: mpsc::Sender<AgentEvent>,
    ) -> Self {
        Self {
            handle,
            session_id,
            session_cfg,
            workspace_root,
            rules_store: Some(rules_store),
            reviewer_factory,
            events: Some(events),
            sandbox: None,
            workspace: None,
        }
    }

    pub fn with_workspace(mut self, workspace: Option<Arc<oort_tools::WorkspaceSet>>) -> Self {
        self.workspace = workspace;
        self
    }

    /// The SSH host a call would act on, when its target root is remote.
    fn remote_host(&self, call: &ToolCall) -> Option<String> {
        let ws = self.workspace.as_ref()?;
        let arg = |k: &str| call.arguments.get(k).and_then(serde_json::Value::as_str);
        let target = if call.name == "run_command" {
            ws.resolve_command_root(arg("root"), arg("cwd")).ok()?.0
        } else if ROOTED_TOOLS.contains(&call.name.as_str()) {
            ws.resolve_target(arg("root"), arg("path").unwrap_or("."))
                .ok()?
                .0
        } else {
            return None;
        };
        target.backend.remote_host()
    }

    #[allow(clippy::too_many_arguments)]
    async fn emit_evaluated(
        &self,
        call_id: &str,
        tool_name: &str,
        target: String,
        decision: &str,
        source: &str,
        matched_rule_id: Option<String>,
        reason: Option<String>,
        latency_ms: u64,
    ) {
        if let Some(tx) = &self.events {
            let _ = tx
                .send(AgentEvent::ApprovalEvaluated {
                    call_id: call_id.to_string(),
                    tool_name: tool_name.to_string(),
                    target,
                    decision: decision.to_string(),
                    source: source.to_string(),
                    matched_rule_id,
                    reason,
                    latency_ms,
                })
                .await;
        }
    }

    fn record_hits(&self, ids: Vec<String>) {
        let Some(store) = self.rules_store.clone() else {
            return;
        };
        if ids.is_empty() {
            return;
        }
        tokio::spawn(async move {
            for id in ids {
                if let Err(e) = store.record_approval_rule_hit(&id).await {
                    tracing::warn!(rule_id = %id, error = %e, "failed to record approval rule hit");
                }
            }
        });
    }
}

#[async_trait]
impl LoopHook for DynamicApproval {
    async fn before_tool(&self, _s: &AgentState, call: &ToolCall, read_only: bool) -> ToolDecision {
        // 1. Hard-coded invariants: never bypassed by policy, static rules, or reviewers.
        if call.name == oort_tools::ASK_USER {
            return ToolDecision::NeedUserInput {
                reason: "waiting for your answer".into(),
            };
        }
        if crate::session_tools::is_approval_widget(&call.name, &call.arguments) {
            return ToolDecision::NeedHumanApproval {
                reason: "the proposed change needs your approval".into(),
            };
        }
        // Self-config tools always require a human, even with rules or auto_all.
        // (`run_command` is also in `ALWAYS_ASK` so `auto_all` never blindly skips checks,
        //  but it IS allowed to go through deterministic rules + shell guardrails + reviewer.)
        let is_always_ask = oort_tools::ALWAYS_ASK.contains(&call.name.as_str());
        if is_always_ask && call.name != "run_command" {
            return ToolDecision::NeedHumanApproval {
                reason: format!("`{}` always needs your approval", call.name),
            };
        }

        let started = Instant::now();

        // 2. Session policy fast-path (skipped for ALWAYS_ASK tools such as `run_command`).
        let policy = self.handle.get();
        if !is_always_ask {
            match policy {
                ApprovalPolicyKind::AutoAll => return ToolDecision::Approve,
                ApprovalPolicyKind::AutoReadonly if read_only => {
                    // Read-only is not unguarded: secret paths and anything
                    // outside the workspace must never ride the fast path.
                    if let Some(reason) = crate::approval_rules::builtin_readonly_guard(
                        &call.name,
                        &call.arguments,
                        self.workspace_root.as_deref(),
                    ) {
                        let target = extract_target(
                            &call.name,
                            &call.arguments,
                            self.workspace_root.as_deref(),
                        );
                        self.emit_evaluated(
                            &call.id,
                            &call.name,
                            target,
                            "deny",
                            "guard",
                            None,
                            Some(reason.clone()),
                            started.elapsed().as_millis() as u64,
                        )
                        .await;
                        return ToolDecision::Deny { reason };
                    }
                    return ToolDecision::Approve;
                }
                ApprovalPolicyKind::AutoReadonly | ApprovalPolicyKind::AlwaysAsk => {}
            }
        }

        // 3. Deterministic rule evaluation (Global Deny -> Workspace Deny -> Shell Check ->
        //    Session Allow -> Workspace Allow -> Global Allow).
        let stored_rules = match &self.rules_store {
            Some(store) => match store
                .list_approval_rules(self.workspace_root.as_deref())
                .await
            {
                Ok(rules) => rules,
                Err(e) => {
                    tracing::warn!(error = %e, "failed to load approval rules; falling back to ask");
                    Vec::new()
                }
            },
            None => Vec::new(),
        };
        let session_rules = self.handle.session_rules();

        // 3a. Remote SSH targets (#100): deny rules still apply, but no allow rule, sandbox or
        //     reviewer may approve a call on another host without the human.
        if let Some(host) = self.remote_host(call) {
            if let StaticEvalOutcome::Deny {
                target,
                matched_rule_id,
                reason,
                ..
            } = evaluate_rules(
                &call.name,
                &call.arguments,
                self.workspace_root.as_deref(),
                &session_rules,
                &stored_rules,
            ) {
                self.record_hits(vec![matched_rule_id.clone()]);
                self.emit_evaluated(
                    &call.id,
                    &call.name,
                    target,
                    "deny",
                    "rule",
                    Some(matched_rule_id),
                    Some(reason.clone()),
                    started.elapsed().as_millis() as u64,
                )
                .await;
                return ToolDecision::Deny { reason };
            }
            let reason = format!(
                "`{}` runs on the remote SSH host `{host}`; local allow rules do not apply",
                call.name
            );
            self.emit_evaluated(
                &call.id,
                &call.name,
                extract_target(&call.name, &call.arguments, None),
                "ask",
                "remote",
                None,
                Some(reason.clone()),
                started.elapsed().as_millis() as u64,
            )
            .await;
            return ToolDecision::NeedHumanApproval { reason };
        }

        let outcome = evaluate_rules(
            &call.name,
            &call.arguments,
            self.workspace_root.as_deref(),
            &session_rules,
            &stored_rules,
        );

        let fallback_reason = match outcome {
            StaticEvalOutcome::Deny {
                target,
                matched_rule_id,
                reason,
                ..
            } => {
                self.record_hits(vec![matched_rule_id.clone()]);
                self.emit_evaluated(
                    &call.id,
                    &call.name,
                    target,
                    "deny",
                    "rule",
                    Some(matched_rule_id),
                    Some(reason.clone()),
                    started.elapsed().as_millis() as u64,
                )
                .await;
                return ToolDecision::Deny { reason };
            }
            StaticEvalOutcome::Allow {
                target,
                matched_rule_ids,
                scope,
            } => {
                let first_id = matched_rule_ids.first().cloned();
                self.record_hits(matched_rule_ids);
                self.emit_evaluated(
                    &call.id,
                    &call.name,
                    target,
                    "allow",
                    "rule",
                    first_id,
                    Some(format!("matched {} allow rule", scope.as_str())),
                    started.elapsed().as_millis() as u64,
                )
                .await;
                return ToolDecision::Approve;
            }
            StaticEvalOutcome::BypassedAllow { reason, .. } => Some(reason),
            StaticEvalOutcome::NoMatch { .. } => None,
        };

        // 3b. Sandboxed offline commands (deny rules above still win).
        if call.name == "run_command"
            && let Some(sandbox) = &self.sandbox
        {
            let (network, unsandboxed) = oort_tools::sandboxing::command_flags(&call.arguments);
            let active = sandbox.current();
            if active.auto_approves(network, unsandboxed) {
                let target =
                    extract_target(&call.name, &call.arguments, self.workspace_root.as_deref());
                self.emit_evaluated(
                    &call.id,
                    &call.name,
                    target,
                    "allow",
                    "sandbox",
                    None,
                    Some(format!(
                        "runs sandboxed offline ({})",
                        active.mode_for(network, unsandboxed).label()
                    )),
                    started.elapsed().as_millis() as u64,
                )
                .await;
                return ToolDecision::Approve;
            }
        }

        // 4. Optional ToolApprovalReviewer fallback (disabled by default).
        let settings = match &self.rules_store {
            Some(store) => store
                .get_approval_reviewer_settings()
                .await
                .unwrap_or_default(),
            None => ApprovalReviewerSettings::default(),
        };

        if settings.enabled && settings.kind != ApprovalReviewerKind::Disabled {
            let args_preview = serde_json::to_string(&call.arguments).unwrap_or_default();
            let target =
                extract_target(&call.name, &call.arguments, self.workspace_root.as_deref());

            if args_preview.len() > settings.max_arg_bytes {
                self.emit_evaluated(
                    &call.id,
                    &call.name,
                    target,
                    "ask",
                    "reviewer",
                    None,
                    Some(format!(
                        "arguments ({} bytes) exceed reviewer cap ({} bytes)",
                        args_preview.len(),
                        settings.max_arg_bytes
                    )),
                    started.elapsed().as_millis() as u64,
                )
                .await;
            } else {
                let cache_key = (call.name.clone(), args_preview.clone());
                if let Some(cached) = self.handle.cached_verdict(&cache_key) {
                    self.emit_evaluated(
                        &call.id,
                        &call.name,
                        target,
                        cached.as_str(),
                        "reviewer_cache",
                        None,
                        Some(cached.reason().to_string()),
                        started.elapsed().as_millis() as u64,
                    )
                    .await;
                    return match cached {
                        ReviewVerdict::Allow { .. } => ToolDecision::Approve,
                        ReviewVerdict::Deny { reason } => ToolDecision::Deny { reason },
                        ReviewVerdict::Ask { reason } => ToolDecision::NeedHumanApproval { reason },
                    };
                }

                if let Some(tx) = &self.events {
                    let _ = tx
                        .send(AgentEvent::Waiting {
                            info: Some(WaitingInfo {
                                kind: WaitingKind::ReviewingApproval,
                                target: Some(call.name.clone()),
                            }),
                        })
                        .await;
                }
                let review_started = Instant::now();
                let reviewer_res = self
                    .reviewer_factory
                    .build_reviewer(&settings, Some(&self.session_id), self.session_cfg.as_ref())
                    .await;
                let verdict_res = match reviewer_res {
                    Ok(reviewer) => {
                        let req = ApprovalReviewRequest {
                            session_id: self.session_id.clone(),
                            workspace_root: self.workspace_root.clone(),
                            tool_name: call.name.clone(),
                            arguments_preview: args_preview,
                            read_only_hint: read_only,
                        };
                        reviewer.review(&req).await
                    }
                    Err(e) => Err(e),
                };
                if let Some(tx) = &self.events {
                    let _ = tx.send(AgentEvent::Waiting { info: None }).await;
                }

                let latency_ms = review_started.elapsed().as_millis() as u64;
                match verdict_res {
                    Ok(verdict) => {
                        self.handle.cache_verdict(cache_key, verdict.clone());
                        self.emit_evaluated(
                            &call.id,
                            &call.name,
                            target,
                            verdict.as_str(),
                            "reviewer",
                            None,
                            Some(verdict.reason().to_string()),
                            latency_ms,
                        )
                        .await;
                        return match verdict {
                            ReviewVerdict::Allow { .. } => ToolDecision::Approve,
                            ReviewVerdict::Deny { reason } => ToolDecision::Deny { reason },
                            ReviewVerdict::Ask { reason } => {
                                ToolDecision::NeedHumanApproval { reason }
                            }
                        };
                    }
                    Err(err) => {
                        tracing::warn!(tool = %call.name, error = %err, "approval reviewer failed; failing safe to ask");
                        self.emit_evaluated(
                            &call.id,
                            &call.name,
                            target,
                            "ask",
                            "reviewer",
                            None,
                            Some(format!("reviewer failed (fail-safe ask): {err}")),
                            latency_ms,
                        )
                        .await;
                    }
                }
            }
        }

        // 5. Final fallback: prompt the human.
        let reason = fallback_reason.unwrap_or_else(|| {
            if is_always_ask {
                format!("`{}` always needs your approval", call.name)
            } else {
                match policy {
                    ApprovalPolicyKind::AutoReadonly => {
                        format!("tool `{}` has side effects", call.name)
                    }
                    ApprovalPolicyKind::AlwaysAsk => {
                        format!("approval policy is always_ask (`{}`)", call.name)
                    }
                    ApprovalPolicyKind::AutoAll => {
                        format!("tool `{}` requires approval", call.name)
                    }
                }
            }
        });
        ToolDecision::NeedHumanApproval { reason }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use oort_storage::SqliteSessionStore;
    use oort_storage::approval_rules::{ApprovalMatchType, ApprovalRuleAction, NewApprovalRule};
    use serde_json::json;

    use super::*;

    struct CountingReviewer {
        calls: Arc<AtomicUsize>,
        verdict: Result<ReviewVerdict, String>,
    }

    #[async_trait]
    impl ToolApprovalReviewer for CountingReviewer {
        async fn review(&self, _req: &ApprovalReviewRequest) -> Result<ReviewVerdict, String> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.verdict.clone()
        }
    }

    struct FixedFactory(Arc<dyn ToolApprovalReviewer>);

    #[async_trait]
    impl ReviewerFactory for FixedFactory {
        async fn build_reviewer(
            &self,
            _settings: &ApprovalReviewerSettings,
            _session_id: Option<&str>,
            _session_cfg: Option<&SessionConfig>,
        ) -> Result<Arc<dyn ToolApprovalReviewer>, String> {
            Ok(self.0.clone())
        }
    }

    fn dummy_state() -> AgentState {
        AgentState::new("sys", vec![])
    }

    #[tokio::test]
    async fn auto_readonly_fast_path_still_blocks_sensitive_reads() {
        let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
        let calls = Arc::new(AtomicUsize::new(0));
        let reviewer = Arc::new(CountingReviewer {
            calls: calls.clone(),
            verdict: Ok(ReviewVerdict::Allow {
                reason: "should never be consulted".into(),
            }),
        });
        let handle = ApprovalHandle::new(ApprovalPolicyKind::AutoReadonly);
        let (tx, mut rx) = mpsc::channel(16);
        let hook = DynamicApproval::new(
            handle,
            "sess-guard".into(),
            None,
            Some("/repo".into()),
            store.clone(),
            Arc::new(FixedFactory(reviewer)),
            tx,
        );

        // Secret read: denied by the built-in guard, not silently approved.
        let secret = ToolCall::new("c1", "read_file", json!({"path": ".env.local"}));
        let d = hook.before_tool(&dummy_state(), &secret, true).await;
        assert!(matches!(d, ToolDecision::Deny { .. }));

        // Traversal outside the workspace: denied as well.
        let escape = ToolCall::new("c2", "read_file", json!({"path": "../../etc/passwd"}));
        let d = hook.before_tool(&dummy_state(), &escape, true).await;
        assert!(matches!(d, ToolDecision::Deny { .. }));

        // Benign read still rides the fast path without consulting the reviewer.
        let benign = ToolCall::new("c3", "read_file", json!({"path": "README.md"}));
        let d = hook.before_tool(&dummy_state(), &benign, true).await;
        assert_eq!(d, ToolDecision::Approve);
        assert_eq!(calls.load(Ordering::SeqCst), 0);

        while let Ok(_) = rx.try_recv() {}
    }

    #[tokio::test]
    async fn reviewer_cache_size_guard_and_fail_safe() {
        let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
        store
            .save_approval_reviewer_settings(ApprovalReviewerSettings {
                enabled: true,
                kind: ApprovalReviewerKind::ChatModel,
                provider_id: Some("p1".into()),
                model: Some("fast".into()),
                endpoint_url: None,
                max_arg_bytes: 256,
                ..Default::default()
            })
            .await
            .unwrap();

        let calls = Arc::new(AtomicUsize::new(0));
        let reviewer = Arc::new(CountingReviewer {
            calls: calls.clone(),
            verdict: Ok(ReviewVerdict::Allow {
                reason: "safe command".into(),
            }),
        });
        let handle = ApprovalHandle::new(ApprovalPolicyKind::AutoReadonly);
        let (tx, mut rx) = mpsc::channel(16);
        let hook = DynamicApproval::new(
            handle,
            "sess-1".into(),
            None,
            Some("/repo".into()),
            store.clone(),
            Arc::new(FixedFactory(reviewer)),
            tx,
        );

        let call = ToolCall::new("c1", "run_command", json!({"command": "git diff"}));
        // First call invokes reviewer.
        let d1 = hook.before_tool(&dummy_state(), &call, false).await;
        assert_eq!(d1, ToolDecision::Approve);
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // Second identical call hits session cache (still 1 reviewer call).
        let d2 = hook.before_tool(&dummy_state(), &call, false).await;
        assert_eq!(d2, ToolDecision::Approve);
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // Oversized arguments skip reviewer and fall back to human Ask.
        let big = ToolCall::new(
            "c2",
            "write_file",
            json!({"path": "a.txt", "content": "x".repeat(300)}),
        );
        let d3 = hook.before_tool(&dummy_state(), &big, false).await;
        assert!(matches!(d3, ToolDecision::NeedHumanApproval { .. }));
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // Static Deny rule beats reviewer and runs with 0 reviewer calls.
        store
            .create_approval_rule(NewApprovalRule {
                scope: ApprovalRuleScope::Global,
                workspace_root: None,
                tool_name: "run_command".into(),
                match_type: ApprovalMatchType::Prefix,
                pattern: "rm -rf".into(),
                action: ApprovalRuleAction::Deny,
                note: Some("never rm -rf".into()),
            })
            .await
            .unwrap();
        let bad = ToolCall::new("c3", "run_command", json!({"command": "rm -rf /tmp/x"}));
        let d4 = hook.before_tool(&dummy_state(), &bad, false).await;
        assert!(matches!(d4, ToolDecision::Deny { .. }));
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // Verify ApprovalEvaluated events were emitted.
        let mut events = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            events.push(ev);
        }
        assert!(events.len() >= 4);
    }

    #[tokio::test]
    async fn offline_sandboxed_commands_are_auto_approved_but_deny_rules_win() {
        use oort_sandbox::{ActiveSandbox, SandboxAvailability, SandboxHandle, SandboxSettings};

        let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
        let handle = ApprovalHandle::new(ApprovalPolicyKind::AlwaysAsk);
        let (tx, mut rx) = mpsc::channel(16);
        let sandbox = SandboxHandle::new(ActiveSandbox {
            settings: SandboxSettings {
                auto_approve_offline: true,
                ..Default::default()
            },
            selected: oort_sandbox::make_driver(
                oort_sandbox::DriverKind::Bwrap,
                &Default::default(),
            ),
            availability: SandboxAvailability::Available {
                path: None,
                detail: None,
            },
        });
        let hook = DynamicApproval::new(
            handle,
            "sess-sbx".into(),
            None,
            Some("/repo".into()),
            store.clone(),
            Arc::new(DefaultReviewerFactory),
            tx,
        )
        .with_sandbox(sandbox.clone());

        let offline = ToolCall::new("c1", "run_command", json!({"command": "cargo test"}));
        assert_eq!(
            hook.before_tool(&dummy_state(), &offline, false).await,
            ToolDecision::Approve
        );
        let Some(AgentEvent::ApprovalEvaluated { source, .. }) = rx.try_recv().ok() else {
            panic!("expected an ApprovalEvaluated event");
        };
        assert_eq!(source, "sandbox");

        // Network or unsandboxed requests escalate to the human.
        for args in [
            json!({"command": "cargo fetch", "network": true}),
            json!({"command": "cargo fetch", "sandbox": false}),
        ] {
            let call = ToolCall::new("c2", "run_command", args);
            assert!(matches!(
                hook.before_tool(&dummy_state(), &call, false).await,
                ToolDecision::NeedHumanApproval { .. }
            ));
        }

        // Deny rules still apply to sandboxed commands.
        store
            .create_approval_rule(NewApprovalRule {
                scope: ApprovalRuleScope::Global,
                workspace_root: None,
                tool_name: "run_command".into(),
                match_type: ApprovalMatchType::Prefix,
                pattern: "rm -rf".into(),
                action: ApprovalRuleAction::Deny,
                note: None,
            })
            .await
            .unwrap();
        let bad = ToolCall::new("c3", "run_command", json!({"command": "rm -rf build"}));
        assert!(matches!(
            hook.before_tool(&dummy_state(), &bad, false).await,
            ToolDecision::Deny { .. }
        ));

        // Turning the setting off (or an unavailable driver) restores the prompt.
        sandbox.set(ActiveSandbox::disabled());
        assert!(matches!(
            hook.before_tool(&dummy_state(), &offline, false).await,
            ToolDecision::NeedHumanApproval { .. }
        ));
    }

    #[tokio::test]
    async fn remote_ssh_targets_skip_allow_rules_but_keep_deny_rules() {
        let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
        for (pattern, action) in [
            ("cargo test", ApprovalRuleAction::Allow),
            ("rm -rf", ApprovalRuleAction::Deny),
        ] {
            store
                .create_approval_rule(NewApprovalRule {
                    scope: ApprovalRuleScope::Global,
                    workspace_root: None,
                    tool_name: "run_command".into(),
                    match_type: ApprovalMatchType::Prefix,
                    pattern: pattern.into(),
                    action,
                    note: None,
                })
                .await
                .unwrap();
        }
        let target = Arc::new(oort_tools::SshTarget {
            id: "h1".into(),
            name: "gpu-box".into(),
            host: "gpu-box".into(),
            port: None,
            username: None,
            identity_file: None,
            proxy_jump: None,
            strict_host_key: oort_tools::StrictHostKey::Yes,
        });
        let ws = Arc::new(oort_tools::WorkspaceSet::from_roots(vec![
            oort_tools::NamedRoot {
                alias: "web".into(),
                is_primary: true,
                read_only: false,
                backend: Arc::new(oort_tools::LocalWorkspaceBackend::new(
                    "/repo".into(),
                    false,
                )),
            },
            oort_tools::NamedRoot {
                alias: "gpu".into(),
                is_primary: false,
                read_only: false,
                backend: Arc::new(oort_tools::SshWorkspaceBackend::new(
                    target,
                    "/srv/train",
                    false,
                )),
            },
        ]));
        let (tx, mut rx) = mpsc::channel(16);
        let hook = DynamicApproval::new(
            ApprovalHandle::new(ApprovalPolicyKind::AutoReadonly),
            "sess-ssh".into(),
            None,
            Some("/repo".into()),
            store.clone(),
            Arc::new(DefaultReviewerFactory),
            tx,
        )
        .with_workspace(Some(ws));

        let local = ToolCall::new("c1", "run_command", json!({"command": "cargo test"}));
        assert_eq!(
            hook.before_tool(&dummy_state(), &local, false).await,
            ToolDecision::Approve
        );
        let remote = ToolCall::new(
            "c2",
            "run_command",
            json!({"command": "cargo test", "root": "gpu"}),
        );
        match hook.before_tool(&dummy_state(), &remote, false).await {
            ToolDecision::NeedHumanApproval { reason } => assert!(reason.contains("gpu-box")),
            other => panic!("expected a human approval, got {other:?}"),
        }
        let via_cwd = ToolCall::new(
            "c3",
            "write_file",
            json!({"path": "gpu/train.py", "content": "x"}),
        );
        assert!(matches!(
            hook.before_tool(&dummy_state(), &via_cwd, false).await,
            ToolDecision::NeedHumanApproval { .. }
        ));
        let denied = ToolCall::new(
            "c4",
            "run_command",
            json!({"command": "rm -rf /", "root": "gpu"}),
        );
        assert!(matches!(
            hook.before_tool(&dummy_state(), &denied, false).await,
            ToolDecision::Deny { .. }
        ));
        let mut sources = Vec::new();
        while let Ok(AgentEvent::ApprovalEvaluated { source, .. }) = rx.try_recv() {
            sources.push(source);
        }
        assert!(sources.iter().any(|i: &String| i == "remote"));
    }
}
