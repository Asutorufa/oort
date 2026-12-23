//! Commands that list something and take one of it (#292): `/sessions`, `/model`, `/preset`,
//! `/project` and `/agent`. Without an argument each answers with a numbered list that marks
//! what is in use; the argument is a number of that list, an id, a name, or a part of a name
//! that only one has. `page <n>` shows more of a long list.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::Duration;

use oort_agent::{ProjectFilter, SessionListQuery};
use oort_channels::clip;
use oort_channels::rules::ChatPolicy;
use oort_storage::notifications::ChatSettings;
use serde_json::Value;

use super::commands::{chosen, link, save, say, settings};
use super::inbound::{Chat, InboundOutcome};
use crate::api::{ApiError, PatchSessionRequest, SessionBot};
use crate::external_agent::defaults::is_model_option;
use crate::external_agent::{ExternalConfigKind, ExternalConfigOption};
use crate::manager::session_settings;

/// Items on a page.
const PAGE: usize = 20;
/// Sessions on a page: their lines are longer, and the latest matter most.
const SESSIONS_PAGE: usize = 8;
/// Sessions the pages of `/sessions` cover.
const SESSIONS: usize = 200;
/// Longest name shown.
const NAME: usize = 100;
/// How long a provider may take to list its models.
const MODELS_TIMEOUT: Duration = Duration::from_secs(15);

/// Something to choose.
#[derive(Debug, Clone, Default, PartialEq)]
struct Choice {
    id: String,
    name: String,
    /// Another name it answers to; not shown.
    alias: String,
    /// Shown behind the name.
    note: String,
}

impl Choice {
    fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            ..Default::default()
        }
    }

    fn names(&self) -> impl Iterator<Item = String> {
        [&self.name, &self.alias]
            .into_iter()
            .filter(|n| !n.is_empty())
            .map(|n| n.to_lowercase())
    }
}

/// The ids a chat was last shown, in the order of their numbers.
#[derive(Default)]
struct Listed {
    /// What the list was about: another session's models have other numbers.
    scope: String,
    ids: Vec<String>,
}

/// Channel, chat, thread and command.
type Key = (String, String, String, &'static str);

/// The lists each chat was last shown, so that a number names what the reader saw.
#[derive(Default)]
pub struct Listings(Mutex<BTreeMap<Key, Listed>>);

impl Listings {
    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<Key, Listed>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn get(&self, key: &Key, scope: &str) -> Vec<String> {
        match self.lock().get(key) {
            Some(l) if l.scope == scope => l.ids.clone(),
            _ => vec![],
        }
    }

    fn set(&self, key: Key, scope: &str, ids: Vec<String>) {
        let mut all = self.lock();
        if all.len() >= 1000 && !all.contains_key(&key) {
            all.pop_first();
        }
        let scope = scope.to_string();
        all.insert(key, Listed { scope, ids });
    }
}

/// A command's list.
struct Picker<'a> {
    cmd: &'static str,
    scope: &'a str,
    /// The line above the list; may be empty.
    head: String,
    items: Vec<Choice>,
    current: Option<String>,
    /// How the current item is marked.
    mark: &'static str,
    page: usize,
    /// Whether `/<cmd> default` works.
    resets: bool,
}

/// What an argument came to.
#[derive(Debug, PartialEq)]
enum Found {
    One(Choice),
    /// The id behind a number shown earlier that the list no longer has.
    Gone(String),
    /// Nothing is called that.
    Unknown,
    /// The answer: a page, or why nothing was chosen.
    Say(String),
}

/// The number in `3` or `#3`.
fn number(word: &str) -> Option<usize> {
    word.strip_prefix('#').unwrap_or(word).parse().ok()
}

/// The items `word` names: by id, by name, or by a part of the name.
fn matching<'a>(items: &'a [Choice], word: &str) -> Vec<&'a Choice> {
    if let Some(c) = items.iter().find(|c| c.id == word) {
        return vec![c];
    }
    let low = word.to_lowercase();
    let same: Vec<_> = items
        .iter()
        .filter(|c| c.names().any(|n| n == low))
        .collect();
    // A number that is on no list is a mistake, not a part of `gpt-4`.
    if !same.is_empty() || number(word).is_some() {
        return same;
    }
    items
        .iter()
        .filter(|c| c.names().any(|n| n.contains(&low)))
        .collect()
}

