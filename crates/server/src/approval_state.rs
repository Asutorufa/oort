//! The live approval state of a running session, shared by its hooks and the HTTP handlers.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};

use oort_agent::{ApprovalPolicyKind, SessionMeta, SessionMode};
use oort_storage::approval_rules::{ApprovalRule, ApprovalRuleScope};

use crate::approval_reviewer::ReviewVerdict;

/// Shared, live-updatable approval state of one session (policy + ephemeral session rules +
/// reviewer verdict deduplication cache).
#[derive(Debug, Default)]
pub struct ApprovalHandle {
    policy: RwLock<ApprovalPolicyKind>,
    /// Plan Mode (#201) blocks everything that changes state.
    mode: RwLock<SessionMode>,
    /// Another session owns the workspace (#200): this one may only read.
    handed_off: AtomicBool,
    session_rules: RwLock<Vec<ApprovalRule>>,
    verdict_cache: RwLock<HashMap<(String, String), ReviewVerdict>>,
}

impl ApprovalHandle {
    pub fn new(policy: ApprovalPolicyKind) -> Arc<Self> {
        Arc::new(Self {
            policy: RwLock::new(policy),
            ..Default::default()
        })
    }

    /// The handle of a stored session, with its mode and workspace ownership.
    pub fn for_session(meta: &SessionMeta) -> Arc<Self> {
        let handle = Self::new(meta.approval_policy);
        handle.set_mode(meta.session_mode);
        handle.set_handed_off(meta.lineage.lacks_workspace());
        handle
    }

    pub fn mode(&self) -> SessionMode {
        *self.mode.read().unwrap_or_else(|e| e.into_inner())
    }

    pub fn set_mode(&self, mode: SessionMode) {
        *self.mode.write().unwrap_or_else(|e| e.into_inner()) = mode;
    }

    pub fn handed_off(&self) -> bool {
        self.handed_off.load(Ordering::Relaxed)
    }

    pub fn set_handed_off(&self, handed_off: bool) {
        self.handed_off.store(handed_off, Ordering::Relaxed);
    }

    /// The policy for one call: exploring in Plan Mode never asks, whatever the policy.
    pub fn effective(&self, read_only: bool) -> ApprovalPolicyKind {
        match self.get() {
            ApprovalPolicyKind::AlwaysAsk if read_only && self.mode() == SessionMode::Plan => {
                ApprovalPolicyKind::AutoReadonly
            }
            policy => policy,
        }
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
