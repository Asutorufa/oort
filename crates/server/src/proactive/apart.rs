//! Sessions in which a bot is alone with itself: archived from the start, unattended, with
//! read-only tools and the one its task needs.

use std::sync::Arc;

use chrono::Utc;
use oort_agent::SessionMode;
use oort_llm::{Message, Role};
use oort_proactive::prompt::Who;
use oort_storage::automation::AutomationStart;
use oort_tools::Group;

use super::gate::Bot;
use super::tools::Offer;
use crate::api::{ApiError, CreateSessionRequest, PatchSessionRequest};
use crate::automation::guard::{Limits, ToolPolicy};
use crate::automation::{RunRequest, RunResult};
use crate::manager::SessionManager;

/// Sessions kept per bot; older ones are deleted.
const KEPT_SESSIONS: usize = 30;

/// Groups with something to look up. The others change things or wait for a person.
const GROUPS: [Group; 2] = [Group::Memory, Group::Utilities];

pub(super) struct Apart<'a> {
    pub bot: &'a Bot,
    /// The run's id and kind.
    pub run: &'a str,
    pub kind: &'a str,
    /// Its own tool.
    pub offer: Offer,
    pub max_turns: u32,
    /// What the bot spent today.
    pub spent_usd: f64,
}

impl Apart<'_> {
    /// Makes the session and ties it to the run.
    pub async fn open(&self, m: &SessionManager) -> Result<String, ApiError> {
        let preset = m.registry().config.get_preset(&self.bot.id).await?;
        let name = format!("{} · {}", self.bot.name, self.kind.replace('_', "-"));
        let base = CreateSessionRequest {
            title: Some(name),
            preset_id: Some(self.bot.id.clone()),
            builtin_tools: Some(false),
            widgets: Some(false),
            visuals: Some(oort_agent::Visuals::Off),
            session_mode: Some(SessionMode::Act),
            approval_policy: Some(oort_agent::ApprovalPolicyKind::AutoReadonly),
            outreach: self.offer,
            ..Default::default()
        };
        let req = match self.offer {
            // It has everything it needs in its prompt.
            Offer::Dream => CreateSessionRequest {
                system_prompt: Some(oort_proactive::dream::SYSTEM.into()),
                builtin_groups: Some(vec![]),
                mcp_server_ids: Some(vec![]),
                skill_ids: Some(vec![]),
                sticker_packs: Some(vec![]),
                enabled_server_tools: Some(Default::default()),
                ..base
            },
            _ => {
                let groups = GROUPS.map(|g| g.as_str().to_string());
                let groups = groups.into_iter();
                let reg = m.registry();
                CreateSessionRequest {
                    // One that is down is no reason to say nothing.
                    mcp_server_ids: Some(reg.reachable_servers(&preset.mcp_server_ids).await),
                    // These run at the provider, where the tool policy does not reach.
                    enabled_server_tools: Some(Default::default()),
                    builtin_groups: Some(
                        groups
                            .filter(|g| preset.builtin_groups.contains(g))
                            .collect(),
                    ),
                    ..base
                }
            }
        };
        let id = m.create(req).await?;
        if let Err(e) = self.adopt(m, &id).await {
            // Nothing would ever find it again.
            if let Err(e) = m.delete(&id).await {
                tracing::warn!(session = %id, error = %e, "unused outreach session not deleted");
            }
            return Err(e);
        }
        Ok(id)
    }

    async fn adopt(&self, m: &SessionManager, id: &str) -> Result<(), ApiError> {
        let archive = PatchSessionRequest {
            archived: Some(true),
            ..Default::default()
        };
        m.patch(id, archive).await?;
        let store = &m.registry().outreach;
        store.set_outreach_session(self.run, id).await?;
        Ok(())
    }

    pub async fn ask(
        &self,
        m: &SessionManager,
        session: &str,
        prompt: String,
    ) -> Result<RunResult, ApiError> {
        let bot = self.bot;
        let ran = m
            .run_unattended(RunRequest {
                start: AutomationStart {
                    session_id: session.into(),
                    source: "schedule",
                    source_id: bot.id.clone(),
                    source_name: bot.name.clone(),
                    label: Utc::now()
                        .with_timezone(&bot.tz)
                        .format("%H:%M %Z")
                        .to_string(),
                    run_id: self.run.into(),
                    entity_key: None,
                    tool_policy: "none".into(),
                    max_turns: self.max_turns.into(),
                },
                limits: Limits {
                    policy: ToolPolicy::None,
                    max_turns: self.max_turns,
                    max_budget_usd: (bot.settings.daily_budget_usd).map(|b| b - self.spent_usd),
                },
                prompt,
                model: None,
                // It quotes conversations, and notes written while reading things from outside.
                trusted: false,
            })
            .await;
        // Its dot in the sidebar would be about something the user has seen in the chat, or that
        // did not happen.
        let read = m.registry().automation.mark_session_read(session).await;
        let ran = ran?;
        read?;
        Ok(ran)
    }
}

/// What was said in a message, without what Oort added around it.
pub(super) fn said(msg: &Message) -> Option<(Who, String)> {
    let who = match msg.role {
        Role::User => Who::User,
        Role::Assistant => Who::Bot,
        _ => return None,
    };
    let text = crate::title::without_host_blocks(&msg.text());
    (!text.is_empty()).then_some((who, text))
}

/// Deletes the sessions of old runs.
pub(super) async fn prune(m: &Arc<SessionManager>, bot: &str) {
    let runs = match m.registry().outreach.list_outreach(bot, i64::MAX).await {
        Ok(r) => r,
        Err(e) => return tracing::warn!(error = %e, "old outreach not read"),
    };
    let sessions = runs.into_iter().filter_map(|r| r.session_id);
    for id in sessions.skip(KEPT_SESSIONS) {
        if let Err(e) = m.delete(&id).await {
            tracing::warn!(session = %id, error = %e, "old outreach session not deleted");
        }
    }
}