impl Picker<'_> {
    fn key(&self, chat: &Chat<'_>) -> Key {
        (
            chat.ch.id.clone(),
            chat.msg.chat_id.clone(),
            chat.thread().to_string(),
            self.cmd,
        )
    }

    /// Answers `/<cmd> <rest>`, or says what `rest` names.
    fn find(&self, chat: &Chat<'_>, rest: &str) -> Found {
        let listings = &chat.m.registry().channels.listings;
        let key = self.key(chat);
        let before = listings.get(&key, self.scope);
        let (found, ids) = self.answer(&before, rest);
        if let Some(ids) = ids {
            listings.set(key, self.scope, ids);
        }
        found
    }

    /// [`Self::find`] with the ids the chat was shown `before`; also the ids it is shown now.
    fn answer(&self, before: &[String], rest: &str) -> (Found, Option<Vec<String>>) {
        if rest.is_empty() {
            let ids: Vec<_> = self.items.iter().map(|c| c.id.clone()).collect();
            return (Found::Say(self.show(&ids, 1)), Some(ids));
        }
        let page = rest
            .split_once(char::is_whitespace)
            .filter(|(w, _)| w.eq_ignore_ascii_case("page"))
            .and_then(|(_, n)| n.trim().parse().ok());
        if let Some(n) = page {
            let ids = self.kept(before);
            return (Found::Say(self.show(&ids, n)), Some(ids));
        }
        if let Some(id) = number(rest)
            .and_then(|n| n.checked_sub(1))
            .and_then(|n| before.get(n))
        {
            let item = self.items.iter().find(|c| c.id == *id);
            let found = item.map_or_else(|| Found::Gone(id.clone()), |c| Found::One(c.clone()));
            return (found, None);
        }
        match matching(&self.items, rest).as_slice() {
            [one] => (Found::One((*one).clone()), None),
            [] if number(rest).is_some() => {
                let c = self.cmd;
                let say = format!("Send /{c} first, then a number from the list.");
                (Found::Say(say), None)
            }
            [] => (Found::Unknown, None),
            many => {
                let ids = self.kept(before);
                let mut lines: Vec<_> = self.lines(&ids);
                lines.retain(|(c, _)| many.contains(c));
                let more = lines.len().saturating_sub(PAGE);
                lines.truncate(PAGE);
                let mut out = vec!["Several match:".to_string()];
                out.extend(lines.into_iter().map(|(_, l)| l));
                if more > 0 {
                    out.push(format!("… and {more} more"));
                }
                out.push(format!("Send /{} <number> or more of the name.", self.cmd));
                (Found::Say(out.join("\n")), Some(ids))
            }
        }
    }

    /// The ids shown before, with their numbers, then the new ones: numbers the reader still
    /// sees keep their meaning.
    fn kept(&self, before: &[String]) -> Vec<String> {
        let mut ids = before.to_vec();
        for c in &self.items {
            if !before.contains(&c.id) {
                ids.push(c.id.clone());
            }
        }
        ids
    }

    /// The items as numbered lines, in the order of `ids`.
    fn lines(&self, ids: &[String]) -> Vec<(&Choice, String)> {
        let by_id: BTreeMap<&str, &Choice> =
            self.items.iter().map(|c| (c.id.as_str(), c)).collect();
        ids.iter()
            .enumerate()
            .filter_map(|(i, id)| {
                let c = *by_id.get(id.as_str())?;
                let mut line = format!("{}. {}", i + 1, clip(&c.name, NAME));
                if !c.note.is_empty() {
                    line.push_str(&format!(" · {}", c.note));
                }
                if self.current.as_deref() == Some(id) {
                    line.push_str(self.mark);
                }
                Some((c, line))
            })
            .collect()
    }

    fn show(&self, ids: &[String], page: usize) -> String {
        let lines = self.lines(ids);
        let pages = lines.len().div_ceil(self.page).max(1);
        let page = page.clamp(1, pages);
        let mut out = vec![self.head.clone()];
        out.retain(|h| !h.is_empty());
        let c = self.cmd;
        if lines.is_empty() {
            out.push("There is nothing to choose from.".into());
            return out.join("\n");
        }
        let total = lines.len();
        out.extend(
            lines
                .into_iter()
                .skip((page - 1) * self.page)
                .take(self.page)
                .map(|(_, l)| l),
        );
        if pages > 1 {
            let next = if page < pages { page + 1 } else { 1 };
            out.push(format!(
                "Page {page} of {pages} ({total} in all). /{c} page {next} shows another."
            ));
        }
        let reset = if self.resets {
            format!(", or /{c} default")
        } else {
            String::new()
        };
        out.push(format!("Send /{c} <number> or <name> to choose{reset}."));
        out.join("\n")
    }
}

