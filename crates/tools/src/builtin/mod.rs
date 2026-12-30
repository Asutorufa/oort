//! Group registry, shared context and approval previews.

pub mod bg_tasks;
pub mod core_ux;
pub mod html;
pub mod images;
pub mod memory;
pub mod propose_plan;
mod run_command;
pub mod save_skill;
pub mod search;
pub mod self_config;
pub mod utilities;
pub mod web_search;
pub mod workspace;

use std::path::PathBuf;
use std::sync::Arc;

use oort_agent::{ConfigStore, LocalToolExecutor, MemoryStore, PlanStep, SkillStore, ToolError};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Most output a tool holds in memory: what the engine's output cache keeps by default.
/// Shortening results for the model is the engine's job ([`oort_agent::output`]).
pub const MAX_RAW_OUTPUT_BYTES: usize = oort_workspace_fs::MAX_OUTPUT_BYTES;

/// Tool groups a session can enable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Group {
    SelfConfig,
    CoreUx,
    Memory,
    Utilities,
    /// `spawn_subagent` (provided by the application, which owns sessions and models).
    Subagent,
    /// Local files and commands under `workspace_root` (off unless a root is given).
    Workspace,
    /// Cross-session inspection and orchestration tools (`list_sessions`, `create_session`,
    /// `send_message`, `stop_session`, `wait_session`; provided by `oort-server`, opt-in, #230).
    SessionControl,
}

impl Group {
    pub const ALL: [Group; 7] = [
        Group::SelfConfig,
        Group::CoreUx,
        Group::Memory,
        Group::Utilities,
        Group::Subagent,
        Group::Workspace,
        Group::SessionControl,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Group::SelfConfig => "self_config",
            Group::CoreUx => "core_ux",
            Group::Memory => "memory",
            Group::Utilities => "utilities",
            Group::Subagent => "subagent",
            Group::Workspace => "workspace",
            Group::SessionControl => "session_control",
        }
    }

    pub fn parse(s: &str) -> Option<Group> {
        Group::ALL.into_iter().find(|g| g.as_str() == s)
    }
}

/// Tools that need a human decision even when the approval policy approves everything
/// (`save_sticker*` are the application's sticker tools, #45, `save_plugin` its plugin
/// tool, #43, and `save_bot` its Named Bot tool, #256).
pub const ALWAYS_ASK: [&str; 7] = [
    "configure_mcp_server",
    "run_command",
    "save_bot",
    "save_plugin",
    "save_skill",
    "save_sticker",
    "save_sticker_pack",
];

/// The tool whose result is the user's answer.
pub const ASK_USER: &str = "ask_user";

/// The tool whose result is the user's review of a plan (#201).
pub const PROPOSE_PLAN: &str = "propose_plan";

/// Receives plan updates (the application turns them into `AgentEvent::PlanUpdated`).
pub trait PlanSink: Send + Sync {
    fn publish(&self, steps: Vec<PlanStep>);
}

/// What the builtin tools may touch. Unused handles may be `None` when their group is off.
#[derive(Clone, Default)]
pub struct BuiltinContext {
    pub config: Option<Arc<dyn ConfigStore>>,
    pub skills: Option<Arc<dyn SkillStore>>,
    pub memories: Option<Arc<dyn MemoryStore>>,
    /// Offer `memory_search` only (private chats, #278).
    pub memory_read_only: bool,
    pub plan: Option<Arc<dyn PlanSink>>,
    /// Canonical workspace root (required by the `workspace` group when `workspace` is None).
    pub workspace_root: Option<PathBuf>,
    /// Named multi-root workspace dispatcher (takes precedence over `workspace_root`).
    pub workspace: Option<Arc<crate::WorkspaceSet>>,
    pub web: utilities::WebFetchOptions,
    /// `web_search` (#262) in the `utilities` group; absent: not offered.
    pub web_search: Option<Arc<dyn web_search::WebSearchSource>>,
    pub commands: workspace::CommandOptions,
    /// Per-session background shell task manager.
    pub bg_tasks: Arc<bg_tasks::BackgroundTaskManager>,
    /// OS-level sandbox for `run_command` and background tasks (disabled by default).
    pub sandbox: oort_sandbox::SandboxHandle,
    /// Session owning this tool context (used to associate Command PTYs with the chat session).
    pub session_id: Option<String>,
    /// Named Bot ID for this session, if created from a bot preset (used by `view_image` `bot_id: "self"`).
    pub bot_id: Option<String>,
    /// Resolves local `/api/...` image paths (such as built-in sticker avatars) for `view_image`.
    pub local_images: Option<Arc<dyn images::LocalImageReader>>,
    /// Managed Command PTY backend (`TerminalManager` in `oort-server`) for live `run_command` streaming (#127).
    pub command_terminal: Option<Arc<dyn crate::CommandTerminalBackend>>,
    /// Per-session tracker for lazy nested-directory `AGENTS.md` / `CLAUDE.md` injection (#207).
    pub instructions: Option<Arc<crate::NestedInstructionTracker>>,
}

