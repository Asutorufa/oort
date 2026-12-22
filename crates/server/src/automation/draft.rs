//! `POST /api/sessions/{id}/draft-schedule` (#258): a conversation turned into the draft of a
//! routine. One small model call reads the conversation's requests and its last answer and
//! proposes `{name, prompt, cron_expr, notify_policy, session_mode}`; the person reviews it in
//! the schedule dialog and saves it as an ordinary schedule. Nothing is stored here.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Json, Path, State};
use oort_agent::ModelClient;
use oort_llm::{ChatRequest, Message, Role, ThinkingConfig, collect_stream};
use serde::Serialize;
use serde_json::Value;

use super::cron::Cron;
use super::schedules::NOTIFY_POLICIES;
use crate::api::{ApiError, SessionBot};
use crate::manager::SessionManager;

/// Every day at 09:00: what a draft falls back to without a usable schedule.
pub const DEFAULT_CRON: &str = "0 9 * * *";
const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_OUTPUT_TOKENS: u32 = 600;
const USER_TURNS: usize = 6;
const USER_CHARS: usize = 600;
const ANSWER_CHARS: usize = 1500;

const SYSTEM_PROMPT: &str = "You turn a chat into a recurring routine that an assistant will \
run unattended. Reply with one JSON object and nothing else: {\"name\": short title (max 6 \
words, the conversation's language), \"prompt\": the self-contained instruction to run each \
time (the conversation's language; no references to 'this chat'), \"cron_expr\": a 5-field \
cron expression (minute hour day month weekday) for how often it should run (a sensible daily \
time when the chat says nothing), \"notify_policy\": \"only_on_change\" when the routine \
watches something for changes, else \"always\", \"session_mode\": \"reuse_session\" when each \
run should build on the previous ones (watching, comparing), else \"new_session\"}.";

#[derive(Debug, Serialize, PartialEq)]
pub struct ScheduleDraft {
    pub name: String,
    pub prompt: String,
    pub cron_expr: String,
    pub notify_policy: String,
    pub session_mode: String,
    /// The bot the chat talks to, so the routine runs as the same one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preset_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    /// Only without a project (a project brings its own folders).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace_root: Option<String>,
}

pub(super) async fn draft_schedule(
    State(m): State<Arc<SessionManager>>,
    Path(id): Path<String>,
) -> Result<Json<ScheduleDraft>, ApiError> {
    crate::manager::private::reject_private(&id, "drafting a routine")?;
    let stored = m.store().load_state(&id).await?;
    let (asks, answer) = excerpt(stored.state.messages());
    let Some(last_ask) = asks.last().cloned() else {
        return Err(ApiError::BadRequest(
            "the conversation has nothing to turn into a routine yet".into(),
        ));
    };
    let cfg = crate::manager::session_settings(&stored.meta)?;
    let proposed = match m.registry().title_model(&cfg, &id).await {
        Ok(Some(model)) => ask_model(model.as_ref(), &cfg.model, &asks, &answer).await,
        // The offline mock (or a provider gone meanwhile): the person writes the rest.
        _ => None,
    };
    let meta = &stored.meta;
    let mut draft = settle(proposed.as_ref(), &meta.title, &last_ask);
    draft.preset_id = SessionBot::id_of(meta).map(str::to_string);
    if draft.preset_id.is_none() {
        draft.provider_id = cfg.provider_id.clone();
        draft.model = Some(cfg.model.clone()).filter(|m| !m.is_empty());
    }
    draft.project_id = meta.lineage.project_id.clone();
    if draft.project_id.is_none() {
        draft.workspace_root = meta.lineage.workspace_root.clone();
    }
    Ok(Json(draft))
}

/// The person's latest requests (oldest first) and the last answer, clipped.
fn excerpt(messages: &[Message]) -> (Vec<String>, String) {
    let mut asks: Vec<String> = messages
        .iter()
        .filter(|m| m.role == Role::User)
        .map(|m| clip(m.text().trim(), USER_CHARS))
        .filter(|t| !t.is_empty())
        .collect();
    asks = asks.split_off(asks.len().saturating_sub(USER_TURNS));
    let answer = messages
        .iter()
        .rev()
        .filter(|m| m.role == Role::Assistant)
        .map(Message::text)
        .find(|t| !t.trim().is_empty())
        .map(|t| clip(t.trim(), ANSWER_CHARS))
        .unwrap_or_default();
    (asks, answer)
}

fn clip(text: &str, chars: usize) -> String {
    match text.char_indices().nth(chars) {
        Some((i, _)) => format!("{}…", &text[..i]),
        None => text.to_string(),
    }
}

