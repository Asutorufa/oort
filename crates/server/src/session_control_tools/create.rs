//! `create_session`.

use async_trait::async_trait;
use oort_agent::{Lineage, LocalTool, MemoryScope, Tool, ToolContext, ToolError, ToolOutput};
use oort_llm::ToolDefinition;
use oort_tools::Group;
use serde_json::{Value, json};

use super::messaging::{record_reply_peer, with_sender_header};
use super::{CREATE_SESSION, SessionControlScope, optional_nonempty_str, require_scope};
use crate::api::CreateSessionRequest;
use crate::config::SessionConfig;
use crate::external_agent::TargetScope;
use crate::manager::ACP_PROVIDER;

/// The tool groups a native child takes over from its native caller (#320), so that it can
/// answer with `send_message`. `None` when there are none to take over.
///
/// The child knows neither the caller's bot nor its preset folders, so it does not get a group
/// that would reach further without them:
/// - `workspace` without a root, or when a folder of the caller is read-only (a Project adds the
///   group, with its own roots, by itself);
/// - `memory` when the caller's bot may not read the shared notebook.
fn inherited_groups(
    caller: &Lineage,
    cfg: &SessionConfig,
    has_workspace_root: bool,
) -> Option<Vec<String>> {
    let workspace = has_workspace_root && !caller.workspace_roots.iter().any(|r| r.read_only);
    let memory = cfg
        .memory
        .as_ref()
        .is_none_or(|m| m.scope != MemoryScope::BotOnly);
    let groups: Vec<String> = caller
        .builtin_groups
        .iter()
        .filter(|g| workspace || *g != Group::Workspace.as_str())
        .filter(|g| memory || *g != Group::Memory.as_str())
        .cloned()
        .collect();
    (!groups.is_empty()).then_some(groups)
}

pub struct CreateSessionTool {
    pub scope: Option<SessionControlScope>,
}

impl Tool for CreateSessionTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::new(
            CREATE_SESSION,
            "Create a new Oort session (native, ACP, or codex app-server), optionally kicking \
             off an initial turn with `message`. If no `acp_agent_id`, `preset_id`, or \
             `provider_id` is specified, inherits the caller session's backend.",
            json!({
                "type": "object",
                "properties": {
                    "title": {
                        "type": "string",
                        "description": "Optional session title."
                    },
                    "project_id": {
                        "type": "string",
                        "description": "Optional project ID (defaults to and is restricted to the caller's project when SameProject isolation is active)."
                    },
                    "preset_id": {
                        "type": "string",
                        "description": "Optional native preset ID."
                    },
                    "provider_id": {
                        "type": "string",
                        "description": "Optional native provider ID."
                    },
                    "model": {
                        "type": "string",
                        "description": "Optional model override (on an external agent: its model config option)."
                    },
                    "acp_agent_id": {
                        "type": "string",
                        "description": "Optional external ACP / codex app-server agent ID."
                    },
                    "workspace_root": {
                        "type": "string",
                        "description": "Optional workspace root path."
                    },
                    "message": {
                        "type": "string",
                        "description": "Optional initial user prompt; when provided, starts the first turn immediately."
                    }
                }
            }),
        )
    }

    fn is_read_only(&self) -> bool {
        false
    }
}

