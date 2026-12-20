//! `spawn_acp_subagent` (#118, Phase 2): a native session delegates a focused coding task to a
//! configured ACP agent working in the same workspace.
//!
//! The task runs as a child session (`backend = 'acp'`, linked to the parent call) driven by the
//! regular [`crate::external_agent::runner::Runner`], so it is stored, searchable and opens in the inspector
//! ("Trace") like any subagent. Its events reach the parent as `AgentEvent::Subagent` with the
//! profile `acp:<agent name>`. The parent approved the call itself (the tool is not read-only),
//! so the child's permission requests are granted (`AutoAll`).

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::{Arc, Weak};

use async_trait::async_trait;
use oort_agent::{
    AgentEvent, AgentState, ApprovalPolicyKind, Lineage, LocalTool, LoopInput, NewSession, Tool,
    ToolContext, ToolError, ToolOutput,
};
use oort_llm::{Message, Role, ToolDefinition};
use oort_storage::acp::AcpAgentRecord;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::approval::ApprovalHandle;
use crate::config::SessionConfig;
use crate::hub::Hub;
use crate::manager::ACP_PROVIDER;
use crate::registry::Registry;
use crate::subagent::SubagentRuntime;

pub const SPAWN_ACP_SUBAGENT: &str = "spawn_acp_subagent";

/// Prefix of the `profile` of relayed events (`acp:Codex`).
pub const PROFILE_PREFIX: &str = "acp:";

pub struct SpawnAcpSubagent {
    pub registry: Weak<Registry>,
    pub runtime: Option<SubagentRuntime>,
    /// Enabled agents' names when the catalog was built (sorted).
    pub agents: Vec<String>,
}

impl Tool for SpawnAcpSubagent {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::new(
            SPAWN_ACP_SUBAGENT,
            format!(
                "Delegate a focused coding task (implementing, refactoring, fixing) to an external \
                 coding agent that works in this session's workspace and may change files. Only its \
                 final report and the list of changed files come back. Agents: {}.",
                self.agents.join(", ")
            ),
            json!({
                "type": "object",
                "properties": {
                    "agent": { "type": "string", "enum": self.agents, "description": "which agent" },
                    "task": { "type": "string", "description": "what to do, self-contained (the agent cannot see this conversation)" },
                    "context": { "type": "string", "description": "only the context it needs" }
                },
                "required": ["agent", "task"]
            }),
        )
    }

    /// It changes the workspace.
    fn is_read_only(&self) -> bool {
        false
    }
}

/// Files `git status` reports as changed in `root`, or `None` outside a Git repository.
async fn git_changes(root: &Path) -> Option<BTreeSet<String>> {
    let out = tokio::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["status", "--porcelain=v1", "--untracked-files=all"])
        .kill_on_drop(true)
        .output()
        .await
        .ok()?;
    out.status.success().then(|| {
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| l.len() > 3)
            .map(|l| l.to_string())
            .collect()
    })
}

async fn agent_by_name(registry: &Registry, name: &str) -> Result<AcpAgentRecord, ToolError> {
    let agents = registry
        .acp_agents
        .list_acp_agents()
        .await
        .map_err(|e| ToolError::Failed(e.to_string()))?;
    agents
        .into_iter()
        .find(|a| a.enabled && (a.name == name || a.id == name))
        .ok_or_else(|| ToolError::InvalidArguments(format!("no enabled ACP agent named `{name}`")))
}

#[async_trait]
impl LocalTool for SpawnAcpSubagent {
    async fn run(&self, args: Value, ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let s = |k: &str| {
            args.get(k)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|v| !v.is_empty())
        };
        let agent = s("agent")
            .ok_or_else(|| ToolError::InvalidArguments("missing string argument `agent`".into()))?;
        let task = s("task")
            .ok_or_else(|| ToolError::InvalidArguments("missing string argument `task`".into()))?;
        let registry = self
            .registry
            .upgrade()
            .ok_or_else(|| ToolError::Failed("server is shutting down".into()))?;
        let parent = self
            .runtime
            .clone()
            .ok_or_else(|| ToolError::Failed("subagents are not available here".into()))?;
        let rec = agent_by_name(&registry, agent).await?;
        let mut text = task.to_string();
        if let Some(c) = s("context") {
            text.push_str(&format!("\n\nContext:\n{c}"));
        }

