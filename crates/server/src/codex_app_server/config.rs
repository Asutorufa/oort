//! Composer config options, Oort modes, and capability mapping for `codex app-server` (#176).

use oort_codex_app_server::protocol::ModelInfo;
use serde_json::{Value, json};

use crate::external_agent::driver::{
    ExternalCapabilities, ExternalConfigChoice, ExternalConfigKind, ExternalConfigOption,
    ExternalModeInfo, ExternalModeState, ExternalPromptCapabilities, GoalActionKind,
    GoalCapability,
};

/// Builds Oort-compatible [`ExternalConfigOption`] entries from Codex's `model/list` and session
/// policy settings so Oort's existing composer pickers work unchanged.
pub fn build_config_options(
    models: &[ModelInfo],
    current_model: Option<&str>,
    current_effort: Option<&str>,
    approval_policy: &str,
    sandbox: &str,
    plan_mode: Option<bool>,
) -> Vec<ExternalConfigOption> {
    let mut out = Vec::new();
    let visible: Vec<&ModelInfo> = models.iter().filter(|m| !m.hidden).collect();
    if !visible.is_empty() {
        // A model set outside Oort (e.g. `model` in `~/.codex/config.toml`) may be missing from
        // this account's list; it is still what turns run with, so show it instead of
        // silently displaying a different default.
        let unlisted = current_model.filter(|id| !visible.iter().any(|m| m.effective_id() == *id));
        let selected_model = current_model
            .map(ToString::to_string)
            .or_else(|| {
                visible
                    .iter()
                    .find(|m| m.is_default)
                    .map(|m| m.effective_id().to_string())
            })
            .unwrap_or_else(|| visible[0].effective_id().to_string());
        let mut choices: Vec<ExternalConfigChoice> = visible
            .iter()
            .map(|m| ExternalConfigChoice {
                value: m.effective_id().to_string(),
                name: m.effective_name().to_string(),
                description: m.description.clone(),
                group: None,
            })
            .collect();
        if let Some(id) = unlisted {
            choices.insert(
                0,
                ExternalConfigChoice {
                    value: id.to_string(),
                    name: id.to_string(),
                    description: Some(
                        "Set in the Codex config; not in this account's model list".into(),
                    ),
                    group: None,
                },
            );
        }
        out.push(ExternalConfigOption {
            id: "model".into(),
            name: "Model".into(),
            description: Some("Codex model used for turns".into()),
            category: Some("model".into()),
            kind: ExternalConfigKind::Select {
                current_value: selected_model.clone(),
                options: choices,
            },
        });

        if let Some(m) = visible.iter().find(|m| m.effective_id() == selected_model)
            && !m.supported_reasoning_efforts.is_empty()
        {
            let selected_effort = current_effort
                .filter(|e| {
                    m.supported_reasoning_efforts
                        .iter()
                        .any(|o| o.reasoning_effort == *e)
                })
                .map(ToString::to_string)
                .or_else(|| m.default_reasoning_effort.clone())
                .unwrap_or_else(|| m.supported_reasoning_efforts[0].reasoning_effort.clone());
            let effort_choices = m
                .supported_reasoning_efforts
                .iter()
                .map(|o| ExternalConfigChoice {
                    value: o.reasoning_effort.clone(),
                    name: o.reasoning_effort.clone(),
                    description: o.description.clone(),
                    group: None,
                })
                .collect();
            out.push(ExternalConfigOption {
                id: "reasoning_effort".into(),
                name: "Reasoning effort".into(),
                description: Some("Depth of reasoning for this model".into()),
                category: Some("thought_level".into()),
                kind: ExternalConfigKind::Select {
                    current_value: selected_effort,
                    options: effort_choices,
                },
            });
        }
    }

    if let Some(plan) = plan_mode {
        let choice = |value: &str, name: &str, description: &str| ExternalConfigChoice {
            value: value.into(),
            name: name.into(),
            description: Some(description.into()),
            group: None,
        };
        out.push(ExternalConfigOption {
            id: "collaboration_mode".into(),
            name: "Collaboration".into(),
            description: Some("Plan mode makes Codex plan before changing anything".into()),
            // Not "mode": a mode-category option replaces the header's mode picker.
            category: None,
            kind: ExternalConfigKind::Select {
                current_value: if plan { "plan" } else { "default" }.into(),
                options: vec![
                    choice("default", "Default", "Work on the task directly"),
                    choice("plan", "Plan", "Plan first, then ask before implementing"),
                ],
            },
        });
    }

    out.push(ExternalConfigOption {
        id: "approval_policy".into(),
        name: "Approval policy".into(),
        description: Some("When Codex requests command or edit approval".into()),
        category: Some("approval".into()),
        kind: ExternalConfigKind::Select {
            current_value: approval_policy.to_string(),
            options: vec![
                ExternalConfigChoice {
                    value: "on-request".into(),
                    name: "On request".into(),
                    description: Some("Ask before running privileged commands or edits".into()),
                    group: None,
                },
                ExternalConfigChoice {
                    value: "untrusted".into(),
                    name: "Untrusted".into(),
                    description: Some("Prompt for untrusted commands".into()),
                    group: None,
                },
                ExternalConfigChoice {
                    value: "never".into(),
                    name: "Never".into(),
                    description: Some("Run without prompting within sandbox policy".into()),
                    group: None,
                },
            ],
        },
    });

    out.push(ExternalConfigOption {
        id: "sandbox".into(),
        name: "Sandbox".into(),
        description: Some("Filesystem & execution sandbox policy".into()),
        category: Some("sandbox".into()),
        kind: ExternalConfigKind::Select {
            current_value: sandbox.to_string(),
            options: vec![
                ExternalConfigChoice {
                    value: "workspace-write".into(),
                    name: "Workspace write".into(),
                    description: Some("Allow writes inside the workspace".into()),
                    group: None,
                },
                ExternalConfigChoice {
                    value: "read-only".into(),
                    name: "Read only".into(),
                    description: Some("Restrict agent to read-only inspection".into()),
                    group: None,
                },
                ExternalConfigChoice {
                    value: "danger-full-access".into(),
                    name: "Full access".into(),
                    description: Some("Disable sandbox restrictions".into()),
                    group: None,
                },
            ],
        },
    });

    out
}

