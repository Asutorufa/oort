//! `/` commands of a chat, and the list channels register with their platform (`set_commands`).

use std::collections::BTreeMap;
use std::sync::Mutex;

use oort_agent::{ApprovalDecision, ProjectFilter, ProviderKind, SessionListQuery};
use oort_channels::clip;
use oort_channels::rules::ChatPolicy;
use oort_storage::notifications::{ChannelBinding, ChatSettings};
use serde_json::{Value, json};

use super::dispatch::call_summary;
use super::inbound::{Chat, InboundOutcome, decide};
use super::questions::{self, Reply};
use crate::api::{
    ApiError, CreateSessionRequest, InputRequest, PatchSessionRequest, PendingApproval, SessionBot,
};
use crate::manager::SessionManager;

/// Name, arguments, and what it does.
const COMMANDS: [(&str, &str, &str); 18] = [
    ("new", "<prompt>", "Start a session here"),
    (
        "sessions",
        "[number]",
        "List recent sessions, or switch to one",
    ),
    ("bind", "<session id>", "Link this chat to a session"),
    ("unbind", "", "Unlink this chat"),
    ("status", "", "Show the session of this chat"),
    ("usage", "", "Show the session's tokens and cost"),
    ("model", "[name]", "Show or change the model"),
    ("preset", "[name]", "Show or choose the preset for /new"),
    ("project", "[name]", "Show or choose the project for /new"),
    ("compact", "", "Summarize the conversation so far"),
    ("retry", "", "Try again after an error"),
    ("stop", "", "Stop the running turn"),
    ("approve", "[number]", "Approve a waiting tool call"),
    ("deny", "[number] [reason]", "Deny a waiting tool call"),
    ("answer", "<text>", "Answer a question"),
    ("help", "", "List the commands"),
    // Also sent by platforms when a chat is opened.
    ("start", "", ""),
    ("commands", "", ""),
];

/// Sessions `/sessions` lists.
const LISTED: usize = 8;
/// Presets or projects a list shows.
const NAMED: usize = 30;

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

/// The sessions each chat was last shown, so that a number can name one.
#[derive(Default)]
pub struct Listings(Mutex<BTreeMap<(String, String, String), Vec<String>>>);

impl Listings {
    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<(String, String, String), Vec<String>>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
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
        "sessions" => return sessions(chat, rest).await,
        "bind" => return bind(chat, rest).await,
        "preset" => return preset(chat, rest).await,
        "project" => return project(chat, rest).await,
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
        "model" if rest.is_empty() => {
            let meta = m.store().load_state(sid).await?.meta;
            format!("Current model: {} ({})", meta.model, meta.provider)
        }
        "model" => {
            let req = PatchSessionRequest {
                model: Some(rest.to_string()),
                ..Default::default()
            };
            m.patch(sid, req).await?;
            format!("Model set to {rest}.")
        }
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

async fn link(chat: &Chat<'_>, id: &str) -> Result<InboundOutcome, ApiError> {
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

async fn sessions(chat: &Chat<'_>, rest: &str) -> Result<InboundOutcome, ApiError> {
    let m = chat.m;
    let hub = &m.registry().channels;
    let key = (
        chat.ch.id.clone(),
        chat.msg.chat_id.clone(),
        chat.thread().to_string(),
    );
    if !rest.is_empty() {
        let n = rest.parse::<usize>().ok().and_then(|n| n.checked_sub(1));
        let listed = hub.listings.lock().get(&key).cloned().unwrap_or_default();
        return match n {
            Some(n) if n < 1000 => match listed.get(n) {
                Some(id) => link(chat, id).await,
                None => Ok(say(
                    "Send /sessions first, then a number from the list.",
                    None,
                )),
            },
            _ => link(chat, rest).await,
        };
    }
    // A channel made for one project or bot shows only that one's sessions.
    let filled = |s: &Option<String>| s.clone().filter(|s| !s.trim().is_empty());
    let bot = match filled(&chat.policy.default_preset_id) {
        Some(id) => m
            .registry()
            .config
            .get_preset(&id)
            .await
            .ok()
            .filter(|p| p.bot.is_bot)
            .map(|p| p.id),
        None => None,
    };
    let page = m
        .list_page(&SessionListQuery {
            project: filled(&chat.policy.default_project_id).map(ProjectFilter::Project),
            archived: Some(false),
            limit: Some(if bot.is_some() { 100 } else { LISTED }),
            ..Default::default()
        })
        .await?;
    let mut items = page.items;
    items.retain(|s| bot.is_none() || SessionBot::id_of(&s.meta) == bot.as_deref());
    items.truncate(LISTED);
    if items.is_empty() {
        return Ok(say("No sessions yet. /new <prompt> starts one.", None));
    }
    let bound = hub
        .store
        .find_binding(&key.0, &key.1, &key.2)
        .await?
        .map(|b| b.session_id);
    let lines: Vec<String> = items
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let title = match s.meta.title.trim() {
                "" => "Untitled".into(),
                t => clip(t, 60),
            };
            let here = if bound.as_deref() == Some(&s.meta.id) {
                " ← this chat"
            } else {
                ""
            };
            format!("{}. {title} · {:?}{here}", i + 1, s.meta.status)
        })
        .collect();
    let ids = items.into_iter().map(|s| s.meta.id).collect();
    {
        let mut all = hub.listings.lock();
        if all.len() >= 1000 && !all.contains_key(&key) {
            all.pop_first();
        }
        all.insert(key, ids);
    }
    Ok(say(
        format!("{}\nSend /sessions <number> to switch.", lines.join("\n")),
        bound,
    ))
}

