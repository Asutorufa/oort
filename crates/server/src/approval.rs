//! Live-updatable tool approval policy, deterministic rules, and optional reviewer pipeline.

use std::sync::Arc;
use std::time::Instant;

use async_trait::async_trait;
use oort_agent::{
    AgentEvent, AgentState, ApprovalPolicyKind, LoopHook, ToolDecision, WaitingInfo, WaitingKind,
};
use oort_llm::ToolCall;
use oort_storage::approval_rules::{
    ApprovalReviewerKind, ApprovalReviewerSettings, ApprovalRuleStore,
};
use tokio::sync::mpsc;

pub use crate::approval_state::ApprovalHandle;
use crate::config::SessionConfig;
use oort_approval_rules::{StaticEvalOutcome, evaluate_rules, extract_target};
use oort_reviewer::{
    ApprovalReviewRequest, JudgementApiReviewer, NoopReviewer, ReviewVerdict, ToolApprovalReviewer,
};
use oort_tools::RemoteHost;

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
                    oort_reviewer::local::OnnxLocalReviewer::new(model_dir)
                        .with_thresholds(settings.allow_threshold, settings.deny_threshold),
                ))
            }
            ApprovalReviewerKind::ChatModel => {
                Err("no model registry configured for chat_model reviewer".into())
            }
        }
    }
}

/// Decides each tool call using:
/// 1. Hard-coded safety invariants (`ask_user`, `propose_plan`, the Plan Mode and handoff
///    barriers, `ALWAYS_ASK`, approval widgets)
/// 2. Session policy (`auto_all`, `auto_readonly` for read-only tools)
/// 3. Deterministic Allow/Deny rules (with shell-chaining guardrails), then offline sandboxed
///    commands, then `auto_all` for `run_command` (unless it asks to leave the sandbox)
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
    /// The session's roots: calls on remote roots skip allow rules (#100).
    workspace: Option<Arc<oort_tools::WorkspaceSet>>,
    /// Checks `save_skill` calls before the user is asked about them (#265).
    skills: Option<Arc<dyn oort_agent::SkillStore>>,
}

/// Builtin tools that act on a workspace root (`root` + `path` / `cwd` arguments).
const ROOTED_TOOLS: [&str; 7] = [
    "read_file",
    "search_in_file",
    "write_file",
    "edit_file",
    crate::save_attachment::SAVE_ATTACHMENT,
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
            skills: None,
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
            skills: None,
        }
    }

    pub fn with_skills(mut self, skills: Arc<dyn oort_agent::SkillStore>) -> Self {
        self.skills = Some(skills);
        self
    }

    pub fn with_workspace(mut self, workspace: Option<Arc<oort_tools::WorkspaceSet>>) -> Self {
        self.workspace = workspace;
        self
    }

    /// The other machine a call would act on, when its target root is remote.
    fn remote_host(&self, call: &ToolCall) -> Option<RemoteHost> {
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
        if let Some(decision) = crate::plan_mode::barrier(&self.handle, call, read_only) {
            return decision;
        }
        if crate::session_tools::is_approval_widget(&call.name, &call.arguments) {
            return ToolDecision::NeedHumanApproval {
                reason: "the proposed change needs your approval".into(),
            };
        }
        // The user is only asked about a skill that can be saved: not one that was made for an
        // older version, or whose edits do not match.
        if call.name == oort_tools::builtin::save_skill::SAVE_SKILL
            && let Some(skills) = &self.skills
            && let Err(error) =
                oort_tools::builtin::save_skill::check(skills.as_ref(), &call.arguments).await
        {
            return ToolDecision::Rejected { error };
        }
        // Self-config tools always require a human, even with rules or auto_all.
        // (`run_command` is also in `ALWAYS_ASK` so `auto_all` never skips the checks below:
        //  remote hosts and deny rules come first, and `auto_all` approves it only at 3c.)
        let is_always_ask = oort_tools::ALWAYS_ASK.contains(&call.name.as_str());
        if is_always_ask && call.name != "run_command" {
            return ToolDecision::NeedHumanApproval {
                reason: format!("`{}` always needs your approval", call.name),
            };
        }

        let started = Instant::now();

        // 2. Session policy fast-path (skipped for ALWAYS_ASK tools such as `run_command`).
        let policy = self.handle.effective(read_only);
        if !is_always_ask {
            match policy {
                ApprovalPolicyKind::AutoAll => return ToolDecision::Approve,
                ApprovalPolicyKind::AutoReadonly if read_only => {
                    // Read-only is not unguarded: secret paths and anything
                    // outside the workspace must never ride the fast path.
                    if let Some(reason) = oort_approval_rules::builtin_readonly_guard(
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

        // 3a. Targets on another machine (#100, #322): deny rules still apply, but no allow rule, sandbox or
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
                "`{}` runs on the remote {host}; local allow rules do not apply",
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

        // 3c. `auto_all` runs ordinary shell commands: remote hosts and deny rules were checked
        //     above. A command asking to leave the sandbox (`sandbox: false`) still goes to the
        //     human.
        let mut fallback_reason = fallback_reason;
        if call.name == "run_command" && matches!(policy, ApprovalPolicyKind::AutoAll) {
            let (_, unsandboxed) = oort_tools::sandboxing::command_flags(&call.arguments);
            if !unsandboxed {
                let target =
                    extract_target(&call.name, &call.arguments, self.workspace_root.as_deref());
                self.emit_evaluated(
                    &call.id,
                    &call.name,
                    target,
                    "allow",
                    "policy",
                    None,
                    Some("approval policy is auto_all".into()),
                    started.elapsed().as_millis() as u64,
                )
                .await;
                return ToolDecision::Approve;
            }
            fallback_reason.get_or_insert_with(|| {
                "the command asks to run outside the sandbox (`sandbox: false`)".into()
            });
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
mod tests;