fn nothing(word: &str) -> String {
    format!("Nothing is called `{}`.", clip(word, 60))
}

fn filled(s: &Option<String>) -> Option<String> {
    s.as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

// ----- what `/new` uses ----------------------------------------------------------------------

/// The name of `id`, or the id of what was deleted or switched off.
fn name_of(items: &[Choice], id: &str) -> String {
    match items.iter().find(|c| c.id == id) {
        Some(c) => c.name.clone(),
        None => format!("`{id}`, which is not available"),
    }
}

async fn presets(chat: &Chat<'_>) -> Result<Vec<Choice>, ApiError> {
    let all = chat.m.registry().config.list_presets().await?;
    Ok(all
        .into_iter()
        .map(|p| {
            let shown = filled(&p.bot.display_name).filter(|_| p.bot.is_bot);
            Choice {
                id: p.id,
                name: shown.unwrap_or_else(|| p.name.clone()),
                alias: p.name,
                note: if p.bot.is_bot { "bot" } else { "" }.into(),
            }
        })
        .collect())
}

async fn agents(chat: &Chat<'_>) -> Result<Vec<Choice>, ApiError> {
    let all = chat.m.registry().acp_agents.list_acp_agents().await?;
    Ok(all
        .into_iter()
        .filter(|a| a.enabled)
        .map(|a| Choice::new(a.id, a.name))
        .collect())
}

/// Lists, or `set`s the choice (`None`: the default) in the chat's settings.
async fn choose(
    chat: &Chat<'_>,
    rest: &str,
    picker: Picker<'_>,
    mut now: ChatSettings,
    set: impl FnOnce(&mut ChatSettings, Option<String>),
) -> Result<InboundOutcome, ApiError> {
    if rest.eq_ignore_ascii_case("default") {
        set(&mut now, None);
        save(chat, &now).await?;
        // A preset and an agent exclude each other: resetting one leaves the other chosen.
        let other = match picker.cmd {
            "preset" if now.agent_id.is_some() => Some("agent"),
            "agent" if now.preset_id.is_some() => Some("preset"),
            _ => None,
        };
        let text = match other {
            Some(o) => format!("New sessions here use what /{o} chose. /{o} default resets that."),
            None => "New sessions here use the default.".into(),
        };
        return Ok(say(text, None));
    }
    let text = match picker.find(chat, rest) {
        Found::One(c) => {
            set(&mut now, Some(c.id));
            save(chat, &now).await?;
            format!(
                "New sessions here use {}. /new <prompt> starts one.",
                c.name
            )
        }
        Found::Gone(_) => format!("That one is gone. Send /{} for the list.", picker.cmd),
        Found::Unknown => nothing(rest),
        Found::Say(s) => s,
    };
    Ok(say(text, None))
}

fn of_new(
    cmd: &'static str,
    head: String,
    items: Vec<Choice>,
    now: Option<String>,
) -> Picker<'static> {
    Picker {
        cmd,
        scope: "",
        head,
        items,
        current: now,
        mark: " ← current",
        page: PAGE,
        resets: true,
    }
}

