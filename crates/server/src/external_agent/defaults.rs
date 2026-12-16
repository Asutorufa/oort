//! The agent-level defaults (`default_model`, `default_thought_level`, `default_mode`) an
//! external-agent session starts from when whoever created it chose none (#235).
//!
//! They are recorded on the session's binding as soon as it is created, so every creation path
//! (the composer, triggers, channels, handoff, session control, …) gets them, a resumed agent
//! session gets them again, and an offline chat shows them. An ACP agent whose options were never
//! probed has no known option ids yet: it gets its defaults recorded on its first connect.

use std::collections::BTreeMap;

use oort_storage::acp::{AcpAgentRecord, AcpSessionBinding, ExternalAgentProtocol};
use serde_json::Value;

use super::driver::{ExternalConfigOption, ExternalConfigValue};
use crate::api::CreateSessionRequest;
use crate::registry::Registry;

/// Codex app-server's model option id (fixed, see `codex_app_server::config`).
pub const CODEX_MODEL: &str = "model";
/// Codex app-server's reasoning effort option id.
pub const CODEX_EFFORT: &str = "reasoning_effort";

/// The agent's model option.
pub fn is_model_option(o: &ExternalConfigOption) -> bool {
    o.category.as_deref() == Some("model") || o.id == "model"
}

/// The agent's thinking / reasoning effort option.
pub fn is_thought_level_option(o: &ExternalConfigOption) -> bool {
    o.category.as_deref() == Some("thought_level")
        || matches!(o.id.as_str(), "thought_level" | "reasoning_effort")
}

fn is_codex(rec: &AcpAgentRecord) -> bool {
    rec.options.protocol == ExternalAgentProtocol::CodexAppServer
}

/// The id of the agent's model option: Codex's is fixed, an ACP agent's comes from its probe.
pub fn model_option_id(rec: &AcpAgentRecord, probed: &[ExternalConfigOption]) -> Option<String> {
    if is_codex(rec) {
        return Some(CODEX_MODEL.into());
    }
    probed
        .iter()
        .find(|o| is_model_option(o))
        .map(|o| o.id.clone())
}

/// Picks one kind of option (model, thought level) out of an agent's options.
type OptionKind = fn(&ExternalConfigOption) -> bool;

/// The agent defaults that `chosen` (option id → value) has no value for, as option id → value.
///
/// Codex app-server takes any model id (one set in `~/.codex/config.toml` may be missing from
/// the account's list) and falls back from an effort its model lacks, so its defaults are taken
/// as they are. An ACP agent's must be accepted by its probed option; one that was never probed
/// gets nothing here.
pub fn missing_defaults(
    rec: &AcpAgentRecord,
    probed: &[ExternalConfigOption],
    chosen: &BTreeMap<String, Value>,
) -> Vec<(String, Value)> {
    let slots: [(Option<&str>, OptionKind, &str); 2] = [
        (
            rec.options.default_model.as_deref(),
            is_model_option,
            CODEX_MODEL,
        ),
        (
            rec.options.default_thought_level.as_deref(),
            is_thought_level_option,
            CODEX_EFFORT,
        ),
    ];
    let mut out = Vec::new();
    for (default, pick, codex_id) in slots {
        let Some(default) = default.map(str::trim).filter(|d| !d.is_empty()) else {
            continue;
        };
        let value = ExternalConfigValue::Id(default.to_string());
        let id = if is_codex(rec) {
            codex_id.to_string()
        } else {
            match probed.iter().find(|o| pick(o)) {
                Some(o) if o.accepts(&value) => o.id.clone(),
                _ => continue,
            }
        };
        // A choice made under any id of the same option wins over the agent default.
        let already = chosen.contains_key(&id)
            || chosen
                .keys()
                .any(|k| probed.iter().any(|o| o.id == *k && pick(o)));
        if !already {
            out.push((id, value.to_json()));
        }
    }
    out
}

/// The mode a new session starts in: the one asked for, else the agent's `default_mode`.
pub fn initial_mode(rec: &AcpAgentRecord, requested: Option<&str>) -> Option<String> {
    requested
        .or(rec.options.default_mode.as_deref())
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(ToString::to_string)
}

/// Records a default the connected agent took, so the binding keeps it from now on.
pub async fn remember(registry: &Registry, session_id: &str, config_id: &str, value: &Value) {
    if let Err(e) = registry
        .acp_agents
        .set_acp_config(session_id, config_id, Some(value))
        .await
    {
        tracing::warn!(session = %session_id, config = %config_id, error = %e, "could not record the agent default");
    }
}

