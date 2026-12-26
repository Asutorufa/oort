//! Importing a share file: a dry run says what it asks for and what is missing here; the import
//! itself gives it nothing that was not named in the request.

use axum::extract::{Json, Query, State};
use oort_agent::{ApprovalPolicyKind, PresetRecord, SkillRecord};
use oort_share::ShareBundle;
use oort_share::schema::{AgentPayload, Payload, PromptPayload};
use oort_storage::backup::ConflictStrategy;
use oort_tools::Group;
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use super::AppState;
use crate::api::ApiError;
use crate::bots::look;
use crate::config_api::{BotInput, PresetInput, SkillInput};
use crate::manager::SessionManager;

#[derive(Debug, Deserialize)]
pub(super) struct Params {
    #[serde(default)]
    dry_run: bool,
}

/// What the person allows. Everything that is not here stays off.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Grants {
    builtin_groups: Vec<String>,
    /// By name.
    mcp_servers: Vec<String>,
    /// By name.
    skills: Vec<String>,
    approval_policy: Option<ApprovalPolicyKind>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ImportRequest {
    bundle: ShareBundle,
    #[serde(default)]
    strategy: ConflictStrategy,
    /// Another name than the one in the file.
    #[serde(default)]
    name: Option<String>,
    /// The provider to use here; suggested from the file's model when absent.
    #[serde(default)]
    provider_id: Option<String>,
    /// Empty: the provider's default model.
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    grants: Grants,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Action {
    Create,
    Overwrite,
    Rename,
    Skip,
}

/// One thing the file asks for by name.
#[derive(Debug, Serialize)]
struct Wanted {
    name: String,
    /// It exists here (for a tool group: this version knows it).
    available: bool,
    /// It reaches files, commands, other sessions, the configuration or an outside service.
    sensitive: bool,
    granted: bool,
}

#[derive(Debug, Default, Serialize)]
struct ProviderMatch {
    /// The provider this import would use (`None`: one has to be chosen).
    provider_id: Option<String>,
    model: String,
    /// Whether the provider is of the vendor the file was made for.
    same_vendor: bool,
}

#[derive(Debug, Serialize)]
pub(super) struct Report {
    dry_run: bool,
    kind: oort_share::ShareKind,
    action: Action,
    /// The name it has, or would have, here.
    name: String,
    /// Something here already has that name.
    conflict: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    provider: Option<ProviderMatch>,
    builtin_groups: Vec<Wanted>,
    mcp_servers: Vec<Wanted>,
    skills: Vec<Wanted>,
    /// Which tool calls ask first, as the file has it and as it would be.
    #[serde(skip_serializing_if = "Option::is_none")]
    requested_approval: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    approval_policy: Option<&'static str>,
    /// Of what was created or changed.
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<String>,
}

pub(super) async fn import(
    State(m): State<AppState>,
    Query(p): Query<Params>,
    Json(req): Json<ImportRequest>,
) -> Result<Json<Report>, ApiError> {
    let payload = req.bundle.payload.clone();
    let report = match payload {
        Payload::Agent(agent) => import_agent(&m, req, &agent, p.dry_run).await?,
        Payload::Prompt(prompt) => import_prompt(&m, req, &prompt, p.dry_run).await?,
    };
    Ok(Json(report))
}

/// `(what happens, the name used)` for `name` when `taken` says which names exist.
fn settle(
    name: &str,
    strategy: ConflictStrategy,
    taken: impl Fn(&str) -> bool,
) -> (Action, String) {
    if !taken(name) {
        return (Action::Create, name.to_string());
    }
    match strategy {
        ConflictStrategy::Skip => (Action::Skip, name.to_string()),
        ConflictStrategy::Overwrite => (Action::Overwrite, name.to_string()),
        ConflictStrategy::Rename => {
            let free = (2..)
                .map(|n| format!("{name}-{n}"))
                .find(|n| !taken(n))
                .unwrap_or_default();
            (Action::Rename, free)
        }
    }
}

/// Groups that reach beyond the conversation.
fn is_sensitive(g: Group) -> bool {
    !matches!(g, Group::CoreUx | Group::Memory | Group::Utilities)
}

/// A value of one of our enums, or its default when this version does not know it.
fn known<T: DeserializeOwned + Default>(name: &str) -> T {
    serde_json::from_value(serde_json::Value::String(name.to_string())).unwrap_or_default()
}

async fn import_agent(
    m: &SessionManager,
    req: ImportRequest,
    agent: &AgentPayload,
    dry_run: bool,
) -> Result<Report, ApiError> {
    let reg = m.registry();
    let meta = &req.bundle.meta;
    let presets = reg.config.list_presets().await?;
    let same = |n: &str| {
        presets
            .iter()
            .find(|p| p.name.to_lowercase() == n.to_lowercase())
    };
    let wanted_name = req.name.as_deref().unwrap_or(&meta.name).trim();
    if wanted_name.is_empty() {
        return Err(ApiError::BadRequest("`name` is required".into()));
    }
    let conflict = same(wanted_name).is_some();
    let (action, name) = settle(wanted_name, req.strategy, |n| same(n).is_some());

    // ----- the model -----
    let providers = reg.config.list_providers().await?;
    let vendor = agent.model.vendor.as_deref();
    let chosen = match &req.provider_id {
        Some(id) => Some(
            providers
                .iter()
                .find(|p| p.id == *id)
                .ok_or_else(|| ApiError::BadRequest(format!("unknown provider {id}")))?,
        ),
        None => {
            let mut enabled = providers.iter().filter(|p| p.is_enabled);
            match vendor {
                Some(v) => enabled
                    .clone()
                    .find(|p| p.vendor_id() == v)
                    .or_else(|| enabled.next()),
                None => enabled.next(),
            }
        }
    };
    let same_vendor = chosen.is_some_and(|p| vendor == Some(p.vendor_id()));
    let model = match &req.model {
        Some(model) => model.trim().to_string(),
        // Another vendor does not have the model it was made for.
        None if same_vendor => agent.model.model.clone(),
        None => String::new(),
    };

    // ----- what it asks for -----
    let builtin_groups: Vec<Wanted> = agent
        .builtin_groups
        .iter()
        .map(|name| {
            let group = Group::parse(name);
            Wanted {
                available: group.is_some(),
                sensitive: group.is_none_or(is_sensitive),
                granted: group.is_some() && req.grants.builtin_groups.contains(name),
                name: name.clone(),
            }
        })
        .collect();
    let servers = reg.config.list_mcp_servers().await?;
    let server_id = |name: &str| {
        servers
            .iter()
            .find(|s| s.name == name)
            .map(|s| s.id.clone())
    };
    // A cap may name servers new chats do not start with.
    let mcp_servers: Vec<Wanted> = req
        .bundle
        .dependencies
        .mcp_servers
        .iter()
        .chain(&agent.mcp_servers)
        .fold(Vec::new(), |mut names: Vec<&String>, n| {
            if !names.contains(&n) {
                names.push(n);
            }
            names
        })
        .into_iter()
        .map(|name| Wanted {
            available: server_id(name).is_some(),
            sensitive: true,
            granted: server_id(name).is_some() && req.grants.mcp_servers.contains(name),
            name: name.clone(),
        })
        .collect();
    let local_skills = reg.skills.list().await?;
    let skill_id = |name: &str| {
        local_skills
            .iter()
            .find(|s| s.name == name)
            .map(|s| s.id.clone())
    };
    let skills: Vec<Wanted> = agent
        .skills
        .iter()
        .map(|name| Wanted {
            available: skill_id(name).is_some(),
            sensitive: false,
            granted: skill_id(name).is_some() && req.grants.skills.contains(name),
            name: name.clone(),
        })
        .collect();
    let approval = req.grants.approval_policy.unwrap_or_default();

    let granted = |list: &[Wanted]| -> Vec<String> {
        list.iter()
            .filter(|w| w.granted)
            .map(|w| w.name.clone())
            .collect()
    };
    let mut report = Report {
        dry_run,
        kind: req.bundle.kind,
        action,
        conflict,
        provider: Some(ProviderMatch {
            provider_id: chosen.map(|p| p.id.clone()),
            model: model.clone(),
            same_vendor,
        }),
        requested_approval: Some(agent.approval_policy.clone()).filter(|p| !p.is_empty()),
        approval_policy: Some(approval.as_str()),
        id: None,
        name: name.clone(),
        builtin_groups,
        mcp_servers,
        skills,
    };
    if dry_run || action == Action::Skip {
        return Ok(report);
    }

    let provider = chosen
        .ok_or_else(|| ApiError::BadRequest("choose a provider: none is set up here yet".into()))?;
    let ids = |names: &[String]| {
        names
            .iter()
            .filter_map(|n| server_id(n))
            .collect::<Vec<_>>()
    };
    let bot = match &agent.persona {
        None => BotInput {
            is_bot: Some(false),
            ..BotInput::default()
        },
        Some(p) => {
            // A picture is only taken from the file itself, never from an address it names.
            let avatar = p.avatar_ref.clone().filter(|r| {
                p.avatar_kind.as_deref() != Some("image") || super::pictures::importable(r)
            });
            BotInput {
                is_bot: Some(true),
                display_name: Some(Some(p.display_name.clone())),
                avatar_kind: Some(p.avatar_kind.clone().filter(|_| avatar.is_some())),
                avatar_ref: Some(avatar),
                bio: Some(p.bio.clone()),
                memory_scope: Some(known(&p.memory_scope)),
                allowed_tools: Some(p.allowed_tools.as_ref().map(|names| {
                    names
                        .iter()
                        .filter(|n| Group::parse(n).is_some())
                        .cloned()
                        .collect()
                })),
                allowed_mcp_servers: Some(p.allowed_mcp_servers.as_deref().map(ids)),
                // One this version does not know is left out.
                accent: Some(p.accent.clone().filter(|a| look::check_accent(a).is_ok())),
                chat_scene: Some(
                    p.chat_scene
                        .clone()
                        .filter(|s| look::check_scene(s).is_ok()),
                ),
                ..BotInput::default()
            }
        }
    };
    let input = PresetInput {
        name: Some(name),
        description: Some(meta.description.clone()),
        provider_id: Some(provider.id.clone()),
        model: Some(model),
        system_prompt: Some(agent.system_prompt.clone()),
        mcp_server_ids: Some(ids(&granted(&report.mcp_servers))),
        builtin_tools: Some(false),
        approval_policy: Some(approval),
        skill_ids: Some(
            granted(&report.skills)
                .iter()
                .filter_map(|n| skill_id(n))
                .collect(),
        ),
        builtin_groups: Some(granted(&report.builtin_groups)),
        reasoning_effort: Some(known(&agent.model.reasoning_effort)),
        visuals: Some(known(&agent.visuals)),
        session_mode: Some(known(&agent.session_mode)),
        bot,
        ..PresetInput::default()
    };
    let current = same(wanted_name).filter(|_| action == Action::Overwrite);
    let rec = save_preset(m, input, current).await?;
    report.id = Some(rec.id);
    Ok(report)
}

async fn save_preset(
    m: &SessionManager,
    input: PresetInput,
    current: Option<&PresetRecord>,
) -> Result<PresetRecord, ApiError> {
    let cfg = &m.registry().config;
    let rec = match current {
        Some(cur) => {
            let rec = input.apply(cur)?;
            cfg.update_preset(&rec).await?;
            rec
        }
        None => {
            let rec = input.create()?;
            cfg.create_preset(&rec).await?;
            rec
        }
    };
    Ok(rec)
}

/// A name a skill can have (`Code review!` → `code-review`).
fn skill_name(name: &str) -> String {
    if oort_skills::valid_name(name) {
        return name.to_string();
    }
    let ascii: String = name
        .chars()
        .map(|c| if c.is_ascii() { c } else { ' ' })
        .collect();
    let mut slug = oort_share::file_stem(&ascii);
    slug.truncate(60);
    let slug = slug.trim_matches('-');
    // What `file_stem` answers when nothing is left.
    if slug == "conversation" && !ascii.to_ascii_lowercase().contains("conversation") {
        return "prompt".into();
    }
    slug.to_string()
}

async fn import_prompt(
    m: &SessionManager,
    req: ImportRequest,
    prompt: &PromptPayload,
    dry_run: bool,
) -> Result<Report, ApiError> {
    let reg = m.registry();
    let meta = &req.bundle.meta;
    let skills = reg.skills.list().await?;
    let same = |n: &str| skills.iter().find(|s| s.name == n);
    let wanted = skill_name(req.name.as_deref().unwrap_or(&meta.name).trim());
    let conflict = same(&wanted).is_some();
    let (action, name) = settle(&wanted, req.strategy, |n| same(n).is_some());
    let mut report = Report {
        dry_run,
        kind: req.bundle.kind,
        action,
        name: name.clone(),
        conflict,
        provider: None,
        builtin_groups: Vec::new(),
        mcp_servers: Vec::new(),
        skills: Vec::new(),
        requested_approval: None,
        approval_policy: None,
        id: None,
    };
    let current = same(&wanted).filter(|_| action == Action::Overwrite);
    if current.is_some_and(|s| !s.is_editable()) {
        return Err(ApiError::Conflict(format!(
            "`{wanted}` comes from a file or a plugin and cannot be overwritten: import it under another name"
        )));
    }
    if dry_run || action == Action::Skip {
        return Ok(report);
    }
    let description = match meta.description.trim() {
        "" => meta.name.trim(),
        text => text,
    };
    let input = SkillInput {
        name: Some(name),
        description: Some(description.to_string()),
        body: Some(prompt.prompt.clone()),
        allowed_tools: Some(prompt.suggested_tools.clone()),
        tags: Some(meta.tags.clone()),
        user_invocable: Some(true),
        argument_hint: Some(prompt.argument_hint.clone().unwrap_or_default()),
        ..SkillInput::default()
    };
    let store = reg.skills.store();
    let rec: SkillRecord = match current {
        Some(cur) => {
            let rec = input.apply(&store.get_skill(&cur.id).await?)?;
            store.update_skill(&rec).await?;
            rec
        }
        None => {
            let rec = input.create()?;
            store.create_skill(&rec).await?;
            rec
        }
    };
    report.id = Some(rec.id);
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        let taken = |n: &str| ["mia", "mia-2"].contains(&n);
        let name = |s| settle("mia", s, taken);
        assert_eq!(
            name(ConflictStrategy::Rename),
            (Action::Rename, "mia-3".into())
        );
        assert_eq!(name(ConflictStrategy::Skip).0, Action::Skip);
        assert_eq!(name(ConflictStrategy::Overwrite).0, Action::Overwrite);
        assert_eq!(
            settle("bob", ConflictStrategy::Skip, taken).0,
            Action::Create
        );

        assert_eq!(skill_name("review"), "review");
        assert_eq!(skill_name("Code Review!"), "code-review");
        assert_eq!(skill_name("レビュー"), "prompt");
        assert!(oort_skills::valid_name(&skill_name(
            &"Long name ".repeat(20)
        )));
    }
}
