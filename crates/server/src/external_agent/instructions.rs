//! Persistent instructions Oort gives an external agent (#207, #245): the session's sticker
//! section and its Project's instructions.
//!
//! Each reaches the agent through exactly one channel, chosen by protocol and
//! `expose_oort_internal_mcp`:
//!
//! - `codex app-server`: `thread/start` / `thread/resume` `developerInstructions`
//!   (see [`Delivery::Native`]); the internal MCP bridge then leaves both out of its
//!   `initialize.result.instructions`.
//! - ACP with the internal MCP bridge: the bridge's `initialize.result.instructions`
//!   ([`Delivery::Mcp`]). The ACP runtime refuses to connect when the bridge cannot be attached,
//!   so the flag is a guarantee.
//! - ACP without it: prepended to the first prompt of the agent's session
//!   ([`Delivery::FirstMessage`]).

use oort_agent::SessionStore;
use oort_storage::acp::{AcpAgentRecord, ExternalAgentProtocol};

use crate::registry::Registry;

/// The channel an agent's persistent instructions travel through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    /// `developerInstructions` of the `codex app-server` thread.
    Native,
    /// `initialize.result.instructions` of the internal MCP bridge.
    Mcp,
    /// Text blocks prepended to the first prompt of the agent's session.
    FirstMessage,
}

impl Delivery {
    pub fn for_agent(rec: &AcpAgentRecord) -> Self {
        match rec.options.protocol {
            ExternalAgentProtocol::CodexAppServer => Self::Native,
            ExternalAgentProtocol::Acp if rec.options.expose_oort_internal_mcp => Self::Mcp,
            ExternalAgentProtocol::Acp => Self::FirstMessage,
        }
    }

    /// Whether the agent reaches the bridge's `search_stickers` tool. Every Codex agent with
    /// `expose_oort_internal_mcp` gets the bridge; an ACP agent with it refuses to run without.
    pub fn searchable(rec: &AcpAgentRecord) -> bool {
        rec.options.expose_oort_internal_mcp
    }
}

/// The Project instructions bridged to an external agent: the Project's override plus its
/// secondary roots' instruction files. The primary root's files are left out, since the agent
/// reads `AGENTS.md` from its own cwd.
pub async fn project_instructions(registry: &Registry, project_id: Option<&str>) -> Option<String> {
    let project = registry.projects.get_project(project_id?).await.ok()?;
    let override_text = project.instructions.clone();
    let report = tokio::task::spawn_blocking(move || {
        crate::projects_api::discover_for_project(&project, true)
    })
    .await
    .ok()?;
    let section = report.render_prompt_sections(override_text.as_deref());
    (!section.is_empty()).then_some(section)
}

/// The session's persistent instructions, each a separate section: stickers first, then those
/// of the Project the session belongs to. Empty when neither applies.
pub async fn sections(
    store: &dyn SessionStore,
    registry: &Registry,
    session_id: &str,
    searchable: bool,
) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(s) =
        crate::stickers::sticker_prompt_for(store, &registry.stickers, session_id, searchable).await
    {
        out.push(s);
    }
    let project_id = store
        .load_state(session_id)
        .await
        .ok()
        .and_then(|s| s.meta.lineage.project_id);
    if let Some(s) = project_instructions(registry, project_id.as_deref()).await {
        out.push(s);
    }
    out
}

/// [`sections`] joined into one text, or `None` when there are none.
pub fn join(sections: Vec<String>) -> Option<String> {
    (!sections.is_empty()).then(|| sections.join("\n\n"))
}

/// The `developerInstructions` of a `codex app-server` thread ([`Delivery::Native`]), read
/// through the registry's session manager (`None` when it is gone or nothing applies).
pub async fn native(registry: &Registry, session_id: &str, rec: &AcpAgentRecord) -> Option<String> {
    let manager = registry.session_manager()?.upgrade()?;
    let store = manager.store().as_ref();
    join(sections(store, registry, session_id, Delivery::searchable(rec)).await)
}
