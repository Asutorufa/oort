//! `/` commands of a chat, and the list channels register with their platform (`set_commands`).

use oort_agent::{ApprovalDecision, ProviderKind};
use oort_channels::clip;
use oort_channels::rules::ChatPolicy;
use oort_storage::notifications::{ChannelBinding, ChatSettings};
use serde_json::{Value, json};

use super::dispatch::call_summary;
use super::inbound::{Chat, InboundOutcome, decide};
use super::pickers;
use super::questions::{self, Reply};
use crate::api::{ApiError, CreateSessionRequest, InputRequest, PendingApproval};
use crate::manager::SessionManager;

/// Name, arguments, and what it does.
const COMMANDS: [(&str, &str, &str); 20] = [
    ("new", "<prompt>", "Start a session here"),
    (
        "sessions",
        "[number or name]",
        "List recent sessions, or switch to one",
    ),
    ("bind", "<session id>", "Link this chat to a session"),
    ("unbind", "", "Unlink this chat"),
    ("status", "", "Show the session of this chat"),
    ("usage", "", "Show the session's tokens and cost"),
    (
        "model",
        "[number or name]",
        "List the models, or switch to one",
    ),
    (
        "preset",
        "[number or name]",
        "List presets and bots, or choose one for /new",
    ),
    (
        "project",
        "[number or name]",
        "List projects, or choose one for /new",
    ),
    (
        "agent",
        "[number or name]",
        "List external agents, or choose one for /new",
    ),
    ("compact", "", "Summarize the conversation so far"),
    ("retry", "", "Try again after an error"),
    ("stop", "", "Stop the running turn"),
    ("approve", "[number]", "Approve a waiting tool call"),
    ("deny", "[number] [reason]", "Deny a waiting tool call"),
    ("answer", "<text>", "Answer a question"),
    (
        "proactive",
        "[on|off|cancel <number>]",
        "Whether the bot may write here first",
    ),
    ("help", "", "List the commands"),
    // Also sent by platforms when a chat is opened.
    ("start", "", ""),
    ("commands", "", ""),
];

pub(super) fn help() -> String {
    let all: Vec<String> = COMMANDS
        .iter()
        .filter(|(_, _, what)| !what.is_empty())
        .map(|(name, args, what)| {
            let args = if args.is_empty() {
                String::new()
            } else {
                format!(" {args}")
            };
            format!("/{name}{args} — {what}")
        })
        .collect();
    format!("Commands:\n{}", all.join("\n"))
}

/// The parameters of `set_commands`.
pub(super) fn registration() -> Value {
    let all: Vec<Value> = COMMANDS
        .iter()
        .filter(|(_, _, what)| !what.is_empty())
        .map(|(name, args, what)| json!({ "name": name, "args": args, "description": what }))
        .collect();
    json!({ "commands": all })
}

pub(super) fn say(s: impl Into<String>, session: Option<String>) -> InboundOutcome {
    InboundOutcome {
        accepted: true,
        reason: None,
        session_id: session,
        replies: vec![s.into()],
    }
}

pub(super) async fn run(chat: &mut Chat<'_>, cmd: &str) -> Result<InboundOutcome, ApiError> {
    let (name, rest) = cmd
        .split_once(char::is_whitespace)
        .map(|(n, r)| (n, r.trim()))
        .unwrap_or((cmd, ""));
    // Group chats address a bot: `/status@oort_bot`.
    let name = name.split('@').next().unwrap_or_default();
    match name {
        "new" => return new(chat, rest).await,
        "sessions" => return pickers::sessions(chat, rest).await,
        "bind" => return bind(chat, rest).await,
        "preset" => return pickers::preset(chat, rest).await,
        "project" => return pickers::project(chat, rest).await,
        "agent" => return pickers::agent(chat, rest).await,
        "proactive" => return Ok(say(super::outreach::run(chat, rest).await?, None)),
        "unbind" | "status" | "usage" | "model" | "compact" | "retry" | "stop" | "approve"
        | "deny" | "answer" => {}
        _ => return Ok(say(help(), None)),
    }
    // The rest is about the chat's session.
    let store = &chat.m.registry().channels.store;
    let bound = store
        .find_binding(&chat.ch.id, &chat.msg.chat_id, chat.thread())
        .await?;
    let Some(b) = bound else {
        return Ok(say("This chat is not bound.", None));
    };
    let text = of_session(chat, name, rest, &b).await?;
    Ok(say(text, Some(b.session_id)))
}