        let lineage = Lineage {
            parent_session_id: Some(parent.session_id.clone()),
            parent_tool_call_id: Some(ctx.call_id.clone()),
            depth: parent.lineage.depth + 1,
            forked_from: None,
            branch_root_id: None,
            fork_point_seq: None,
            ..parent.lineage.clone()
        };
        let root = crate::registry::local_workspace_root(&lineage);
        let before = match &root {
            Some(r) => git_changes(r).await,
            None => None,
        };
        let cfg = SessionConfig {
            provider: ACP_PROVIDER.into(),
            provider_id: None,
            model: rec.name.clone(),
            max_context_tokens: 200_000,
            max_tokens: None,
            builtin_tools: false,
            mcp_servers: vec![],
            widgets: false,
            skills: vec![],
            approval: None,
            sticker_packs: vec![],
            sticker_choice: None,
            spawn_depth: 1,
            memory: None,
            prefix_source: None,
        };
        let state = AgentState::without_tools(String::new(), vec![Message::user(text)]);
        let meta = NewSession {
            id: None,
            title: format!(
                "{} · {}",
                rec.name,
                task.chars().take(48).collect::<String>()
            ),
            title_source: Default::default(),
            provider: ACP_PROVIDER.into(),
            model: rec.name.clone(),
            config: serde_json::to_value(&cfg).map_err(|e| ToolError::Failed(e.to_string()))?,
            approval_policy: ApprovalPolicyKind::AutoAll,
            lineage: lineage.clone(),
            reasoning_effort: Default::default(),
            enabled_server_tools: None,
            session_mode: Default::default(),
        };
        let fail = |e: oort_agent::StoreError| ToolError::Failed(e.to_string());
        let sub_id = parent
            .store
            .create_session(meta, &state)
            .await
            .map_err(fail)?;
        registry
            .acp_agents
            .bind_acp_session(&sub_id, &rec.id)
            .await
            .map_err(fail)?;

        // Child events → the parent, as `Subagent` events.
        let (ev_tx, mut ev_rx) = mpsc::channel::<AgentEvent>(512);
        let events = parent.events.clone();
        let profile = format!("{PROFILE_PREFIX}{}", rec.name);
        let (relay_call, relay_sub, relay_profile) =
            (ctx.call_id.clone(), sub_id.clone(), profile.clone());
        let relay = tokio::spawn(async move {
            while let Some(ev) = ev_rx.recv().await {
                let _ = events.try_send(AgentEvent::Subagent {
                    tool_call_id: relay_call.clone(),
                    sub_session_id: relay_sub.clone(),
                    profile: relay_profile.clone(),
                    inner: Box::new(ev),
                });
            }
        });

        let cancel = ctx.cancel.child_token();
        let runner = crate::external_agent::runner::Runner {
            session_id: sub_id.clone(),
            store: Arc::clone(&parent.store),
            registry: Arc::clone(&registry),
            runtime: Arc::clone(&registry.acp_runtime),
            terminals: Arc::default(),
            events: ev_tx,
            cancel: cancel.clone(),
            approval: ApprovalHandle::new(ApprovalPolicyKind::AutoAll),
            hub: Arc::new(Hub::new()),
            lineage,
            title_source: oort_agent::TitleSource::Manual,
            shadows: Arc::default(),
        };
        // No more input: the runner ends after its one turn.
        let (in_tx, in_rx) = mpsc::channel::<LoopInput>(1);
        drop(in_tx);
        let timeout = registry.subagents.timeout;
        let run = tokio::select! {
            r = tokio::time::timeout(timeout, runner.run(state, in_rx)) => r,
            _ = ctx.cancel.cancelled() => {
                cancel.cancel();
                registry.acp_runtime.evict(&sub_id).await;
                let _ = relay.await;
                return Err(ToolError::Cancelled);
            }
        };
        registry.acp_runtime.evict(&sub_id).await;
        let _ = relay.await;
        let ending = match run {
            Ok(Ok(())) => "completed",
            Ok(Err(e)) => return Err(ToolError::Failed(format!("ACP subagent failed: {e}"))),
            Err(_) => {
                cancel.cancel();
                "timeout"
            }
        };

        let stored = parent.store.load_state(&sub_id).await.map_err(fail)?;
        let texts: Vec<String> = stored
            .state
            .messages()
            .iter()
            .filter(|m| m.role == Role::Assistant)
            .map(Message::text)
            .filter(|t| !t.trim().is_empty())
            .collect();
        let mut report = match ending {
            "timeout" => format!(
                "[timed out after {}s — partial output]\n\n{}",
                timeout.as_secs(),
                texts.join("\n\n")
            ),
            _ => texts
                .last()
                .cloned()
                .unwrap_or_else(|| "(the agent produced no report)".into()),
        };
        if let (Some(r), Some(before)) = (&root, before)
            && let Some(after) = git_changes(r).await
        {
            let changed: Vec<&String> = after.difference(&before).collect();
            if !changed.is_empty() {
                report.push_str("\n\nChanged files (git status):\n");
                for line in changed.iter().take(200) {
                    report.push_str(&format!("{line}\n"));
                }
            }
        }
        Ok(ToolOutput::ok(format!(
            "{}\n\n[subagent: {profile} · session {sub_id} · {ending}]",
            report.trim_end()
        )))
    }
}