impl BuiltinContext {
    /// Returns the active [`crate::WorkspaceSet`], falling back to wrapping `workspace_root`.
    pub fn workspace_set(&self) -> Result<Arc<crate::WorkspaceSet>, ToolError> {
        if let Some(ws) = &self.workspace
            && !ws.is_empty()
        {
            return Ok(Arc::clone(ws));
        }
        if let Some(root) = &self.workspace_root {
            return Ok(Arc::new(crate::WorkspaceSet::single_local(root.clone())));
        }
        Err(missing("the workspace"))
    }
}

fn missing(what: &str) -> ToolError {
    ToolError::Failed(format!("{what} is not available in this session"))
}

/// The local tools of the enabled groups (`subagent` is the application's).
pub fn executor(groups: &[Group], ctx: &BuiltinContext) -> Result<LocalToolExecutor, String> {
    let mut ex = LocalToolExecutor::new();
    for g in groups {
        ex = match g {
            Group::SelfConfig => self_config::add(ex, ctx),
            Group::CoreUx => core_ux::add(ex, ctx),
            Group::Memory => memory::add(ex, ctx),
            Group::Utilities => utilities::add(ex, ctx),
            Group::Workspace => {
                if ctx.workspace.is_none() && ctx.workspace_root.is_none() {
                    return Err("the workspace group needs a workspace_root".into());
                }
                let ex = workspace::add(ex, ctx);
                let ex = search::add(ex, ctx);
                bg_tasks::add(ex, ctx)
            }
            Group::Subagent | Group::SessionControl => ex,
        };
    }
    Ok(ex)
}

/// What an approval card shows for a pending call (diff, command, settings), or `None`.
pub async fn preview(tool: &str, args: &Value, ctx: &BuiltinContext) -> Option<Value> {
    match tool {
        "write_file" => workspace::write_preview(args, ctx).await,
        "edit_file" => workspace::edit_preview(args, ctx).await,
        "run_command" => run_command::command_preview(args, ctx),
        save_skill::SAVE_SKILL => save_skill::skill_preview(args, ctx).await,
        "configure_mcp_server" => Some(self_config::mcp_preview(args)),
        _ => None,
    }
}

pub(crate) fn str_arg<'a>(args: &'a Value, key: &str) -> Result<&'a str, ToolError> {
    args.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| ToolError::InvalidArguments(format!("missing string argument `{key}`")))
}

pub(crate) fn opt_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
}

pub(crate) fn str_list(args: &Value, key: &str) -> Vec<String> {
    args.get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default()
}

/// Declares a tool's definition from JSON in one place.
macro_rules! tool_def {
    ($ty:ident, $name:expr, $read_only:expr, $desc:expr, $schema:tt) => {
        impl oort_agent::Tool for $ty {
            fn definition(&self) -> oort_llm::ToolDefinition {
                oort_llm::ToolDefinition::new($name, $desc, serde_json::json!($schema))
            }
            fn is_read_only(&self) -> bool {
                $read_only
            }
        }
    };
}
pub(crate) use tool_def;