async fn of_session(
    chat: &Chat<'_>,
    name: &str,
    rest: &str,
    b: &ChannelBinding,
) -> Result<String, ApiError> {
    let (m, sid) = (chat.m, b.session_id.as_str());
    Ok(match name {
        "unbind" => {
            let store = &m.registry().channels.store;
            store.delete_binding(&chat.ch.id, &b.id).await?;
            "Unbound.".into()
        }
        "status" => {
            let meta = m.store().load_state(sid).await?.meta;
            let title = Some(meta.title).filter(|t| !t.is_empty());
            format!(
                "{} · {} · {:?}",
                title.unwrap_or_else(|| sid.to_string()),
                meta.model,
                meta.status
            )
        }
        "model" => pickers::model(chat, sid, rest).await?,
        "stop" => match m.cancel(sid).await? {
            true => "Stopped.".into(),
            false => "Nothing is running.".into(),
        },
        "compact" => {
            m.input(sid, InputRequest::Compact).await?;
            "Compacting the conversation.".into()
        }
        "retry" => match m.detail(sid).await?.last_error {
            Some(e) => {
                m.retry(sid).await?;
                format!("Trying again after: {}", clip(&e.message, 200))
            }
            None => "Nothing failed.".into(),
        },
        "usage" => usage(m, sid).await?,
        _ if !chat.policy.default_approval.remote() => {
            "Approvals and questions are answered in Oort.".into()
        }
        "answer" => answer(chat, sid, rest).await?,
        _ => approval(chat, sid, name == "approve", rest).await?,
    })
}

async fn usage(m: &SessionManager, sid: &str) -> Result<String, ApiError> {
    let d = m.detail(sid).await?;
    let u = &d.usage.total;
    let mut out = format!(
        "{} calls · {} tokens in ({} cached) · {} out",
        u.calls, u.prompt_tokens, u.cache_read_tokens, u.output_tokens
    );
    if let Some(now) = d.context.tokens {
        out.push_str(&format!(
            "\nContext: {now} of {} tokens",
            d.context.max_tokens
        ));
    }
    let costs = m.registry().analytics.session_costs().await?;
    if let Some(c) = costs.get(sid).filter(|c| **c > 0.0) {
        out.push_str(&format!("\nEstimated cost: ${c:.4}"));
    }
    Ok(out)
}

// ----- waiting calls and questions -----------------------------------------------------------

/// The call `/approve 2` or `/approve <id>` names: by its place in the list, or its id.
fn named<'a>(waiting: &'a [PendingApproval], word: &str) -> Option<&'a PendingApproval> {
    if let Some(p) = waiting.iter().find(|p| p.call.id == word) {
        return Some(p);
    }
    let n: usize = word.trim_start_matches('#').parse().ok()?;
    waiting.get(n.checked_sub(1)?)
}

