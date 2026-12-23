//! "Refresh tools & prompt": derives an idle session's frozen prefix again from the latest
//! bot, project, MCP servers, builtin tools, skills and stickers, as creating it would.
//!
//! The history is untouched (it stays append-only); only the prefix changes, so the provider's
//! prompt cache starts over once, at the next request.

use std::collections::BTreeSet;
use std::time::Duration;

use oort_agent::{PrefixUpdate, SessionStatus};
use oort_tools::Group;
use serde::Serialize;
use tokio_util::sync::CancellationToken;

use crate::api::{ApiError, SessionDetail};
use crate::config::PrefixSource;
use crate::registry::Registry;

use super::prefix::PrefixPlan;
use super::{SessionManager, session_settings};

/// What a refresh changed.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct PrefixChanges {
    /// The prompt or the tool catalog changed (and was stored).
    pub changed: bool,
    pub prompt_changed: bool,
    pub added_tools: Vec<String>,
    pub removed_tools: Vec<String>,
    /// Tools whose description or schema changed.
    pub updated_tools: Vec<String>,
    /// The prompt was kept: the session predates stored prefix sources and has no bot to
    /// derive it from.
    pub prompt_kept: bool,
}

/// `POST /api/sessions/:id/refresh-prefix`.
#[derive(Debug, Serialize)]
pub struct RefreshPrefixResponse {
    #[serde(flatten)]
    pub changes: PrefixChanges,
    pub detail: SessionDetail,
}

impl SessionManager {
    pub async fn refresh_prefix(&self, id: &str) -> Result<PrefixChanges, ApiError> {
        let stored = self.store.load_state(id).await?;
        let meta = &stored.meta;
        if meta.provider == super::ACP_PROVIDER || self.acp_binding(id).await.is_acp() {
            return Err(ApiError::Conflict(
                "tools and prompt cannot be refreshed for sessions on an external agent \
                 (ACP or Codex app-server): the agent manages its own"
                    .into(),
            ));
        }
        if meta.lineage.parent_session_id.is_some() {
            return Err(ApiError::Conflict(
                "subagent sessions keep the tools their parent gave them".into(),
            ));
        }
        check_idle(meta.status)?;
        let cfg = session_settings(meta)?;
        if cfg.is_legacy() {
            return Err(ApiError::Conflict(
                "sessions from before the workbench cannot be refreshed".into(),
            ));
        }
        let cfgs = &self.registry.config;
        let provider_id = cfg.provider_id.clone().unwrap_or_default();
        let provider = cfgs.get_provider(&provider_id).await.map_err(|e| match e {
            oort_agent::StoreError::NotFound(_) => {
                ApiError::Conflict("the session's provider no longer exists".into())
            }
            other => other.into(),
        })?;
        Registry::check_provider(&provider, &meta.model)?;

        // The stored choices, else (older sessions) the bot's and what the session uses now.
        let now = PrefixSource::of_session(&cfg, &meta.lineage);
        let source = cfg.prefix_source.clone().unwrap_or_else(|| PrefixSource {
            preset_id: cfg.memory.as_ref().map(|m| m.bot_id.clone()),
            ..Default::default()
        });
        let preset = match &source.preset_id {
            Some(pid) => cfgs.get_preset(pid).await.ok(),
            None => None,
        };
        let source = match (&preset, cfg.prefix_source.is_some()) {
            (Some(_), _) => source,
            // A bot that is gone: what the session uses now stays.
            (None, true) => source.or(now),
            (None, false) => now,
        };
        let prompt_kept = source.system_prompt.is_none() && preset.is_none();
        let mut choices = self
            .choose(&source, preset.as_ref(), meta.session_mode)
            .await?;

        if oort_agent::is_private_session(id) {
            super::private::restrict(&mut choices.groups);
        }
        let project = match &meta.lineage.project_id {
            Some(pid) => self.registry.projects.get_project(pid).await.ok(),
            None => None,
        };
        let roots = self.registry.named_roots_for_lineage(&meta.lineage).await;
        let project_roots = project.is_some() && !roots.is_empty();
        choices.cap.check_workspace(project_roots)?;
        if project_roots && !choices.groups.contains(&Group::Workspace) {
            choices.groups.push(Group::Workspace);
            choices.groups.sort();
        }
        // The session's folders stay as they are: without any, workspace tools are left out.
        if roots.is_empty() {
            choices.groups.retain(|g| *g != Group::Workspace);
        }
        let local_roots = if choices.groups.contains(&Group::Workspace) {
            roots
        } else {
            Vec::new()
        };
        let preset_roots = if local_roots.is_empty() || project_roots {
            &[][..]
        } else {
            &meta.lineage.workspace_roots[..]
        };

        let mut bindings = self.registry.bind_servers(&choices.server_ids).await?;
        self.registry.fold_bindings(&mut bindings).await;
        let native_web_search = meta
            .enabled_server_tools
            .as_ref()
            .unwrap_or(&provider.default_server_tools)
            .web_search_enabled();
        // The config keeps the model the session was made with (`sessions.model` is current).
        let original_model =
            serde_json::from_value::<crate::config::SessionConfig>(meta.config.clone())
                .map(|c| c.model)
                .unwrap_or_else(|_| cfg.model.clone());
        let prefix = self
            .build_prefix(
                &choices,
                PrefixPlan {
                    session_id: id,
                    provider: &provider,
                    model: original_model,
                    bindings,
                    native_web_search,
                    spawn_depth: cfg.spawn_depth,
                    max_context_tokens: cfg.max_context_tokens,
                    max_tokens: cfg.max_tokens,
                    project: project.as_ref(),
                    local_roots,
                    lineage: &meta.lineage,
                    preset_roots,
                    source,
                },
            )
            .await?;

        let old_prompt = stored.state.system_prompt();
        let new_prompt = if prompt_kept {
            old_prompt.to_string()
        } else {
            prefix.system_prompt
        };
        let old_tools = stored.state.tool_snapshot().unwrap_or_default();
        let changes = diff(
            old_prompt,
            &new_prompt,
            old_tools,
            prefix.frozen.definitions(),
        );
        let changes = PrefixChanges {
            prompt_kept,
            ..changes
        };
        if !changes.changed {
            return Ok(changes);
        }

        // An idle loop holds the old prefix in memory: it ends, and the next message starts
        // one from the stored prefix.
        self.stop_idle_loop(id).await?;
        check_idle(self.store.load_state(id).await?.meta.status)?;
        let update = PrefixUpdate {
            system_prompt: new_prompt,
            tools: prefix.frozen.definitions().to_vec(),
            config: serde_json::to_value(&prefix.cfg)
                .map_err(|e| ApiError::Internal(e.to_string()))?,
            builtin_groups: choices
                .groups
                .iter()
                .map(|g| g.as_str().to_string())
                .collect(),
        };
        self.store.update_session_prefix(id, &update).await?;
        self.notify_updated(id).await;
        Ok(changes)
    }

