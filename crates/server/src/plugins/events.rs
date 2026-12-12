//! `on_turn_complete` and `on_error`: told to plugins from the events of every session hub,
//! whatever runs the session.

use std::sync::{Arc, Weak};

use oort_plugins::HookEvent;
use serde_json::json;
use tokio::sync::broadcast::error::RecvError;

use super::HookContext;
use crate::manager::SessionManager;

impl SessionManager {
    /// Starts passing ended turns on (called once, by the router).
    pub(crate) fn init_plugin_events(self: &Arc<Self>) {
        let mut ended = self.mission().ended();
        let closing = self.closing();
        let me: Weak<Self> = Arc::downgrade(self);
        tokio::spawn(async move {
            loop {
                let (id, error) = tokio::select! {
                    _ = closing.cancelled() => return,
                    r = ended.recv() => match r {
                        Ok(v) => v,
                        Err(RecvError::Lagged(n)) => {
                            tracing::warn!(n, "plugin events missed");
                            continue;
                        }
                        Err(RecvError::Closed) => return,
                    },
                };
                let Some(m) = me.upgrade() else { return };
                let event = match error {
                    Some(_) => HookEvent::OnError,
                    None => HookEvent::OnTurnComplete,
                };
                if m.registry().plugins.wants(event, None) {
                    tokio::spawn(async move { m.tell_plugins(event, &id, error).await });
                }
            }
        });
    }

    async fn tell_plugins(&self, event: HookEvent, id: &str, error: Option<String>) {
        let Ok(stored) = self.store().load_state(id).await else {
            return;
        };
        let reg = self.registry();
        let automation = reg.automation.session_automation(id).await.ok().flatten();
        let ctx = HookContext {
            session_id: Some(id.to_string()),
            workspace: crate::registry::effective_workspace_root(&stored.meta.lineage),
        };
        let extra = json!({
            "title": stored.meta.title,
            "text": super::clip(&last_answer(&stored.state), 16 * 1024),
            "error": error,
            "automation": automation.map(|a| json!({
                "source": a.source,
                "id": a.source_id,
                "name": a.source_name,
                "entity_key": a.entity_key,
            })),
        });
        reg.plugins.notify(event, &ctx, extra).await;
    }
}

/// The text of the latest assistant message.
pub(crate) fn last_answer(state: &oort_agent::AgentState) -> String {
    state
        .messages()
        .iter()
        .rev()
        .filter(|m| m.role == oort_llm::Role::Assistant)
        .map(oort_llm::Message::text)
        .find(|t| !t.trim().is_empty())
        .unwrap_or_default()
}