/// The preset or the agent of new sessions; the agent wins, as in `/new`.
fn driver(p: &ChatPolicy) -> (Option<String>, Option<String>) {
    match filled(&p.default_agent_id) {
        Some(a) => (None, Some(a)),
        None => (filled(&p.default_preset_id), None),
    }
}

pub(super) async fn preset(chat: &Chat<'_>, rest: &str) -> Result<InboundOutcome, ApiError> {
    let (items, now) = (presets(chat).await?, settings(chat).await?);
    let (preset, agent) = driver(&chosen(chat.policy, now.clone()));
    let head = match (&preset, &agent) {
        (_, Some(a)) => format!(
            "New sessions here use the external agent {}, not a preset.",
            name_of(&agents(chat).await?, a)
        ),
        (Some(p), None) => format!("New sessions here use {}.", name_of(&items, p)),
        (None, None) => "New sessions here use the default.".into(),
    };
    choose(
        chat,
        rest,
        of_new("preset", head, items, preset),
        now,
        |s, id| {
            if id.is_some() {
                s.agent_id = None;
            }
            s.preset_id = id;
        },
    )
    .await
}

pub(super) async fn agent(chat: &Chat<'_>, rest: &str) -> Result<InboundOutcome, ApiError> {
    let (items, now) = (agents(chat).await?, settings(chat).await?);
    let (preset, agent) = driver(&chosen(chat.policy, now.clone()));
    let head = match (&preset, &agent) {
        (_, Some(a)) => format!("New sessions here use {}.", name_of(&items, a)),
        (Some(p), None) => format!(
            "New sessions here use the preset {}, not an external agent.",
            name_of(&presets(chat).await?, p)
        ),
        (None, None) => "New sessions here use no external agent.".into(),
    };
    choose(
        chat,
        rest,
        of_new("agent", head, items, agent),
        now,
        |s, id| {
            if id.is_some() {
                s.preset_id = None;
            }
            s.agent_id = id;
        },
    )
    .await
}

pub(super) async fn project(chat: &Chat<'_>, rest: &str) -> Result<InboundOutcome, ApiError> {
    let all = chat.m.registry().projects.list_projects().await?;
    let items: Vec<_> = all.into_iter().map(|p| Choice::new(p.id, p.name)).collect();
    let now = settings(chat).await?;
    let project = filled(&chosen(chat.policy, now.clone()).default_project_id);
    let head = match &project {
        Some(p) => format!("New sessions here use {}.", name_of(&items, p)),
        None => "New sessions here use the default.".into(),
    };
    choose(
        chat,
        rest,
        of_new("project", head, items, project),
        now,
        |s, id| {
            s.project_id = id;
        },
    )
    .await
}

// ----- the session's model -------------------------------------------------------------------

fn of_model(sid: &str, head: String, items: Vec<Choice>, now: String) -> Picker<'_> {
    Picker {
        cmd: "model",
        scope: sid,
        head,
        items,
        current: Some(now),
        mark: " ← current",
        page: PAGE,
        resets: false,
    }
}

/// Applies a choice; what refuses it is the answer.
async fn switch(chat: &Chat<'_>, sid: &str, req: PatchSessionRequest, done: String) -> String {
    match chat.m.patch(sid, req).await {
        Ok(()) => done,
        Err(e) => e.to_string(),
    }
}