/// Default Oort mode list mapped onto Codex `approvalPolicy` + `sandbox`.
pub fn default_mode_state(current_mode: &str) -> ExternalModeState {
    ExternalModeState::new(
        current_mode,
        vec![
            ExternalModeInfo {
                id: "default".into(),
                name: "Default".into(),
                description: Some("Workspace write with approvals on request".into()),
            },
            ExternalModeInfo {
                id: "read-only".into(),
                name: "Read-only".into(),
                description: Some("Read-only sandbox with approvals on request".into()),
            },
            ExternalModeInfo {
                id: "auto".into(),
                name: "Auto".into(),
                description: Some("Workspace write without interactive prompts".into()),
            },
            ExternalModeInfo {
                id: "full-access".into(),
                name: "Full access".into(),
                description: Some("Unrestricted access without prompts".into()),
            },
        ],
    )
}

pub fn mode_to_codex_policies(mode: &str) -> (&'static str, &'static str) {
    match mode {
        "read-only" | "plan" => ("on-request", "read-only"),
        "auto" => ("never", "workspace-write"),
        "full-access" | "danger-full-access" => ("never", "danger-full-access"),
        _ => ("on-request", "workspace-write"),
    }
}

pub fn sandbox_policy_json(sandbox: &str, cwd: &str) -> Value {
    match sandbox {
        "read-only" => json!({ "type": "readOnly" }),
        "danger-full-access" => json!({ "type": "dangerFullAccess" }),
        _ => json!({
            "type": "workspaceWrite",
            "writableRoots": [cwd],
            "networkAccess": false
        }),
    }
}

/// The capability flags the UI reads for a Codex agent, the same whether it comes from the probe
/// or from a live session (`list` / `fork` show the session list and fork actions).
pub fn capabilities_json(supports_image: bool) -> Value {
    json!({
        "protocol": "codex_app_server",
        "load_session": true,
        "image": supports_image,
        "audio": false,
        "embedded_context": true,
        "mcp_http": true,
        "mcp_sse": false,
        "list": true,
        "fork": true,
        "resume": true,
        "close": true,
        "logout": true,
        "steering": true,
        "goal": true,
    })
}

pub fn codex_capabilities(models: &[ModelInfo]) -> ExternalCapabilities {
    let supports_image = models
        .iter()
        .any(|m| m.input_modalities.iter().any(|x| x == "image"));
    ExternalCapabilities {
        steering: true,
        load_session: true,
        fork_session: true,
        close_session: true,
        prompt: ExternalPromptCapabilities {
            image: supports_image,
            embedded_context: true,
            audio: false,
        },
        goal: Some(GoalCapability {
            version: 1,
            control_method: Some("thread/goal/set".into()),
            actions: vec![
                GoalActionKind::Set,
                GoalActionKind::Pause,
                GoalActionKind::Resume,
                GoalActionKind::Clear,
            ],
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_missing_from_the_account_list_is_still_shown_as_selected() {
        let models: Vec<ModelInfo> = serde_json::from_value(serde_json::json!([
            { "id": "luna", "displayName": "Luna", "isDefault": true },
        ]))
        .unwrap();
        let opts =
            build_config_options(&models, Some("sol"), None, "on-request", "read-only", None);
        let ExternalConfigKind::Select {
            current_value,
            options,
        } = &opts[0].kind
        else {
            panic!("model option is a select");
        };
        assert_eq!(current_value, "sol");
        let values: Vec<_> = options.iter().map(|c| c.value.as_str()).collect();
        assert_eq!(values, ["sol", "luna"]);

        let opts = build_config_options(&models, None, None, "on-request", "read-only", None);
        let ExternalConfigKind::Select { current_value, .. } = &opts[0].kind else {
            panic!("model option is a select");
        };
        assert_eq!(current_value, "luna");
    }
}
