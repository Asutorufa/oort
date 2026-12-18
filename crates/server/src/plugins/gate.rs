//! Puts plugin hooks and the limits of unattended runs around an agent's tools.
//!
//! [`attach`] wraps both the hook that approves calls and the executor that runs them:
//! a `before_tool_call` hook is asked first, approval then judges the arguments it left, and the
//! executor uses exactly those. A call that reaches the executor without having passed the gate
//! (approved before a restart) is put through the hooks there.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use oort_agent::hook::{BeforeLlm, HookAction, LoopHook};
use oort_agent::{
    AgentState, Resolution, Tool, ToolContext, ToolDecision, ToolError, ToolExecutor, ToolOutput,
};
use oort_llm::{Message, ToolCall, ToolResult};
use oort_plugins::HookEvent;
use serde_json::Value;

use super::{Before, HookContext};
use crate::registry::Registry;

struct Gate {
    registry: Arc<Registry>,
    ctx: HookContext,
    session_id: String,
    tools: Arc<dyn ToolExecutor>,
    approval: Arc<dyn LoopHook>,
    /// `session_start` is for conversations, not for subagents.
    root: bool,
    calls: Mutex<Calls>,
}

#[derive(Default)]
struct Calls {
    /// Calls the hooks have seen.
    passed: BTreeSet<String>,
    /// Arguments a hook replaced.
    args: BTreeMap<String, Value>,
}

/// The executor and the hook to build an agent with. `approval` decides about calls.
pub fn attach(
    registry: &Arc<Registry>,
    session_id: &str,
    workspace: Option<String>,
    root: bool,
    tools: Arc<dyn ToolExecutor>,
    approval: Arc<dyn LoopHook>,
) -> (Arc<dyn ToolExecutor>, Arc<dyn LoopHook>) {
    let gate = Arc::new(Gate {
        registry: registry.clone(),
        ctx: HookContext {
            session_id: Some(session_id.to_string()),
            workspace,
        },
        session_id: session_id.to_string(),
        tools,
        approval,
        root,
        calls: Mutex::default(),
    });
    (
        Arc::new(GatedExecutor(gate.clone())),
        Arc::new(GateHook(gate)),
    )
}

impl Gate {
    fn calls(&self) -> std::sync::MutexGuard<'_, Calls> {
        self.calls.lock().unwrap_or_else(|e| e.into_inner())
    }

    async fn ask(&self, call: &ToolCall, read_only: bool) -> Before {
        let before = self
            .registry
            .plugins
            .before_tool(&self.ctx, &call.id, &call.name, &call.arguments, read_only)
            .await;
        let mut calls = self.calls();
        calls.passed.insert(call.id.clone());
        match &before.args {
            Some(args) => calls.args.insert(call.id.clone(), args.clone()),
            None => calls.args.remove(&call.id),
        };
        before
    }

    /// What `call` really runs, and whether that only reads.
    fn target(&self, call: &ToolCall) -> (ToolCall, bool) {
        match self.tools.resolve(call) {
            Some(Resolution::Proxy { call, read_only }) => (call, read_only),
            _ => {
                let read_only = self
                    .tools
                    .tools()
                    .iter()
                    .find(|t| t.definition().name == call.name)
                    .is_some_and(|t| t.is_read_only());
                (call.clone(), read_only)
            }
        }
    }
}

struct GateHook(Arc<Gate>);

#[async_trait]
impl LoopHook for GateHook {
    async fn before_llm(&self, ctx: &mut BeforeLlm<'_>) -> HookAction {
        let g = &self.0;
        if g.root && ctx.state.turn == 0 && g.registry.plugins.wants(HookEvent::SessionStart, None)
        {
            for text in g.registry.plugins.session_start(&g.ctx).await {
                ctx.append_tail(Message::user(format!(
                    "<session_context>\n{text}\n</session_context>"
                )));
            }
        }
        match g.registry.unattended.before_llm(&g.session_id, ctx).await {
            HookAction::Continue => g.approval.before_llm(ctx).await,
            stop => stop,
        }
    }