/// Lists or changes the model of the session. It keeps its provider, so only that one's models
/// are listed.
pub(super) async fn model(chat: &Chat<'_>, sid: &str, rest: &str) -> Result<String, ApiError> {
    let m = chat.m;
    if let Some(view) = m.acp_view(sid).await {
        return Ok(agent_model(chat, sid, rest, &view).await);
    }
    let meta = m.store().load_state(sid).await?.meta;
    let provider = m
        .registry()
        .provider_record(&session_settings(&meta)?)
        .await;
    let mut head = format!(
        "Current model: {} ({})",
        meta.model,
        provider.as_ref().map_or(&meta.provider, |p| &p.name)
    );
    let mut models = vec![];
    let mut complete = false;
    if let Some(p) = &provider {
        let listing = m.registry().list_models(p);
        match tokio::time::timeout(MODELS_TIMEOUT, listing).await {
            Ok(Ok(all)) => (models, complete) = (all, true),
            Ok(Err(e)) => tracing::warn!(provider = %p.id, error = %e, "models not listed"),
            Err(_) => tracing::warn!(provider = %p.id, "models not listed in time"),
        }
    }
    if !complete {
        head.push_str("\nThe provider's models could not be listed; /model <id> still switches.");
    }
    // A model may work without being listed.
    if !models.contains(&meta.model) {
        models.insert(0, meta.model.clone());
    }
    let items = models.into_iter().map(|id| Choice::new(id.clone(), id));
    let picker = of_model(sid, head, items.collect(), meta.model.clone());
    let (id, unlisted) = match picker.find(chat, rest) {
        Found::One(c) => (c.id, false),
        Found::Gone(id) => (id, false),
        Found::Unknown => (rest.to_string(), complete),
        Found::Say(s) => return Ok(s),
    };
    let note = if unlisted {
        " The provider does not list it, so it may not work."
    } else {
        ""
    };
    let done = format!("Model set to {id}.{note}");
    let req = PatchSessionRequest {
        model: Some(id),
        ..Default::default()
    };
    Ok(switch(chat, sid, req, done).await)
}

/// The same for an external agent, which brings its own models as one of its options.
async fn agent_model(chat: &Chat<'_>, sid: &str, rest: &str, view: &Value) -> String {
    let agent = view["agent_name"].as_str().unwrap_or("an external agent");
    let options: Vec<ExternalConfigOption> =
        serde_json::from_value(view["config_options"].clone()).unwrap_or_default();
    let found = options
        .into_iter()
        .filter(is_model_option)
        .find_map(|o| match o.kind {
            ExternalConfigKind::Select {
                current_value,
                options,
            } => Some((o.id, current_value, options)),
            ExternalConfigKind::Boolean { .. } => None,
        });
    let Some((option, now, choices)) = found else {
        return format!(
            "This session runs on {agent}, which picks its own model and has not offered any to choose from."
        );
    };
    let items: Vec<_> = choices
        .into_iter()
        .map(|c| Choice::new(c.value, c.name))
        .collect();
    let current = items.iter().find(|c| c.id == now);
    let head = format!(
        "Current model: {} ({agent})",
        current.map_or(&now, |c| &c.name)
    );
    match of_model(sid, head, items, now).find(chat, rest) {
        Found::One(c) => {
            let req = PatchSessionRequest {
                acp_config: Some([(option, Value::String(c.id))].into()),
                ..Default::default()
            };
            switch(chat, sid, req, format!("Model set to {}.", c.name)).await
        }
        Found::Gone(_) => "That one is gone. Send /model for the list.".into(),
        Found::Unknown => nothing(rest),
        Found::Say(s) => s,
    }
}

// ----- the chat's session --------------------------------------------------------------------

