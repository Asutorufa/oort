//! `/` commands: deterministic, zero-token controls, listed together with invocable skills
//! and MCP prompts.

use std::collections::BTreeMap;

use oort_agent::{ApprovalPolicyKind, SkillExecutionMode};
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::api::{ApiError, CreateSessionRequest, InputRequest, PatchSessionRequest};
use crate::manager::SessionManager;

#[derive(Debug, Clone, Serialize)]
pub struct CommandArgument {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub required: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct CommandInfo {
    pub name: String,
    /// `command` (built in), `skill`, or `mcp_prompt`.
    pub kind: &'static str,
    pub description: String,
    pub argument_hint: Option<String>,
    /// Skills in `subagent` mode run in an isolated subagent.
    pub subagent: bool,
    /// Commands that only make sense inside a session.
    pub needs_session: bool,
    /// MCP server name for `mcp_prompt` entries.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    /// Raw MCP prompt name for `mcp_prompt` entries.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt_name: Option<String>,
    /// Structured prompt arguments for `mcp_prompt` entries.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub arguments: Vec<CommandArgument>,
}

const BUILTINS: [(&str, &str, Option<&str>, bool); 5] = [
    (
        "compact",
        "Summarize the conversation so far to free up context",
        None,
        true,
    ),
    (
        "approval",
        "Switch the approval policy",
        Some("<auto|readonly|ask>"),
        true,
    ),
    ("stop", "Stop the agent now", None, true),
    (
        "export",
        "Export this conversation as Markdown or JSON",
        Some("[md|json] [--thinking] [--tools]"),
        true,
    ),
    (
        "new",
        "Start a new chat (optionally from a preset)",
        Some("[preset]"),
        false,
    ),
];

pub async fn list(m: &SessionManager) -> Result<Vec<CommandInfo>, ApiError> {
    let mut out: Vec<CommandInfo> = BUILTINS
        .iter()
        .map(|(n, d, h, s)| CommandInfo {
            name: n.to_string(),
            kind: "command",
            description: d.to_string(),
            argument_hint: h.map(str::to_string),
            subagent: false,
            needs_session: *s,
            server: None,
            prompt_name: None,
            arguments: Vec::new(),
        })
        .collect();
    for k in m.registry().skills.list().await? {
        if !k.invocation.user_invocable || BUILTINS.iter().any(|(n, ..)| *n == k.name) {
            continue;
        }
        out.push(CommandInfo {
            subagent: k.invocation.execution_mode == SkillExecutionMode::Subagent,
            argument_hint: k.invocation.argument_hint.clone(),
            description: k.description.clone(),
            name: k.name,
            kind: "skill",
            needs_session: false,
            server: None,
            prompt_name: None,
            arguments: Vec::new(),
        });
    }

    // Include prompts from enabled MCP servers that are connected. Listing never waits on a
    // server: one not connected yet starts connecting and shows up in a later listing.
    if let Ok(servers) = m.registry().config.list_mcp_servers().await {
        for rec in servers.into_iter().filter(|s| s.is_enabled) {
            let Some(ex) = m.registry().pool.cached(&rec) else {
                m.registry().pool.warm(&rec);
                continue;
            };
            let client = ex.client();
            if !client.server_info().supports_prompts() {
                continue;
            }
            let Ok(prompts) = client.cached_prompts().await else {
                continue;
            };
            for p in prompts {
                let args: Vec<CommandArgument> = p
                    .arguments
                    .iter()
                    .map(|a| CommandArgument {
                        name: a.name.clone(),
                        description: a.description.clone(),
                        required: a.required,
                    })
                    .collect();
                let hint = if args.is_empty() {
                    None
                } else {
                    Some(
                        args.iter()
                            .map(|a| {
                                if a.required {
                                    format!("{}*", a.name)
                                } else {
                                    a.name.clone()
                                }
                            })
                            .collect::<Vec<_>>()
                            .join(", "),
                    )
                };
                out.push(CommandInfo {
                    name: format!("mcp:{}:{}", rec.name, p.name),
                    kind: "mcp_prompt",
                    description: p
                        .description
                        .clone()
                        .or_else(|| p.title.clone())
                        .unwrap_or_default(),
                    argument_hint: hint,
                    subagent: false,
                    needs_session: false,
                    server: Some(rec.name.clone()),
                    prompt_name: Some(p.name),
                    arguments: args,
                });
            }
        }
    }

    Ok(out)
}

#[derive(Debug, Clone, Deserialize)]
pub struct RunCommand {
    #[serde(default)]
    pub session_id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub arguments: Option<String>,
    /// Structured key/value arguments for `mcp:<server>:<prompt>` commands.
    #[serde(default)]
    pub prompt_arguments: Option<BTreeMap<String, String>>,
    /// `"expand"` (default: return text to insert in composer) or `"send"` (submit turn directly).
    #[serde(default)]
    pub mode: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct CommandEffect {
    /// Open this session.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub navigate_session: Option<String>,
    /// Download this URL.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub download: Option<String>,
    /// Text expanded from an MCP prompt to place in the composer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub insert_text: Option<String>,
    /// Open the export dialog (`/export` without a format).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub export_dialog: bool,
}

/// `/export [md|json] [--thinking] [--tools]` → the export query string, or `None` (no
/// arguments) for the dialog.
fn export_args(args: &str) -> Result<Option<String>, ApiError> {
    if args.trim().is_empty() {
        return Ok(None);
    }
    let (mut format, mut thinking, mut tools) = ("md", false, false);
    for arg in args.split_whitespace() {
        match arg.trim_start_matches('-').to_ascii_lowercase().as_str() {
            "md" | "markdown" => format = "md",
            "json" => format = "json",
            "thinking" | "include-thinking" | "include_thinking" => thinking = true,
            "tools" | "include-tools" | "include_tools" => tools = true,
            _ => {
                return Err(ApiError::BadRequest(format!(
                    "/export takes md or json, plus --thinking and --tools (got `{arg}`)"
                )));
            }
        }
    }
    let mut q = format!("format={format}");
    if format == "md" {
        if thinking {
            q.push_str("&include_thinking=true");
        }
        if tools {
            q.push_str("&include_tools=true");
        }
    }
    Ok(Some(q))
}

#[derive(Debug, Clone, Serialize)]
pub struct CommandResult {
    pub message: String,
    pub effect: CommandEffect,
}

/// Parses `key=value` pairs from a free-text argument string if structured `prompt_arguments`
/// were not provided.
fn parse_kv_args(raw: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for token in raw.split_whitespace() {
        if let Some((k, v)) = token.split_once('=') {
            let k = k.trim();
            let v = v.trim().trim_matches('"');
            if !k.is_empty() {
                map.insert(k.to_string(), v.to_string());
            }
        }
    }
    map
}

pub async fn run(m: &SessionManager, req: RunCommand) -> Result<CommandResult, ApiError> {
    let args = req.arguments.as_deref().map(str::trim).unwrap_or("");
    let session = || {
        req.session_id.clone().ok_or_else(|| {
            ApiError::BadRequest(format!("/{} needs an open conversation", req.name))
        })
    };
    let done = |message: &str| CommandResult {
        message: message.to_string(),
        effect: CommandEffect::default(),
    };

    if let Some(rest) = req.name.strip_prefix("mcp:") {
        let Some((server_name, prompt_name)) = rest.split_once(':') else {
            return Err(ApiError::BadRequest(format!(
                "invalid MCP prompt command `/{}` (expected `/mcp:<server>:<prompt>`)",
                req.name
            )));
        };
        let servers = m.registry().config.list_mcp_servers().await?;
        let rec = servers
            .into_iter()
            .find(|s| s.name == server_name && s.is_enabled)
            .ok_or_else(|| ApiError::NotFound(format!("enabled MCP server `{server_name}`")))?;
        let ex = m
            .registry()
            .pool
            .executor(&rec)
            .await
            .map_err(|e| ApiError::BadRequest(format!("MCP `{server_name}`: {e}")))?;
        let prompt_args = match req.prompt_arguments {
            Some(map) => {
                let filtered: BTreeMap<String, String> = map
                    .into_iter()
                    .filter(|(_, v)| !v.trim().is_empty())
                    .collect();
                if filtered.is_empty() {
                    None
                } else {
                    Some(filtered)
                }
            }
            None if !args.is_empty() => {
                let parsed = parse_kv_args(args);
                if parsed.is_empty() {
                    None
                } else {
                    Some(parsed)
                }
            }
            None => None,
        };
        let got = ex
            .client()
            .get_prompt(prompt_name, prompt_args, &CancellationToken::new())
            .await
            .map_err(|e| ApiError::BadRequest(format!("MCP prompt `{prompt_name}`: {e}")))?;
        let expanded = got.to_text();
        if req.mode.as_deref() == Some("send") {
            let sid = session()?;
            m.input(
                &sid,
                InputRequest::Steer {
                    text: expanded,
                    attachment_ids: Vec::new(),
                    invoked_skills: Vec::new(),
                    mentioned_files: Vec::new(),
                },
            )
            .await?;
            return Ok(done("Prompt sent"));
        }
        return Ok(CommandResult {
            message: "Prompt expanded".into(),
            effect: CommandEffect {
                insert_text: Some(expanded),
                ..Default::default()
            },
        });
    }

    Ok(match req.name.as_str() {
        "compact" => {
            m.input(&session()?, InputRequest::Compact).await?;
            done("Compaction requested")
        }
        "approval" => {
            let policy = match args {
                "auto" | "auto_all" | "all" => ApprovalPolicyKind::AutoAll,
                "readonly" | "auto_readonly" | "read-only" => ApprovalPolicyKind::AutoReadonly,
                "ask" | "always_ask" => ApprovalPolicyKind::AlwaysAsk,
                other => {
                    return Err(ApiError::BadRequest(format!(
                        "/approval takes auto, readonly or ask (got `{other}`)"
                    )));
                }
            };
            m.patch(
                &session()?,
                PatchSessionRequest {
                    title: None,
                    approval_policy: Some(policy),
                    reasoning_effort: None,
                    model: None,
                    enabled_server_tools: None,
                    ..Default::default()
                },
            )
            .await?;
            done(match policy {
                ApprovalPolicyKind::AutoAll => "Approval: run every tool automatically",
                ApprovalPolicyKind::AutoReadonly => "Approval: read-only tools run automatically",
                ApprovalPolicyKind::AlwaysAsk => "Approval: ask every time",
            })
        }
        "stop" => {
            let stopped = m.cancel(&session()?).await?;
            done(if stopped {
                "Stopped"
            } else {
                "Nothing was running"
            })
        }
        "export" => {
            let id = session()?;
            m.detail(&id).await?;
            match export_args(args)? {
                None => CommandResult {
                    message: "Choose an export format".into(),
                    effect: CommandEffect {
                        export_dialog: true,
                        ..Default::default()
                    },
                },
                Some(query) => CommandResult {
                    message: "Export ready".into(),
                    effect: CommandEffect {
                        download: Some(format!("/api/sessions/{id}/export?{query}")),
                        ..Default::default()
                    },
                },
            }
        }
        "new" => {
            let mut create = CreateSessionRequest::default();
            if !args.is_empty() {
                let preset = m
                    .registry()
                    .config
                    .list_presets()
                    .await?
                    .into_iter()
                    .find(|p| p.name.eq_ignore_ascii_case(args) || p.id == args)
                    .ok_or_else(|| ApiError::BadRequest(format!("unknown preset `{args}`")))?;
                create.preset_id = Some(preset.id);
            } else if let Some(id) = &req.session_id {
                // Same model and tools as the current conversation.
                let d = m.detail(id).await?;
                create.ephemeral = d.ephemeral;
                create.provider_id = d.settings.provider_id.clone();
                create.model = Some(d.settings.model.clone());
                create.mcp_server_ids = Some(
                    d.settings
                        .mcp_servers
                        .iter()
                        .map(|b| b.id.clone())
                        .collect(),
                );
                create.builtin_groups = Some(d.meta.lineage.builtin_groups.clone());
                create.workspace_root = d.meta.lineage.workspace_root.clone();
                create.workspace_ssh_host_id = d.meta.lineage.workspace_ssh_host_id.clone();
                create.remote_node_id = d.meta.lineage.remote_node_id.clone();
                create.project_id = d.meta.lineage.project_id.clone();
                create.approval_policy = Some(d.meta.approval_policy);
                // On an external agent: the same agent, mode and config options.
                crate::external_agent::defaults::inherit(
                    m.registry(),
                    &mut create,
                    m.acp_binding(id).await,
                )
                .await;
            } else {
                create.provider_id = Some("mock".into());
            }
            let id = m.create(create).await?;
            CommandResult {
                message: "New chat started".into(),
                effect: CommandEffect {
                    navigate_session: Some(id),
                    ..Default::default()
                },
            }
        }
        other => return Err(ApiError::NotFound(format!("command /{other}"))),
    })
}
