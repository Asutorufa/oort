//! What a chat shows between its messages (`session_notices`): stored when it comes up, so it is
//! still there after a reload, and never part of what the model sees.

use oort_agent::{AgentEvent, NoticeLevel, SessionNotice, SessionStore};
use serde_json::json;

/// Stores a notice of `session_id` and returns the event that shows it.
pub async fn record(
    store: &dyn SessionStore,
    session_id: &str,
    notice: SessionNotice,
) -> AgentEvent {
    // Without a record it is still shown until the chat is opened again.
    if let Err(e) = store.add_notice(session_id, &notice).await {
        tracing::warn!(session = %session_id, error = %e, "notice not stored");
    }
    AgentEvent::Notice(notice)
}

/// The event as clients get it: a changed thinking level is recorded and becomes a notice.
pub async fn keep(store: &dyn SessionStore, session_id: &str, event: AgentEvent) -> AgentEvent {
    let AgentEvent::ThinkingAdjusted {
        asked,
        sent,
        after_seq,
    } = event
    else {
        return event;
    };
    let notice = SessionNotice {
        id: crate::new_id(),
        after_seq,
        kind: SessionNotice::THINKING_ADJUSTED.into(),
        level: NoticeLevel::Warning,
        message: format!(
            "The provider refused the thinking level `{asked}`; `{sent}` was used instead"
        ),
        // Clients say it in their own language.
        meta: Some(json!({ "asked": asked, "sent": sent })),
        created_at: crate::now_ms(),
    };
    record(store, session_id, notice).await
}