pub(super) async fn sessions(chat: &Chat<'_>, rest: &str) -> Result<InboundOutcome, ApiError> {
    let m = chat.m;
    let hub = &m.registry().channels;
    // A channel made for one project or bot shows only that one's sessions.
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
            limit: Some(SESSIONS),
            ..Default::default()
        })
        .await?;
    let items: Vec<_> = page
        .items
        .into_iter()
        .filter(|s| bot.is_none() || SessionBot::id_of(&s.meta) == bot.as_deref())
        .map(|s| Choice {
            note: format!("{:?}", s.meta.status),
            name: match s.meta.title.trim() {
                "" => "Untitled".into(),
                t => clip(t, 60),
            },
            alias: s.meta.title,
            id: s.meta.id,
        })
        .collect();
    if items.is_empty() && rest.is_empty() {
        return Ok(say("No sessions yet. /new <prompt> starts one.", None));
    }
    let bound = hub
        .store
        .find_binding(&chat.ch.id, &chat.msg.chat_id, chat.thread())
        .await?
        .map(|b| b.session_id);
    let picker = Picker {
        cmd: "sessions",
        scope: "",
        head: String::new(),
        items,
        current: bound.clone(),
        mark: " ← this chat",
        page: SESSIONS_PAGE,
        resets: false,
    };
    match picker.find(chat, rest) {
        Found::One(Choice { id, .. }) | Found::Gone(id) => link(chat, &id).await,
        // The id of one that is older or elsewhere.
        Found::Unknown => link(chat, rest).await,
        Found::Say(s) => Ok(say(s, bound)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picker(names: &[(&str, &str)]) -> Picker<'static> {
        let items = names.iter().map(|(i, n)| Choice::new(*i, *n)).collect();
        of_new("preset", "Head.".into(), items, Some("b".into()))
    }

    fn text(f: Found) -> String {
        match f {
            Found::Say(s) => s,
            other => panic!("{other:?}"),
        }
    }

    fn id(f: Found) -> String {
        match f {
            Found::One(c) => c.id,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn items_are_found_by_number_id_and_name() {
        let p = picker(&[
            ("a", "Writer"),
            ("b", "Reviewer"),
            ("c", "Review bot"),
            ("d", "gpt-4"),
        ]);
        let (list, ids) = p.answer(&[], "");
        assert_eq!(
            text(list),
            "Head.\n1. Writer\n2. Reviewer ← current\n3. Review bot\n4. gpt-4\n\
             Send /preset <number> or <name> to choose, or /preset default."
        );
        let shown = ids.unwrap();
        let find = |w: &str| p.answer(&shown, w).0;
        assert_eq!(id(find("2")), "b");
        assert_eq!(id(find("#3")), "c");
        assert_eq!(id(find("c")), "c");
        assert_eq!(id(find("writer")), "a");
        assert_eq!(id(find("bot")), "c");
        assert_eq!(find("x"), Found::Unknown);
        // Several: with the numbers of the list.
        let many = text(find("review"));
        assert!(
            many.contains("\n2. Reviewer ← current\n3. Review bot\n"),
            "{many}"
        );
        assert!(!many.contains("Writer"));
        // Numbers only name what was shown, and are no part of a name.
        for (before, word) in [(&shown[..], "9"), (&shown[..], "0"), (&[], "4")] {
            let say = text(p.answer(before, word).0);
            assert!(say.contains("Send /preset first"), "{say}");
        }
    }

    #[test]
    fn a_bot_answers_to_both_names_and_twins_are_told_apart() {
        let mut p = picker(&[("a", "Mia"), ("b", "Twin"), ("c", "Twin")]);
        p.items[0].alias = "life-steward".into();
        assert_eq!(id(p.answer(&[], "steward").0), "a");
        assert_eq!(id(p.answer(&[], "mia").0), "a");
        assert!(text(p.answer(&[], "twin").0).contains("2. Twin ← current\n3. Twin"));
    }

    #[test]
    fn long_lists_have_pages_and_numbers_stay() {
        let names: Vec<_> = (1..=45)
            .map(|i| (format!("i{i}"), format!("N{i}")))
            .collect();
        let names: Vec<_> = names
            .iter()
            .map(|(i, n)| (i.as_str(), n.as_str()))
            .collect();
        let mut p = picker(&names);
        let (one, ids) = p.answer(&[], "");
        let one = text(one);
        assert!(
            one.contains("\n20. N20\nPage 1 of 3 (45 in all). /preset page 2"),
            "{one}"
        );
        let ids = ids.unwrap();
        // Meanwhile one comes first, and one goes.
        p.items.insert(0, Choice::new("new", "New"));
        p.items.retain(|c| c.id != "i2");
        let (three, ids) = p.answer(&ids, "page 3");
        let three = text(three);
        assert!(three.contains("\n45. N45\n46. New\nPage 3 of 3"), "{three}");
        let ids = ids.unwrap();
        assert_eq!(id(p.answer(&ids, "3").0), "i3");
        assert_eq!(p.answer(&ids, "2").0, Found::Gone("i2".into()));
        assert!(text(p.answer(&ids, "page 99").0).contains("Page 3 of 3"));
    }
}