    async fn before_tool(
        &self,
        state: &AgentState,
        call: &ToolCall,
        read_only: bool,
    ) -> ToolDecision {
        let g = &self.0;
        let before = g.ask(call, read_only).await;
        if let Some(reason) = before.blocked {
            return ToolDecision::Deny { reason };
        }
        let args = before.args.as_ref().unwrap_or(&call.arguments);
        let problem = match super::tools::problem(&g.registry.plugins, &call.name, args).await {
            Some(p) => Some(p),
            None => crate::bots::tools::problem(&g.registry, &call.name, args).await,
        };
        let decision = match (problem, before.args) {
            (Some(error), _) => ToolDecision::Rejected { error },
            (None, None) => g.approval.before_tool(state, call, read_only).await,
            (None, Some(args)) => {
                let mut changed = call.clone();
                changed.arguments = args;
                match g.approval.before_tool(state, &changed, read_only).await {
                    // The card shows the call as the model made it.
                    ToolDecision::NeedHumanApproval { reason } => ToolDecision::NeedHumanApproval {
                        reason: format!(
                            "{reason}\nPlugin `{}` changed the arguments to: {}",
                            before.changed_by.join("`, `"),
                            changed.arguments
                        ),
                    },
                    d => d,
                }
            }
        };
        g.registry
            .unattended
            .judge(&g.session_id, call, read_only, decision)
    }

    async fn after_tool(&self, state: &AgentState, call: &ToolCall, result: &mut ToolResult) {
        let g = &self.0;
        g.approval.after_tool(state, call, result).await;
        let args = {
            let mut calls = g.calls();
            // A call that never ran has nothing to hook.
            if !calls.passed.remove(&call.id) {
                return;
            }
            calls.args.remove(&call.id)
        };
        let (mut target, read_only) = g.target(call);
        if let Some(args) = args {
            target.arguments = args;
        }
        let added = g
            .registry
            .plugins
            .after_tool(
                &g.ctx,
                &call.id,
                (&target.name, read_only),
                &target.arguments,
                (&result.content, result.is_error),
            )
            .await;
        for text in added {
            result.content.push_str("\n\n");
            result.content.push_str(&text);
        }
    }
}

struct GatedExecutor(Arc<Gate>);

#[async_trait]
impl ToolExecutor for GatedExecutor {
    fn tools(&self) -> Vec<Arc<dyn Tool>> {
        self.0.tools.tools()
    }

    fn resolve(&self, call: &ToolCall) -> Option<Resolution> {
        self.0.tools.resolve(call)
    }

    async fn prepare(&self, calls: &[ToolCall]) {
        self.0.tools.prepare(calls).await;
    }

    async fn execute(&self, call: &ToolCall, ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let g = &self.0;
        if !g.calls().passed.contains(&call.id) {
            let (target, read_only) = g.target(call);
            let before = g.ask(&target, read_only).await;
            if let Some(reason) = before.blocked {
                return Err(ToolError::Failed(reason));
            }
            if before.args.is_some() {
                // Approved as it was, so it cannot run with other arguments now.
                g.calls().args.remove(&call.id);
                return Err(ToolError::Failed(format!(
                    "plugin `{}` wants to change this call after it was approved; make the call \
                     again",
                    before.changed_by.join("`, `")
                )));
            }
        }
        let args = g.calls().args.get(&call.id).cloned();
        let Some(args) = args else {
            return g.tools.execute(call, ctx).await;
        };
        let mut changed = call.clone();
        if matches!(g.tools.resolve(call), Some(Resolution::Proxy { .. })) {
            changed.arguments["arguments"] = args;
        } else {
            changed.arguments = args;
        }
        g.tools.execute(&changed, ctx).await
    }
}