/// Makes `req` start on the same external agent as `binding`, with its mode and the config
/// options the agent still offers (`/new` and session control from an external-agent session).
pub async fn inherit(
    registry: &Registry,
    req: &mut CreateSessionRequest,
    binding: AcpSessionBinding,
) {
    let Some(agent_id) = binding.acp_agent_id.filter(|_| binding.backend == "acp") else {
        return;
    };
    let probed = match registry.acp_agents.get_acp_agent(&agent_id).await {
        Ok(rec) => super::runtime::probed_config(rec.probe.as_ref()).unwrap_or_default(),
        Err(_) => return,
    };
    req.acp_agent_id = Some(agent_id);
    req.acp_mode = binding.acp_mode;
    let config = still_offered(&probed, binding.acp_config);
    req.acp_config = (!config.is_empty()).then_some(config);
}

/// The choices in `config` that the probed options still accept (all of them when unprobed).
fn still_offered(
    probed: &[ExternalConfigOption],
    mut config: BTreeMap<String, Value>,
) -> BTreeMap<String, Value> {
    if !probed.is_empty() {
        config.retain(|id, v| {
            let value = ExternalConfigValue::from_json(v);
            probed
                .iter()
                .any(|o| o.id == *id && value.as_ref().is_some_and(|v| o.accepts(v)))
        });
    }
    config
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::external_agent::driver::{ExternalConfigChoice, ExternalConfigKind};
    use oort_storage::acp::{AcpOptions, AcpTransport};
    use serde_json::json;

    fn agent(protocol: ExternalAgentProtocol) -> AcpAgentRecord {
        let options = AcpOptions {
            protocol,
            default_mode: Some("plan".into()),
            default_model: Some("big".into()),
            default_thought_level: Some("high".into()),
            ..Default::default()
        };
        AcpAgentRecord {
            id: "a1".into(),
            name: "agent".into(),
            enabled: true,
            transport: AcpTransport::Stdio {
                command: "agent".into(),
                args: vec![],
                env: Default::default(),
                inherit_env: true,
                env_remove: vec![],
                cwd_override: None,
            },
            options,
            probe: None,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    fn select(id: &str, category: &str, values: &[&str]) -> ExternalConfigOption {
        ExternalConfigOption {
            id: id.into(),
            name: id.into(),
            description: None,
            category: Some(category.into()),
            kind: ExternalConfigKind::Select {
                current_value: values[0].into(),
                options: values
                    .iter()
                    .map(|v| ExternalConfigChoice {
                        value: (*v).into(),
                        name: (*v).into(),
                        description: None,
                        group: None,
                    })
                    .collect(),
            },
        }
    }

    #[test]
    fn codex_defaults_use_fixed_ids_without_a_probe() {
        let rec = agent(ExternalAgentProtocol::CodexAppServer);
        let got = missing_defaults(&rec, &[], &BTreeMap::new());
        assert_eq!(
            got,
            vec![
                ("model".into(), json!("big")),
                ("reasoning_effort".into(), json!("high"))
            ]
        );
        assert_eq!(initial_mode(&rec, None).as_deref(), Some("plan"));
        assert_eq!(initial_mode(&rec, Some("auto")).as_deref(), Some("auto"));
    }

    #[test]
    fn acp_defaults_follow_the_probed_option_ids() {
        let rec = agent(ExternalAgentProtocol::Acp);
        assert!(missing_defaults(&rec, &[], &BTreeMap::new()).is_empty());
        let probed = vec![
            select("llm", "model", &["small", "big"]),
            select("thought_level", "thought_level", &["low", "high"]),
        ];
        let got = missing_defaults(&rec, &probed, &BTreeMap::new());
        assert_eq!(
            got,
            vec![
                ("llm".into(), json!("big")),
                ("thought_level".into(), json!("high"))
            ]
        );
        assert_eq!(model_option_id(&rec, &probed).as_deref(), Some("llm"));
    }

    #[test]
    fn a_creator_choice_or_an_unknown_value_is_left_alone() {
        let rec = agent(ExternalAgentProtocol::Acp);
        let probed = vec![
            select("llm", "model", &["small", "big"]),
            select("effort", "thought_level", &["low", "medium"]),
        ];
        let chosen = BTreeMap::from([("llm".to_string(), json!("small"))]);
        // The model was chosen; `high` is not an effort this agent offers.
        assert!(missing_defaults(&rec, &probed, &chosen).is_empty());
    }

    #[test]
    fn inherited_config_keeps_what_the_agent_still_offers() {
        let probed = vec![select("llm", "model", &["small", "big"])];
        let config = BTreeMap::from([
            ("llm".to_string(), json!("big")),
            ("gone".to_string(), json!("x")),
            ("bad".to_string(), json!({})),
        ]);
        let kept = still_offered(&probed, config.clone());
        assert_eq!(kept, BTreeMap::from([("llm".to_string(), json!("big"))]));
        assert_eq!(still_offered(&[], config.clone()), config);
    }
}