    /// Ends the session's loop, if one waits for input, and waits for it to exit.
    async fn stop_idle_loop(&self, id: &str) -> Result<(), ApiError> {
        let finished = self.active.lock().await.get(id).map(|a| {
            a.cancel.cancel();
            a.finished.clone()
        });
        match finished {
            Some(f) => wait_for_exit(f).await,
            None => Ok(()),
        }
    }
}

/// Waits for a cancelled loop to exit.
pub(super) async fn wait_for_exit(finished: CancellationToken) -> Result<(), ApiError> {
    tokio::time::timeout(Duration::from_secs(5), finished.cancelled())
        .await
        .map_err(|_| ApiError::Conflict("session loop did not stop in time; try again".into()))
}

fn check_idle(status: SessionStatus) -> Result<(), ApiError> {
    match status {
        SessionStatus::Idle => Ok(()),
        SessionStatus::Halted => Err(ApiError::Conflict("session is halted".into())),
        SessionStatus::Running | SessionStatus::NeedsApproval => Err(ApiError::Conflict(
            "the session is working: stop it or wait until the turn ends, then refresh".into(),
        )),
    }
}

/// Compares two prefixes. Tool definitions are compared in canonical form.
fn diff(
    old_prompt: &str,
    new_prompt: &str,
    old: &[oort_llm::ToolDefinition],
    new: &[oort_llm::ToolDefinition],
) -> PrefixChanges {
    let names = |t: &[oort_llm::ToolDefinition]| -> BTreeSet<String> {
        t.iter().map(|d| d.name.clone()).collect()
    };
    let (old_names, new_names) = (names(old), names(new));
    let updated_tools = new
        .iter()
        .filter_map(|n| {
            let o = old.iter().find(|o| o.name == n.name)?;
            (o.canonical() != n.canonical()).then(|| n.name.clone())
        })
        .collect::<Vec<_>>();
    let prompt_changed = old_prompt != new_prompt;
    let added_tools: Vec<String> = new_names.difference(&old_names).cloned().collect();
    let removed_tools: Vec<String> = old_names.difference(&new_names).cloned().collect();
    PrefixChanges {
        changed: prompt_changed
            || !added_tools.is_empty()
            || !removed_tools.is_empty()
            || !updated_tools.is_empty(),
        prompt_changed,
        added_tools,
        removed_tools,
        updated_tools,
        prompt_kept: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oort_llm::ToolDefinition;

    fn tool(name: &str, description: &str) -> ToolDefinition {
        ToolDefinition::new(name, description, serde_json::json!({"type": "object"}))
    }

    #[test]
    fn a_diff_names_what_changed() {
        let old = [tool("a", "x"), tool("b", "x")];
        let same = diff("p", "p", &old, &old);
        assert!(!same.changed);
        let new = [tool("b", "y"), tool("c", "x")];
        let d = diff("p", "q", &old, &new);
        assert!(d.changed && d.prompt_changed);
        assert_eq!(d.added_tools, ["c"]);
        assert_eq!(d.removed_tools, ["a"]);
        assert_eq!(d.updated_tools, ["b"]);
    }
}