async fn ask_model(
    model: &dyn ModelClient,
    model_id: &str,
    asks: &[String],
    answer: &str,
) -> Option<Value> {
    let mut input = String::new();
    for a in asks {
        input.push_str(&format!("<user_message>\n{a}\n</user_message>\n"));
    }
    if !answer.is_empty() {
        input.push_str(&format!("<assistant_reply>\n{answer}\n</assistant_reply>"));
    }
    let mut request = ChatRequest::new(vec![Message::user(input)])
        .with_model(model_id)
        .with_system(SYSTEM_PROMPT)
        .with_max_tokens(MAX_OUTPUT_TOKENS);
    request.thinking = Some(ThinkingConfig::disabled());
    let call = async { collect_stream(model.stream(request).await?).await };
    match tokio::time::timeout(TIMEOUT, call).await {
        Ok(Ok(r)) => json_object(&r.content),
        Ok(Err(e)) => {
            tracing::warn!(error = %e, "schedule draft request failed");
            None
        }
        Err(_) => {
            tracing::warn!("schedule draft request timed out");
            None
        }
    }
}

/// The first `{…}` object in a reply (models wrap JSON in prose or code fences).
fn json_object(text: &str) -> Option<Value> {
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    serde_json::from_str::<Value>(text.get(start..=end)?)
        .ok()
        .filter(Value::is_object)
}

/// A complete draft from whatever the model proposed: unusable fields fall back.
pub fn settle(proposed: Option<&Value>, title: &str, last_ask: &str) -> ScheduleDraft {
    let field = |k: &str| {
        proposed
            .and_then(|v| v.get(k))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    let name = field("name")
        .map(|n| clip(n, 80))
        .or_else(|| {
            Some(title.trim())
                .filter(|t| !t.is_empty())
                .map(|t| clip(t, 80))
        })
        .unwrap_or_else(|| clip(last_ask, 40));
    let cron_expr = field("cron_expr")
        .map(|c| c.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|c| c.parse::<Cron>().is_ok())
        .unwrap_or_else(|| DEFAULT_CRON.into());
    let notify_policy = field("notify_policy")
        .filter(|p| NOTIFY_POLICIES.contains(p))
        .unwrap_or("always")
        .to_string();
    let session_mode = field("session_mode")
        .filter(|m| ["new_session", "reuse_session"].contains(m))
        .unwrap_or(if notify_policy == "only_on_change" {
            "reuse_session"
        } else {
            "new_session"
        })
        .to_string();
    ScheduleDraft {
        name,
        prompt: field("prompt").unwrap_or(last_ask).to_string(),
        cron_expr,
        notify_policy,
        session_mode,
        preset_id: None,
        provider_id: None,
        model: None,
        project_id: None,
        workspace_root: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn drafts_take_what_is_usable_and_fall_back_for_the_rest() {
        let reply = "Here you go:\n```json\n{\"name\": \"HN watch\", \"prompt\": \"Check HN\", \
                     \"cron_expr\": \"0  8 * * 1-5\", \"notify_policy\": \"only_on_change\", \
                     \"session_mode\": \"reuse_session\"}\n```";
        let v = json_object(reply).unwrap();
        let d = settle(Some(&v), "chat", "ask");
        assert_eq!(
            (d.name.as_str(), d.prompt.as_str(), d.cron_expr.as_str()),
            ("HN watch", "Check HN", "0 8 * * 1-5")
        );
        assert_eq!(
            (d.notify_policy.as_str(), d.session_mode.as_str()),
            ("only_on_change", "reuse_session")
        );

        let bad =
            json!({ "cron_expr": "every morning", "notify_policy": "loud", "session_mode": "x" });
        let d = settle(Some(&bad), "Morning news", "summarize the news");
        assert_eq!(d.cron_expr, DEFAULT_CRON);
        assert_eq!(
            (d.name.as_str(), d.prompt.as_str()),
            ("Morning news", "summarize the news")
        );
        assert_eq!(
            (d.notify_policy.as_str(), d.session_mode.as_str()),
            ("always", "new_session")
        );
        // Watching for changes builds on the previous run unless the model said otherwise.
        let d = settle(
            Some(&json!({ "notify_policy": "only_on_change" })),
            "",
            "watch the price",
        );
        assert_eq!(d.session_mode, "reuse_session");
        assert_eq!(d.name, "watch the price");
        assert!(json_object("no json here").is_none());
    }

    #[test]
    fn excerpts_keep_the_latest_asks_and_answer() {
        let mut msgs = vec![];
        for i in 0..8 {
            msgs.push(Message::user(format!("ask {i}")));
            msgs.push(Message::assistant(format!("answer {i}")));
        }
        let (asks, answer) = excerpt(&msgs);
        assert_eq!(asks.len(), USER_TURNS);
        assert_eq!(asks.first().unwrap(), "ask 2");
        assert_eq!(answer, "answer 7");
    }
}
