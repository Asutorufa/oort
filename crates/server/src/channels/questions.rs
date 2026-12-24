//! Questions of running tools (MCP `elicitation/create`) in chats (#282): a card with buttons
//! for what has few answers, and free text for the rest. Whoever answers first, here or in
//! Oort, settles the card everywhere.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};

use oort_agent::{ElicitationKind, ElicitationRequest, ElicitationResponse};
use oort_channels::adapter::MessageAction;
use oort_channels::clip;
use serde_json::{Map, Number, Value, json};

use super::delivery::{Card, update_card};
use super::dispatch::{Notice, notify};
use crate::api::ApiError;
use crate::manager::SessionManager;

pub const EVENT: &str = "elicitation_required";
/// Most answers shown as buttons.
const MAX_BUTTONS: usize = 10;
/// Settled questions remembered, for cards still on their way.
const KEPT: usize = 64;

#[derive(Debug, Clone)]
struct Open {
    session: String,
    request: ElicitationRequest,
    card: Card,
}

#[derive(Debug, Clone)]
pub struct Settled {
    pub card: Card,
    pub how: String,
}

/// The questions chats were asked, by request id (also the id of their notification).
#[derive(Default)]
pub struct Questions {
    open: Mutex<BTreeMap<String, Open>>,
    settled: Mutex<VecDeque<(String, Settled)>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Questions {
    /// Closes a question. `None`: somebody else did.
    fn take(&self, id: &str, how: &str) -> Option<Settled> {
        // Both under one lock: a card is always either open or settled.
        let mut settled = lock(&self.settled);
        let s = Settled {
            card: lock(&self.open).remove(id)?.card,
            how: how.into(),
        };
        if settled.len() == KEPT {
            settled.pop_front();
        }
        settled.push_back((id.into(), s.clone()));
        Some(s)
    }

    pub fn settled(&self, id: &str) -> Option<Settled> {
        lock(&self.settled)
            .iter()
            .find(|(i, _)| i == id)
            .map(|(_, s)| s.clone())
    }

    pub fn is_open(&self, id: &str) -> bool {
        lock(&self.open).contains_key(id)
    }

    /// The latest open question of a session.
    pub fn of_session(&self, session: &str) -> Option<String> {
        // Request ids are UUIDv7: the greatest is the latest.
        lock(&self.open)
            .iter()
            .rev()
            .find(|(_, q)| q.session == session)
            .map(|(id, _)| id.clone())
    }

    fn all_of(&self, session: &str) -> Vec<String> {
        lock(&self.open)
            .iter()
            .filter(|(_, q)| q.session == session)
            .map(|(id, _)| id.clone())
            .collect()
    }
}

fn properties(schema: &Value) -> Vec<(&String, &Value)> {
    schema
        .get("properties")
        .and_then(Value::as_object)
        .map(|p| p.iter().collect())
        .unwrap_or_default()
}

/// The values a field takes and what each is called.
fn options(field: &Value) -> Vec<(Value, String)> {
    let text = |v: &Value| v.as_str().map_or_else(|| v.to_string(), str::to_string);
    if field.get("type").and_then(Value::as_str) == Some("boolean") {
        return vec![(json!(true), "Yes".into()), (json!(false), "No".into())];
    }
    if let Some(list) = field.get("enum").and_then(Value::as_array) {
        let names = field.get("enumNames").and_then(Value::as_array);
        return list
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let name = names.and_then(|n| n.get(i)?.as_str());
                (v.clone(), name.map_or_else(|| text(v), str::to_string))
            })
            .collect();
    }
    let titled = field.get("oneOf").or_else(|| field.get("anyOf"));
    titled
        .and_then(Value::as_array)
        .map(|l| {
            l.iter()
                .filter_map(|o| {
                    let v = o.get("const")?;
                    let title = o.get("title").and_then(Value::as_str);
                    Some((v.clone(), title.map_or_else(|| text(v), str::to_string)))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn secret(field: &Value) -> bool {
    field.get("format").and_then(Value::as_str) == Some("password")
        || field.get("writeOnly").and_then(Value::as_bool) == Some(true)
}

/// The answers that are one press away: each button's label and the response it stands for.
fn choices(r: &ElicitationRequest) -> Vec<(String, ElicitationResponse)> {
    let accept = |content| ElicitationResponse::Accept { content };
    let schema = match &r.kind {
        ElicitationKind::Url { .. } => return vec![("Done".into(), accept(None))],
        ElicitationKind::Form { schema } => schema,
    };
    match properties(schema).as_slice() {
        [] => vec![("Accept".into(), accept(None))],
        [(name, field)] => {
            let all = options(field);
            if all.len() > MAX_BUTTONS {
                return vec![];
            }
            all.into_iter()
                .map(|(v, label)| (label, accept(Some([(name.to_string(), v)].into()))))
                .collect()
        }
        _ => vec![],
    }
}

/// The buttons of a question's card. An id stays within the 64 bytes platforms allow.
pub(super) fn actions(id: &str, r: &ElicitationRequest) -> Vec<MessageAction> {
    let decline = MessageAction {
        id: format!("elicit:{id}:d"),
        label: "Decline".into(),
        style: "danger".into(),
    };
    choices(r)
        .into_iter()
        .enumerate()
        .map(|(i, (label, _))| MessageAction {
            id: format!("elicit:{id}:{i}"),
            label: clip(&label, 40),
            style: "primary".into(),
        })
        .chain([decline])
        .collect()
}

/// What a form asks for, and how to answer it in text.
fn hint(r: &ElicitationRequest) -> String {
    let schema = match &r.kind {
        ElicitationKind::Url { url, .. } => return format!("Open {url}"),
        ElicitationKind::Form { schema } => schema,
    };
    let fields = properties(schema);
    if fields.iter().any(|(_, f)| secret(f)) {
        return "It asks for a secret: answer in Oort.".into();
    }
    if !choices(r).is_empty() {
        return String::new();
    }
    let lines: Vec<String> = fields
        .iter()
        .map(|(name, f)| {
            let what = f
                .get("description")
                .or_else(|| f.get("title"))
                .and_then(Value::as_str)
                .map(|d| format!(" — {}", clip(d, 120)))
                .unwrap_or_default();
            let of = options(f);
            let of = match of.is_empty() {
                true => String::new(),
                false => {
                    let names: Vec<_> = of.iter().map(|(_, n)| n.as_str()).collect();
                    format!(" ({})", clip(&names.join(", "), 200))
                }
            };
            format!("• {name}{what}{of}")
        })
        .collect();
    let how = match fields.len() {
        1 => "Reply to this message with the answer, or send /answer <text>.",
        _ => {
            "Reply to this message (or send /answer) with one `name: value` per line, or a JSON object."
        }
    };
    format!("{}\n{how}", lines.join("\n"))
}

fn coerce(field: &Value, name: &str, text: &str) -> Result<Value, String> {
    let kind = field
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("string");
    if kind == "array" {
        let items = field.get("items").unwrap_or(&Value::Null);
        return text
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| coerce(items, name, s))
            .collect::<Result<Vec<_>, _>>()
            .map(Value::Array);
    }
    if kind == "boolean" {
        return match text.to_lowercase().as_str() {
            "yes" | "y" | "true" | "1" | "on" | "はい" | "예" | "네" => Ok(json!(true)),
            "no" | "n" | "false" | "0" | "off" | "いいえ" | "아니요" => Ok(json!(false)),
            _ => Err(format!("`{name}` takes yes or no")),
        };
    }
    let of = options(field);
    if !of.is_empty() {
        let low = text.to_lowercase();
        return of
            .iter()
            .find(|(v, label)| {
                label.to_lowercase() == low || v.as_str().is_some_and(|s| s.to_lowercase() == low)
            })
            .map(|(v, _)| v.clone())
            .ok_or_else(|| {
                let names: Vec<_> = of.iter().map(|(_, n)| n.as_str()).collect();
                format!("`{name}` is one of: {}", names.join(", "))
            });
    }
    let number = |n: Option<Number>| {
        n.map(Value::Number)
            .ok_or_else(|| format!("`{name}` takes a number"))
    };
    match kind {
        "integer" => number(text.parse::<i64>().ok().map(Into::into)),
        "number" => number(match text.parse::<i64>() {
            Ok(i) => Some(i.into()),
            Err(_) => text.parse::<f64>().ok().and_then(Number::from_f64),
        }),
        _ => Ok(json!(text)),
    }
}

/// The form filled in from a chat message, or what is wrong with it.
pub(super) fn parse(r: &ElicitationRequest, text: &str) -> Result<ElicitationResponse, String> {
    let schema = match &r.kind {
        ElicitationKind::Url { .. } => return Ok(ElicitationResponse::Accept { content: None }),
        ElicitationKind::Form { schema } => schema,
    };
    let fields = properties(schema);
    if fields.iter().any(|(_, f)| secret(f)) {
        return Err("This question asks for a secret: answer it in Oort.".into());
    }
    let text = text.trim();
    let object = serde_json::from_str::<Map<String, Value>>(text).ok();
    let mut out = BTreeMap::new();
    match (fields.as_slice(), object) {
        ([], _) => return Ok(ElicitationResponse::Accept { content: None }),
        (_, Some(given)) => {
            for (k, v) in given {
                let (_, field) = fields
                    .iter()
                    .find(|(n, _)| **n == k)
                    .ok_or_else(|| format!("there is no field `{k}`"))?;
                let v = match &v {
                    Value::String(s) => coerce(field, &k, s)?,
                    _ => v,
                };
                out.insert(k, v);
            }
        }
        ([(name, field)], None) => {
            out.insert(name.to_string(), coerce(field, name, text)?);
        }
        (_, None) => {
            for line in text.lines().filter(|l| !l.trim().is_empty()) {
                let (k, v) = line
                    .split_once([':', '：', '='])
                    .ok_or("write one `name: value` per line")?;
                let (name, field) = fields
                    .iter()
                    .find(|(n, _)| n.eq_ignore_ascii_case(k.trim()))
                    .ok_or_else(|| format!("there is no field `{}`", k.trim()))?;
                out.insert(name.to_string(), coerce(field, name, v.trim())?);
            }
        }
    }
    let missing: Vec<&str> = schema
        .get("required")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|k| !out.contains_key(*k))
        .collect();
    if !missing.is_empty() {
        return Err(format!("still missing: {}", missing.join(", ")));
    }
    Ok(ElicitationResponse::Accept { content: Some(out) })
}

/// Tells the inbox and the channels about a new question.
pub(super) async fn asked(
    m: &Arc<SessionManager>,
    session: String,
    session_title: &str,
    id: String,
    request: ElicitationRequest,
) {
    let hint = hint(&request);
    let mut body = format!(
        "{session_title} · {}: {}",
        request.source,
        clip(&request.message, 1000)
    );
    if !hint.is_empty() {
        body = format!("{body}\n{hint}");
    }
    let title = "A tool asks a question".to_string();
    let hub = &m.registry().channels;
    lock(&hub.questions.open).insert(
        id.clone(),
        Open {
            session: session.clone(),
            request: request.clone(),
            card: Card {
                title: title.clone(),
                body: body.clone(),
                session_id: Some(session.clone()),
            },
        },
    );
    let n = Notice {
        id: Some(id.clone()),
        event_type: EVENT,
        severity: "warn",
        title,
        body,
        session_id: Some(session),
        payload: json!({ "request_id": id, "source": request.source,
            "session_title": session_title }),
        actions: actions(&id, &request),
        ..Default::default()
    };
    notify(m, n).await;
}

/// Settles a question's notification and cards, once.
pub(super) async fn settle(m: &SessionManager, id: &str, how: &str) {
    if let Some(s) = m.registry().channels.questions.take(id, how) {
        show_settled(m, id, &s.card, how).await;
    }
}

async fn show_settled(m: &SessionManager, id: &str, card: &Card, how: &str) {
    let hub = &m.registry().channels;
    match hub.notes.resolve_notification(id).await {
        Ok(Some(n)) => hub.updated(vec![n]).await,
        Ok(None) => {}
        Err(e) => tracing::warn!(error = %e, "notification not settled"),
    }
    update_card(m, id, card, how).await;
}

/// The turn is over: nothing waits for its questions.
pub(super) async fn settle_session(m: &SessionManager, session: &str, how: &str) {
    for id in m.registry().channels.questions.all_of(session) {
        settle(m, &id, how).await;
    }
}

/// How a chat answers.
pub(super) enum Reply<'a> {
    /// A pressed button (the last part of its action id).
    Button(&'a str),
    Text(&'a str),
    Decline,
}

/// Answers a question from a chat; `who` says by whom. `Err` says why not.
pub(super) async fn answer(
    m: &SessionManager,
    id: &str,
    reply: Reply<'_>,
    who: &str,
) -> Result<String, ApiError> {
    let hub = &m.registry().channels;
    let gone = || ApiError::Conflict("this question was already answered".into());
    let q = lock(&hub.questions.open)
        .get(id)
        .cloned()
        .ok_or_else(gone)?;
    let response = match reply {
        Reply::Button("d") | Reply::Decline => ElicitationResponse::Decline,
        Reply::Button(n) => {
            let n: usize = n
                .parse()
                .map_err(|_| ApiError::BadRequest("unknown answer".into()))?;
            let mut all = choices(&q.request);
            if n >= all.len() {
                return Err(ApiError::BadRequest("unknown answer".into()));
            }
            all.swap_remove(n).1
        }
        Reply::Text(t) => parse(&q.request, t).map_err(ApiError::BadRequest)?,
    };
    let how = match response {
        ElicitationResponse::Accept { .. } => format!("Answered by {who}"),
        _ => format!("Declined by {who}"),
    };
    // Taken before the tool goes on: its end would settle the card too.
    let s = hub.questions.take(id, &how).ok_or_else(gone)?;
    let r = m.registry().elicitations.answer(&q.session, id, response);
    let how = if r.is_ok() { &how } else { "No longer waiting" };
    show_settled(m, id, &s.card, how).await;
    r.map(|()| q.session).map_err(|_| gone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form(schema: Value) -> ElicitationRequest {
        ElicitationRequest {
            source: "mock".into(),
            message: "Which?".into(),
            kind: ElicitationKind::Form { schema },
        }
    }

    fn content(r: Result<ElicitationResponse, String>) -> Value {
        match r {
            Ok(ElicitationResponse::Accept { content }) => json!(content),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn few_answers_become_buttons() {
        let id = "0190a0b0-0000-7000-8000-000000000000";
        let labels = |r: &ElicitationRequest| -> Vec<String> {
            let all = actions(id, r);
            assert!(all.iter().all(|a| a.id.len() <= 64));
            all.into_iter().map(|a| a.label).collect()
        };
        let one = |field: Value| form(json!({"type": "object", "properties": {"x": field}}));
        assert_eq!(
            labels(&one(json!({"type": "boolean"}))),
            ["Yes", "No", "Decline"]
        );
        let named = json!({"type": "string", "enum": ["r", "g"], "enumNames": ["Red", "Green"]});
        assert_eq!(labels(&one(named)), ["Red", "Green", "Decline"]);
        let titled = json!({"type": "string", "oneOf": [{"const": "a", "title": "Alpha"}]});
        assert_eq!(labels(&one(titled)), ["Alpha", "Decline"]);
        assert_eq!(
            labels(&form(json!({"type": "object"}))),
            ["Accept", "Decline"]
        );
        assert_eq!(labels(&one(json!({"type": "string"}))), ["Decline"]);
        let url = ElicitationRequest {
            kind: ElicitationKind::Url {
                url: "https://x.y".into(),
                elicitation_id: None,
            },
            ..form(Value::Null)
        };
        assert_eq!(labels(&url), ["Done", "Decline"]);
        assert!(hint(&url).contains("https://x.y"));
    }

    #[test]
    fn text_fills_in_a_form() {
        let one = form(json!({"properties": {"n": {"type": "integer"}}}));
        assert_eq!(content(parse(&one, " 42 ")), json!({"n": 42}));
        assert!(parse(&one, "many").unwrap_err().contains("number"));
        let many = form(json!({
            "properties": {
                "name": {"type": "string"}, "ok": {"type": "boolean"},
                "tags": {"type": "array", "items": {"enum": ["a", "b"]}}
            },
            "required": ["name"]
        }));
        assert_eq!(
            content(parse(&many, "Name: Ada: L\nok: yes\ntags: A, b")),
            json!({"name": "Ada: L", "ok": true, "tags": ["a", "b"]})
        );
        assert_eq!(
            content(parse(&many, r#"{"name": "Ada", "ok": false}"#)),
            json!({"name": "Ada", "ok": false})
        );
        assert!(
            parse(&many, "ok: no")
                .unwrap_err()
                .contains("missing: name")
        );
        assert!(parse(&many, "nope: 1").unwrap_err().contains("no field"));
        assert!(
            parse(&many, "tags: z")
                .unwrap_err()
                .contains("one of: a, b")
        );
        let secret = form(json!({"properties": {"p": {"type": "string", "format": "password"}}}));
        assert!(parse(&secret, "x").unwrap_err().contains("in Oort"));
        assert!(hint(&secret).contains("in Oort"));
    }
}
