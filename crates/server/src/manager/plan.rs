//! Plan and Act mode, and the review of proposed plans (#201).

use std::time::Duration;

use oort_agent::{
    AgentEvent, ApprovalDecision, LoopInput, Phase, SessionMode, StoredSession, ToolDecision,
};
use oort_llm::{Message, Role, ToolCall, ToolResult};
use serde_json::{Value, json};

use super::SessionManager;
use crate::api::{ApiError, Envelope};
use crate::plan_mode::{self, PlanDecision, ResolvePlanRequest};
use crate::title::without_host_blocks;
use crate::worktree_api::{WorktreePlan, create_for_session, pick_root, prompt_note, rollback};

/// How long a loop may take to stop before its tools are rebuilt.
const STOP_TIMEOUT: Duration = Duration::from_secs(5);

impl SessionManager {
    /// Switches a session between Plan and Act, at once even for a running loop. An external
    /// agent is switched through its own mode or config option.
    pub async fn set_mode(&self, id: &str, mode: SessionMode) -> Result<(), ApiError> {
        let stored = self.store.load_state(id).await?;
        if stored.meta.lineage.parent_session_id.is_some() {
            return Err(ApiError::Conflict(
                "subagent sessions are always read-only".into(),
            ));
        }
        if self.acp_binding(id).await.is_acp() {
            self.set_external_mode(id, mode).await?;
        }
        self.apply_mode(id, mode).await
    }

    async fn apply_mode(&self, id: &str, mode: SessionMode) -> Result<(), ApiError> {
        self.store.set_session_mode(id, mode).await?;
        if let Some(a) = self.active.lock().await.get(id) {
            a.approval.set_mode(mode);
        }
        self.hub(id)
            .await
            .publish(|seq| Envelope::SessionModeChanged { seq, mode });
        Ok(())
    }

    async fn set_external_mode(&self, id: &str, mode: SessionMode) -> Result<(), ApiError> {
        let view = self.acp_view(id).await.unwrap_or(Value::Null);
        let list = |key: &str| view[key].as_array().cloned().unwrap_or_default();
        let is = |v: &Value, want: &str| {
            v.as_str()
                .is_some_and(|s| s.rsplit(['#', '/']).next() == Some(want))
        };
        let options = list("config_options");
        let codex = options.iter().find(|o| o["id"] == "collaboration_mode");
        if codex.is_some() || view["protocol"] == "codex_app_server" {
            let value = match mode {
                SessionMode::Plan => "plan",
                SessionMode::Act => "default",
            };
            return self
                .set_acp_config(id, "collaboration_mode", &json!(value))
                .await;
        }
        let modes = list("modes");
        let plan = modes.iter().find(|m| is(&m["id"], "plan"));
        let target = match mode {
            SessionMode::Plan => plan,
            SessionMode::Act => modes
                .iter()
                .find(|m| {
                    ["default", "code", "agent", "act", "build"]
                        .iter()
                        .any(|w| is(&m["id"], w))
                })
                .or_else(|| modes.iter().find(|m| !is(&m["id"], "plan"))),
        };
        match target
            .and_then(|m| m["id"].as_str())
            .filter(|_| plan.is_some())
        {
            Some(target) => self.set_acp_mode(id, target).await,
            None => Err(ApiError::Conflict(
                "this agent has no plan mode to switch to".into(),
            )),
        }
    }

    /// The `propose_plan` call `call_id`, while it waits for its review.
    pub(super) fn pending_plan(
        stored: &StoredSession,
        call_id: &str,
    ) -> Result<ToolCall, ApiError> {
        let Phase::AwaitingApproval { calls, decisions } = &stored.state.phase else {
            return Err(ApiError::Conflict("no plan is waiting for a review".into()));
        };
        calls
            .iter()
            .find(|c| {
                c.id == call_id
                    && c.name == oort_tools::PROPOSE_PLAN
                    && matches!(
                        decisions.get(&c.id),
                        Some(ToolDecision::NeedUserInput { .. })
                    )
            })
            .cloned()
            .ok_or_else(|| ApiError::Conflict("this plan was already reviewed".into()))
    }

    pub async fn resolve_plan(
        &self,
        id: &str,
        call_id: &str,
        req: ResolvePlanRequest,
    ) -> Result<(), ApiError> {
        let stored = self.store.load_state(id).await?;
        let call = Self::pending_plan(&stored, call_id)?;
        let version = plan_mode::review(stored.state.messages(), call_id).version;
        // Checked before anything changes.
        let content = plan_mode::result(&call, &req, version, None)?;
        match req.decision {
            PlanDecision::Cancel => {
                self.answer_plan(id, call_id, ApprovalDecision::Dismiss { content })
                    .await
            }
            PlanDecision::Revise => {
                // Back to exploring, also when the plan came up in Act Mode.
                self.apply_mode(id, SessionMode::Plan).await?;
                self.answer_plan(id, call_id, ApprovalDecision::Answer { content })
                    .await
            }
            PlanDecision::Approve => self.approve_plan(id, &stored, &call, req, version).await,
        }
    }