#[async_trait]
impl LocalTool for CreateSessionTool {
    async fn run(&self, args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let scope = require_scope(&self.scope)?;
        scope.check_lifecycle()?;
        let m = scope.upgrade()?;

        let requested_project = optional_nonempty_str(&args, "project_id");
        let project_id = match scope.target_scope {
            TargetScope::SameProject => {
                if let Some(pid) = requested_project.as_deref()
                    && Some(pid) != scope.project_id.as_deref()
                {
                    return Err(ToolError::Failed(format!(
                        "access denied: cannot create a session in project `{pid}` outside caller's project scope"
                    )));
                }
                scope.project_id.clone()
            }
            TargetScope::All => requested_project.or_else(|| scope.project_id.clone()),
        };

        let acp_agent_id = optional_nonempty_str(&args, "acp_agent_id");
        let preset_id = optional_nonempty_str(&args, "preset_id");
        let mut provider_id = optional_nonempty_str(&args, "provider_id");
        let mut model = optional_nonempty_str(&args, "model");
        let mut workspace_root = optional_nonempty_str(&args, "workspace_root");
        let mut inherited = None;
        let mut builtin_groups = None;
        let mut workspace_ssh_host_id = None;
        let mut remote_node_id = None;

        // Inherit backend & workspace defaults from the caller session when omitted.
        if acp_agent_id.is_none()
            && preset_id.is_none()
            && provider_id.is_none()
            && let Ok(caller) = m.store().load_state(&scope.caller_session_id).await
        {
            if workspace_root.is_none() {
                workspace_root = caller.meta.lineage.workspace_root.clone();
            }
            // The path is one on the caller's node (#322); its agent, if it has one, runs there.
            remote_node_id = caller.meta.lineage.remote_node_id.clone();
            if caller.meta.provider == ACP_PROVIDER {
                // The caller's agent, with its mode and config options.
                inherited = m
                    .registry()
                    .acp_agents
                    .acp_binding(&scope.caller_session_id)
                    .await
                    .ok();
            } else if let Ok(cfg) =
                serde_json::from_value::<SessionConfig>(caller.meta.config.clone())
            {
                builtin_groups =
                    inherited_groups(&caller.meta.lineage, &cfg, workspace_root.is_some());
                // The path is one on the caller's host.
                workspace_ssh_host_id = caller.meta.lineage.workspace_ssh_host_id.clone();
                provider_id = cfg.provider_id;
                if model.is_none() {
                    model = Some(cfg.model);
                }
            }
        }

        let message = match optional_nonempty_str(&args, "message") {
            Some(text) => Some(with_sender_header(&m, &scope.caller_session_id, &text).await),
            None => None,
        };
        let has_message = message.is_some();
        let next_depth = scope.spawn_depth.saturating_add(1);
        let mut req = CreateSessionRequest {
            title: optional_nonempty_str(&args, "title"),
            project_id,
            preset_id,
            provider_id,
            model,
            acp_agent_id,
            workspace_root,
            workspace_ssh_host_id,
            remote_node_id,
            builtin_groups,
            message,
            spawn_depth: next_depth,
            ..CreateSessionRequest::default()
        };
        if let Some(binding) = inherited {
            crate::external_agent::defaults::inherit(m.registry(), &mut req, binding).await;
        }
        // An external agent's model is one of its config options.
        if let (Some(agent_id), Some(model)) = (req.acp_agent_id.clone(), req.model.take()) {
            let rec = m
                .registry()
                .acp_agents
                .get_acp_agent(&agent_id)
                .await
                .map_err(|e| ToolError::Failed(e.to_string()))?;
            let probed = crate::external_agent::runtime::probed_config(rec.probe.as_ref())
                .unwrap_or_default();
            // An agent that was never probed: the usual id, checked when it connects.
            let model_id = match crate::external_agent::defaults::model_option_id(&rec, &probed) {
                Some(id) => id,
                None if probed.is_empty() => "model".into(),
                None => {
                    return Err(ToolError::Failed(format!(
                        "agent `{}` has no model option: leave `model` out",
                        rec.name
                    )));
                }
            };
            req.acp_config
                .get_or_insert_default()
                .insert(model_id, Value::String(model));
        }

        let session_id = m
            .create(req)
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;

        record_reply_peer(&m, &session_id, &scope.caller_session_id).await;

        let payload = json!({
            "session_id": session_id,
            "caller_session_id": scope.caller_session_id,
            "status": if has_message { "running" } else { "idle" },
            "spawn_depth": next_depth,
        });
        serde_json::to_string(&payload)
            .map(ToolOutput::ok)
            .map_err(|e| ToolError::Failed(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bots::MemoryPolicy;
    use oort_agent::WorkspaceRootSpec;

    fn groups(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    fn config(memory: Option<MemoryScope>) -> SessionConfig {
        let mut cfg: SessionConfig = serde_json::from_value(json!({
            "provider": "mock",
            "model": "mock-model",
            "max_context_tokens": 1000,
        }))
        .unwrap();
        cfg.memory = memory.map(|scope| MemoryPolicy {
            bot_id: "bot".into(),
            scope,
        });
        cfg
    }

    #[test]
    fn a_child_inherits_groups_but_no_wider_reach() {
        let mut caller = Lineage {
            builtin_groups: groups(&["memory", "workspace", "session_control"]),
            ..Lineage::default()
        };
        assert_eq!(
            inherited_groups(&caller, &config(None), true),
            Some(caller.builtin_groups.clone())
        );
        assert_eq!(
            inherited_groups(&caller, &config(Some(MemoryScope::Custom)), false),
            Some(groups(&["memory", "session_control"]))
        );
        assert_eq!(
            inherited_groups(&caller, &config(Some(MemoryScope::BotOnly)), true),
            Some(groups(&["workspace", "session_control"]))
        );
        caller.workspace_roots = vec![WorkspaceRootSpec {
            path: "/data".into(),
            alias: None,
            is_primary: true,
            read_only: true,
        }];
        assert_eq!(
            inherited_groups(&caller, &config(None), true),
            Some(groups(&["memory", "session_control"]))
        );
        assert_eq!(
            inherited_groups(&Lineage::default(), &config(None), true),
            None
        );
    }
}