// ----- new sessions --------------------------------------------------------------------------

/// The channel's policy with what `/preset` and `/project` chose in this chat.
fn chosen(policy: &ChatPolicy, s: ChatSettings) -> ChatPolicy {
    let mut p = policy.clone();
    if s.preset_id.is_some() {
        // The preset brings its own provider and model.
        p.default_preset_id = s.preset_id;
        p.default_provider_id = None;
        p.default_model = None;
        p.default_agent_id = None;
    }
    if s.project_id.is_some() {
        p.default_project_id = s.project_id;
    }
    p
}

async fn settings(chat: &Chat<'_>) -> Result<ChatSettings, ApiError> {
    let store = &chat.m.registry().channels.store;
    Ok(store
        .chat_settings(&chat.ch.id, &chat.msg.chat_id, chat.thread())
        .await?)
}

async fn save(chat: &Chat<'_>, s: &ChatSettings) -> Result<(), ApiError> {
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

/// The item `word` names: by id, by name, or by the only name it is part of.
fn pick<'a>(all: &'a [(String, String)], word: &str) -> Result<&'a (String, String), String> {
    let low = word.to_lowercase();
    if let Some(x) = all
        .iter()
        .find(|(id, name)| id == word || name.to_lowercase() == low)
    {
        return Ok(x);
    }
    let like: Vec<_> = all
        .iter()
        .filter(|(_, name)| name.to_lowercase().contains(&low))
        .collect();
    match like.as_slice() {
        [one] => Ok(one),
        [] => Err(format!("Nothing is called `{}`.", clip(word, 60))),
        many => {
            let names: Vec<_> = many.iter().map(|(_, n)| n.as_str()).collect();
            Err(format!("Several match: {}", clip(&names.join(", "), 500)))
        }
    }
}

/// The answer to `/preset` or `/project` without a name.
fn listed(what: &str, all: &[(String, String)], now: Option<&str>) -> String {
    let current = now
        .and_then(|id| all.iter().find(|(i, _)| i == id))
        .map_or("the default", |(_, n)| n.as_str());
    let mut names: Vec<_> = all.iter().take(NAMED).map(|(_, n)| n.as_str()).collect();
    if all.len() > NAMED {
        names.push("…");
    }
    format!(
        "New sessions here use {current}.\n{}\nSend /{what} <name>, or /{what} default.",
        names.join(", ")
    )
}

async fn preset(chat: &Chat<'_>, rest: &str) -> Result<InboundOutcome, ApiError> {
    let presets = chat.m.registry().config.list_presets().await?;
    let all: Vec<_> = presets.into_iter().map(|p| (p.id, p.name)).collect();
    let mut s = settings(chat).await?;
    if rest.is_empty() {
        let now = chosen(chat.policy, s).default_preset_id;
        return Ok(say(listed("preset", &all, now.as_deref()), None));
    }
    let done = choose(&all, rest, &mut s.preset_id);
    if done.is_ok() {
        save(chat, &s).await?;
    }
    Ok(say(done.unwrap_or_else(|e| e), None))
}

async fn project(chat: &Chat<'_>, rest: &str) -> Result<InboundOutcome, ApiError> {
    let projects = chat.m.registry().projects.list_projects().await?;
    let all: Vec<_> = projects.into_iter().map(|p| (p.id, p.name)).collect();
    let mut s = settings(chat).await?;
    if rest.is_empty() {
        let now = chosen(chat.policy, s).default_project_id;
        return Ok(say(listed("project", &all, now.as_deref()), None));
    }
    let done = choose(&all, rest, &mut s.project_id);
    if done.is_ok() {
        save(chat, &s).await?;
    }
    Ok(say(done.unwrap_or_else(|e| e), None))
}

fn choose(
    all: &[(String, String)],
    word: &str,
    slot: &mut Option<String>,
) -> Result<String, String> {
    if word.eq_ignore_ascii_case("default") {
        *slot = None;
        return Ok("New sessions here use the default.".into());
    }
    let (id, name) = pick(all, word)?;
    *slot = Some(id.clone());
    Ok(format!(
        "New sessions here use {name}. /new <prompt> starts one."
    ))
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
    fn names_are_found_when_only_one_fits() {
        let all: Vec<_> = [("1", "Writer"), ("2", "Reviewer"), ("3", "Review bot")]
            .map(|(i, n)| (i.to_string(), n.to_string()))
            .into();
        assert_eq!(pick(&all, "writer").unwrap().0, "1");
        assert_eq!(pick(&all, "3").unwrap().1, "Review bot");
        assert_eq!(pick(&all, "bot").unwrap().0, "3");
        assert!(pick(&all, "review").unwrap_err().contains("Several"));
        assert!(pick(&all, "x").unwrap_err().contains("Nothing"));
    }

    #[test]
    fn every_registered_command_is_described() {
        let all = registration();
        let all = all["commands"].as_array().unwrap();
        assert!(all.iter().any(|c| c["name"] == "approve"));
        assert!(all.iter().all(|c| c["description"] != ""));
        assert!(help().contains("/new <prompt>"));
    }
}