    async fn approve_plan(
        &self,
        id: &str,
        stored: &StoredSession,
        call: &ToolCall,
        req: ResolvePlanRequest,
        version: usize,
    ) -> Result<(), ApiError> {
        if req.create_worktree {
            super::private::reject_private(id, "a separate worktree")?;
        }
        let workspace = if req.create_worktree {
            Some(self.isolate(id, stored, call).await?)
        } else {
            None
        };
        let content = plan_mode::result(call, &req, version, workspace)?;
        if let Some(policy) = req.approval_policy {
            self.store.set_approval_policy(id, policy).await?;
            if let Some(a) = self.active.lock().await.get(id) {
                a.approval.set(policy);
            }
            self.notify_updated(id).await;
        }
        self.apply_mode(id, SessionMode::Act).await?;
        if req.clear_context {
            let reset = LoopInput::Reset {
                summary: Message::user(summary(stored, &content)),
                message: Message::user(format!(
                    "{}\n\nThe exploration before this point was cleared. Carry out the approved \
                     plan above.",
                    plan_mode::directive(SessionMode::Act, true)
                )),
            };
            self.send(id, reset).await?;
        }
        let steps = plan_mode::approved_steps(&ToolResult::ok(
            &call.id,
            Some(oort_tools::PROPOSE_PLAN),
            content.clone(),
        ));
        self.answer_plan(id, &call.id, ApprovalDecision::Answer { content })
            .await?;
        if let Some(steps) = steps {
            self.hub(id).await.publish(|seq| Envelope::Agent {
                seq,
                event: AgentEvent::PlanUpdated { steps },
            });
        }
        Ok(())
    }

    pub(super) async fn answer_plan(
        &self,
        id: &str,
        call_id: &str,
        decision: ApprovalDecision,
    ) -> Result<(), ApiError> {
        self.private.touch(id);
        self.send(
            id,
            LoopInput::Approval {
                call_id: call_id.to_string(),
                decision,
            },
        )
        .await
    }

    /// Moves a session that waits for a review into a new worktree; its loop restarts with tools
    /// on the new folder. Returns the note about it for the model.
    async fn isolate(
        &self,
        id: &str,
        stored: &StoredSession,
        call: &ToolCall,
    ) -> Result<String, ApiError> {
        let lineage = &stored.meta.lineage;
        if lineage.worktree.is_some() {
            return Err(ApiError::BadRequest(
                "the session already works in its own worktree".into(),
            ));
        }
        let roots = self.local_roots_for_lineage(lineage).await;
        let root = pick_root(&roots, None)?;
        let single = lineage.project_id.is_none();
        let plan = WorktreePlan {
            root_alias: if single {
                String::new()
            } else {
                root.alias.clone()
            },
            source_path: root.path.display().to_string(),
            base_ref: None,
            title_hint: call
                .arguments
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .split_whitespace()
                .take(6)
                .collect::<Vec<_>>()
                .join(" "),
            project_id: lineage.project_id.clone(),
        };
        let rec = create_for_session(&self.registry, id, plan).await?;
        let moved = async {
            self.stop_loop(id).await?;
            self.registry.worktrees.attach_worktree(id, &rec.id).await?;
            Ok::<_, ApiError>(())
        }
        .await;
        if let Err(e) = moved {
            rollback(&self.registry, &rec).await;
            return Err(e);
        }
        self.notify_updated(id).await;
        Ok(format!(
            "The workspace moved: every tool now works in the new worktree. Files you read before \
             are the same there, except for uncommitted changes of the original checkout.\n{}",
            prompt_note(&rec.binding())
        ))
    }

    /// Stops the session's loop, wherever it is, and waits for it: the next input starts it
    /// again from the stored state.
    pub(super) async fn stop_loop(&self, id: &str) -> Result<(), ApiError> {
        let finished = self.active.lock().await.get(id).map(|a| {
            a.cancel.cancel();
            a.finished.clone()
        });
        if let Some(f) = finished
            && tokio::time::timeout(STOP_TIMEOUT, f.cancelled())
                .await
                .is_err()
        {
            return Err(ApiError::Conflict(
                "session loop did not stop in time; try again".into(),
            ));
        }
        self.errors.lock().await.remove(id);
        Ok(())
    }
}

/// What stays of the conversation when the exploration is cleared: what the user asked for, and
/// the plan they approved.
fn summary(stored: &StoredSession, review: &str) -> String {
    const MAX_CHARS: usize = 12_000;
    let from = stored
        .state
        .latest_checkpoint()
        .map(|c| (c.up_to_index, c.summary_message.text()));
    let mut asks: Vec<String> = stored.state.messages()[from.as_ref().map_or(0, |f| f.0)..]
        .iter()
        .filter(|m| m.role == Role::User)
        .map(|m| without_host_blocks(&m.text()))
        .filter(|t| !t.is_empty())
        .collect();
    // The newest requests win when there is too much.
    let mut used = 0;
    asks.reverse();
    asks.retain(|t| {
        used += t.chars().count();
        used <= MAX_CHARS
    });
    asks.reverse();
    let earlier = from
        .map(|(_, text)| format!("{text}\n\n"))
        .unwrap_or_default();
    format!(
        "{earlier}<conversation_summary>\nThe user asked for:\n{}\n\nAfter exploring the code, you \
         proposed a plan with `propose_plan` and the user reviewed it:\n{review}\n</conversation_summary>",
        asks.iter()
            .map(|t| format!("<user_request>\n{t}\n</user_request>"))
            .collect::<Vec<_>>()
            .join("\n"),
    )
}