async fn approval(
    chat: &Chat<'_>,
    sid: &str,
    approve: bool,
    rest: &str,
) -> Result<String, ApiError> {
    let m = chat.m;
    let mut waiting = m.detail(sid).await?.pending_approvals;
    waiting.retain(|p| p.kind == "approval");
    if waiting.is_empty() {
        // `/deny` also declines a question.
        let open = m.registry().channels.questions.of_session(sid);
        if let (false, Some(id)) = (approve, open) {
            questions::answer(m, &id, Reply::Decline, &chat.who()).await?;
            return Ok("Declined.".into());
        }
        return Ok("Nothing waits for approval.".into());
    }
    let (word, after) = rest
        .split_once(char::is_whitespace)
        .map_or((rest, ""), |(w, a)| (w, a.trim()));
    let (call, reason) = match (named(&waiting, word), waiting.as_slice()) {
        (Some(p), _) => (p, after),
        (None, [one]) if rest.is_empty() || !approve => (one, rest),
        (None, all) => {
            let list: Vec<String> = all
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    format!(
                        "{}. {}: {}",
                        i + 1,
                        p.call.name,
                        call_summary(&p.call.arguments)
                    )
                })
                .collect();
            let cmd = if approve { "approve" } else { "deny" };
            return Ok(format!(
                "Which one? Send /{cmd} <number>.\n{}",
                list.join("\n")
            ));
        }
    };
    let who = chat.who();
    let (decision, how) = match (approve, reason) {
        (true, _) => (ApprovalDecision::Approve, format!("Approved by {who}")),
        (false, why) => (
            ApprovalDecision::Deny {
                reason: match why {
                    "" => format!("denied by {who}"),
                    why => format!("denied by {who}: {why}"),
                },
            },
            format!("Denied by {who}"),
        ),
    };
    decide(m, sid, &call.call.id, decision, &how).await?;
    let done = if approve { "Approved" } else { "Denied" };
    Ok(format!("{done}: {}", call.call.name))
}

async fn answer(chat: &Chat<'_>, sid: &str, text: &str) -> Result<String, ApiError> {
    if text.is_empty() {
        return Ok("Usage: /answer <text>".into());
    }
    let (m, who) = (chat.m, chat.who());
    if let Some(id) = m.registry().channels.questions.of_session(sid) {
        return Ok(
            match questions::answer(m, &id, Reply::Text(text), &who).await {
                Ok(_) => "Answered.".into(),
                Err(e) => e.to_string(),
            },
        );
    }
    // `ask_user`, and what external agents ask.
    let waiting = m.detail(sid).await?.pending_approvals;
    match waiting.iter().find(|p| p.kind == "input") {
        Some(p) => {
            let decision = ApprovalDecision::Answer {
                content: text.into(),
            };
            decide(m, sid, &p.call.id, decision, &format!("Answered by {who}")).await?;
            Ok("Answered.".into())
        }
        None => Ok("Nothing waits for an answer.".into()),
    }
}

// ----- which session -------------------------------------------------------------------------

pub(super) async fn link(chat: &Chat<'_>, id: &str) -> Result<InboundOutcome, ApiError> {
    let m = chat.m;
    if oort_agent::is_private_session(id) {
        return Ok(say(format!("No session {id}."), None));
    }
    let Ok(state) = m.store().load_state(id).await else {
        return Ok(say(format!("No session {id}."), None));
    };
    m.registry()
        .channels
        .store
        .bind_chat(&chat.ch.id, &chat.msg.chat_id, chat.thread(), id)
        .await?;
    let title = match state.meta.title.trim() {
        "" => String::new(),
        t => format!(" ({t})"),
    };
    Ok(say(
        format!("Bound to session {id}{title}."),
        Some(id.into()),
    ))
}

async fn bind(chat: &Chat<'_>, rest: &str) -> Result<InboundOutcome, ApiError> {
    if rest.is_empty() {
        return Ok(say("Usage: /bind <session id>", None));
    }
    link(chat, rest).await
}

// ----- new sessions --------------------------------------------------------------------------

/// The channel's policy with what `/preset`, `/agent` and `/project` chose in this chat.
pub(super) fn chosen(policy: &ChatPolicy, s: ChatSettings) -> ChatPolicy {
    let mut p = policy.clone();
    if s.preset_id.is_some() {
        // The preset brings its own provider and model.
        p.default_preset_id = s.preset_id;
        p.default_provider_id = None;
        p.default_model = None;
        p.default_agent_id = None;
    }
    if s.agent_id.is_some() {
        // So does an agent.
        p.default_agent_id = s.agent_id;
        p.default_preset_id = None;
        p.default_provider_id = None;
        p.default_model = None;
    }
    if s.project_id.is_some() {
        p.default_project_id = s.project_id;
    }
    p
}

