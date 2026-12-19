use std::sync::atomic::{AtomicUsize, Ordering};

use oort_storage::SqliteSessionStore;
use oort_storage::approval_rules::{
    ApprovalMatchType, ApprovalRuleAction, ApprovalRuleScope, NewApprovalRule,
};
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

    while rx.try_recv().is_ok() {}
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
        selected: oort_sandbox::make_driver(oort_sandbox::DriverKind::Bwrap, &Default::default()),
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

#[tokio::test]
async fn auto_all_runs_commands_but_keeps_its_guards() {
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let handle = ApprovalHandle::new(ApprovalPolicyKind::AutoAll);
    let (tx, mut rx) = mpsc::channel(16);
    let hook = DynamicApproval::new(
        handle,
        "sess-auto-all".into(),
        None,
        Some("/repo".into()),
        store.clone(),
        Arc::new(DefaultReviewerFactory),
        tx,
    );

    // An ordinary command runs without asking, and says why.
    let ls = ToolCall::new("c1", "run_command", json!({"command": "cargo test"}));
    assert_eq!(
        hook.before_tool(&dummy_state(), &ls, false).await,
        ToolDecision::Approve
    );
    let Some(AgentEvent::ApprovalEvaluated {
        decision, source, ..
    }) = rx.try_recv().ok()
    else {
        panic!("expected an ApprovalEvaluated event");
    };
    assert_eq!((decision.as_str(), source.as_str()), ("allow", "policy"));
    // Network access alone is not leaving the sandbox.
    let net = ToolCall::new(
        "c2",
        "run_command",
        json!({"command": "cargo fetch", "network": true}),
    );
    assert_eq!(
        hook.before_tool(&dummy_state(), &net, false).await,
        ToolDecision::Approve
    );

    // Leaving the sandbox still asks.
    let out = ToolCall::new(
        "c3",
        "run_command",
        json!({"command": "cargo fetch", "sandbox": false}),
    );
    let ToolDecision::NeedHumanApproval { reason } =
        hook.before_tool(&dummy_state(), &out, false).await
    else {
        panic!("sandbox: false must ask");
    };
    assert!(reason.contains("sandbox"), "{reason}");

    // Self-config tools always ask.
    for tool in oort_tools::ALWAYS_ASK
        .into_iter()
        .filter(|t| *t != "run_command")
    {
        let call = ToolCall::new("c4", tool, json!({}));
        assert!(
            matches!(
                hook.before_tool(&dummy_state(), &call, false).await,
                ToolDecision::NeedHumanApproval { .. }
            ),
            "{tool}"
        );
    }

    // An explicit deny rule beats auto_all.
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
    let bad = ToolCall::new("c5", "run_command", json!({"command": "rm -rf build"}));
    assert!(matches!(
        hook.before_tool(&dummy_state(), &bad, false).await,
        ToolDecision::Deny { .. }
    ));
}