pub(super) async fn settings(chat: &Chat<'_>) -> Result<ChatSettings, ApiError> {
    let store = &chat.m.registry().channels.store;
    Ok(store
        .chat_settings(&chat.ch.id, &chat.msg.chat_id, chat.thread())
        .await?)
}

pub(super) async fn save(chat: &Chat<'_>, s: &ChatSettings) -> Result<(), ApiError> {
    let store = &chat.m.registry().channels.store;
    store
        .save_chat_settings(&chat.ch.id, &chat.msg.chat_id, chat.thread(), s)
        .await?;
    Ok(())
}

async fn new(chat: &mut Chat<'_>, rest: &str) -> Result<InboundOutcome, ApiError> {
    let m = chat.m;
    let store = &m.registry().channels.store;
    let policy = &chosen(chat.policy, settings(chat).await?);
    let mut prompt = chat.prompt(rest).await;
    let title = rest.chars().take(60).collect::<String>();
    let agent = policy
        .default_agent_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let base = CreateSessionRequest {
        title: Some(title).filter(|t| !t.is_empty()),
        approval_policy: Some(policy.default_approval.policy()),
        project_id: policy.default_project_id.clone(),
        ..Default::default()
    };
    let req = match agent {
        // The agent brings its own model; a preset or provider does not apply.
        Some(acp_agent_id) => CreateSessionRequest {
            acp_agent_id: Some(acp_agent_id),
            ..base
        },
        None => CreateSessionRequest {
            preset_id: policy.default_preset_id.clone(),
            provider_id: resolve_default_provider(m, policy).await?,
            model: policy
                .default_model
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            ..base
        },
    };
    let id = m.create(req).await?;
    let b = store
        .bind_chat(&chat.ch.id, &chat.msg.chat_id, chat.thread(), &id)
        .await?;
    let refused = prompt.refused.take();
    if !(prompt.text.is_empty() && prompt.attachment_ids.is_empty()) {
        chat.steer(&id, prompt).await?;
        if let Some(mid) = &chat.msg.message_id {
            store.touch_binding(&b.id, mid).await?;
        }
    }
    let model_label = m
        .store()
        .load_state(&id)
        .await
        .ok()
        .map(|s| format!(" ({})", s.meta.model))
        .unwrap_or_default();
    let mut out = say(format!("Started session {id}{model_label}."), Some(id));
    out.replies
        .extend(refused.map(|r| format!("Not taken: {r}")));
    Ok(out)
}

async fn resolve_default_provider(
    m: &SessionManager,
    policy: &ChatPolicy,
) -> Result<Option<String>, ApiError> {
    if let Some(id) = policy
        .default_provider_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Ok(Some(id.to_string()));
    }
    if policy.default_preset_id.is_some() {
        return Ok(None);
    }
    if let Some(pid) = policy
        .default_project_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && let Ok(proj) = m.registry().projects.get_project(pid).await
        && (proj.default_preset_id.is_some() || proj.default_provider_id.is_some())
    {
        return Ok(None);
    }
    let enabled: Vec<_> = m
        .registry()
        .config
        .list_providers()
        .await?
        .into_iter()
        .filter(|p| p.is_enabled)
        .collect();
    Ok(enabled
        .iter()
        .find(|p| p.kind != ProviderKind::Mock)
        .or_else(|| enabled.first())
        .map(|p| p.id.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_registered_command_is_described() {
        let all = registration();
        let all = all["commands"].as_array().unwrap();
        assert!(all.iter().any(|c| c["name"] == "approve"));
        assert!(all.iter().all(|c| c["description"] != ""));
        assert!(help().contains("/new <prompt>"));
    }
}
