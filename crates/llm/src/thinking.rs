//! Which thinking setting a request is sent with.
//!
//! The levels a model takes come from the models.dev catalog ([`oort_catalog`]): the level asked
//! for is replaced by the nearest one. A model that is not listed gets what was asked for. When
//! the provider answers that it does not take the setting (HTTP 400), the next candidate is tried,
//! and what was rejected is remembered for the endpoint and model. [`ThinkingOptions`] says the
//! same beforehand, for a user to choose from.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use futures_util::{Stream, StreamExt, stream};
use oort_catalog::overlay::provider_id;
use oort_catalog::{Level, ThinkingSupport};
use reqwest::{RequestBuilder, Response};
use serde_json::Value;

use crate::Error;
use crate::anthropic::claude;
use crate::client::ChatStream;
use crate::error::extract_error_message;
use crate::gemini::takes_budget;
use crate::http;
use crate::models::WireProtocol;
use crate::types::{ReasoningEffort, StreamEvent, ThinkingConfig, Vendor};
use crate::vendor::ProviderOptions;

/// One way to ask for thinking, before it is spelled the way a protocol wants it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Choice {
    /// Say nothing about it.
    Omit,
    /// Think, with no level.
    On,
    Level(Level),
    /// Do not think: the level called `none`.
    None,
    /// Do not think: the vendor's own switch, where it has one.
    Off,
}

impl Choice {
    /// The level as OpenAI-style APIs spell it.
    pub(crate) fn effort(self) -> Option<&'static str> {
        match self {
            Self::Level(l) => Some(l.as_str()),
            Self::None => Some("none"),
            Self::Omit | Self::On | Self::Off => None,
        }
    }

    pub(crate) fn thinks(self) -> bool {
        matches!(self, Self::On | Self::Level(_))
    }

    /// As [`StreamEvent::ThinkingAdjusted`] names it.
    fn name(self) -> &'static str {
        match self {
            Self::Omit => "default",
            Self::On => "on",
            Self::Level(l) => l.as_str(),
            Self::None | Self::Off => "off",
        }
    }
}

impl From<ReasoningEffort> for Level {
    fn from(effort: ReasoningEffort) -> Self {
        match effort {
            ReasoningEffort::Minimal => Self::Minimal,
            ReasoningEffort::Low => Self::Low,
            ReasoningEffort::Medium => Self::Medium,
            ReasoningEffort::High => Self::High,
            ReasoningEffort::XHigh => Self::XHigh,
            ReasoningEffort::Max => Self::Max,
        }
    }
}

impl From<Level> for ReasoningEffort {
    fn from(level: Level) -> Self {
        match level {
            Level::Minimal => Self::Minimal,
            Level::Low => Self::Low,
            Level::Medium => Self::Medium,
            Level::High => Self::High,
            Level::XHigh => Self::XHigh,
            Level::Max => Self::Max,
        }
    }
}

/// What a user can choose for a model. What a request asks for beyond it is replaced; see
/// [`Self::sent`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ThinkingOptions {
    /// Whether it can be told not to think.
    pub off: bool,
    /// Weakest first.
    pub levels: Vec<ReasoningEffort>,
    /// No levels, but thinking can be turned on: any level does that.
    pub switch: bool,
    /// See [`nearest`].
    up: bool,
}

/// The setting a request goes out with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThinkingSent {
    /// Nothing is said about it, or nothing that could be chosen.
    Default,
    Off,
    On,
    Level(ReasoningEffort),
}

impl ThinkingOptions {
    /// What becomes of `effort`, or of "off" if that is `None`.
    pub fn sent(&self, effort: Option<ReasoningEffort>) -> ThinkingSent {
        let levels = self.levels.iter().map(|l| Level::from(*l));
        let level = match effort {
            None if self.off => return ThinkingSent::Off,
            Some(_) if self.switch => return ThinkingSent::On,
            None => levels.min(),
            Some(effort) => nearest(effort.into(), levels, self.up).first().copied(),
        };
        level.map_or(ThinkingSent::Default, |l| ThinkingSent::Level(l.into()))
    }
}

/// Where a rejection holds.
type Scope = (WireProtocol, String, String);

static REJECTED: Mutex<Option<HashMap<Scope, Vec<Choice>>>> = Mutex::new(None);

/// The settings a request may be sent with, best first.
#[derive(Debug, Clone)]
pub(crate) struct Plan {
    scope: Scope,
    /// Never empty.
    candidates: Vec<Choice>,
}

/// A model as a client reaches it.
#[derive(Clone, Copy)]
pub(crate) struct Endpoint<'a> {
    pub protocol: WireProtocol,
    pub vendor: Vendor,
    pub options: &'a ProviderOptions,
    pub base_url: &'a str,
    pub model: &'a str,
}

impl Endpoint<'_> {
    fn offer(&self) -> Offer {
        let id = (self.options.catalog_id.as_deref()).unwrap_or(self.vendor.as_str());
        let provider = provider_id(id, Some(self.base_url));
        let support = oort_catalog::current().thinking(provider, self.model);
        Offer::new(self.protocol, self.vendor, self.model, support)
    }

    pub(crate) fn plan(&self, config: Option<&ThinkingConfig>) -> Plan {
        Plan {
            scope: (
                self.protocol,
                self.base_url.to_string(),
                self.model.to_string(),
            ),
            candidates: match config {
                None => vec![Choice::Omit],
                Some(config) => self.offer().candidates(config),
            },
        }
    }

    /// What can be chosen, without what was rejected before.
    pub(crate) fn thinking_options(&self) -> ThinkingOptions {
        let rejected = self.plan(None).remembered();
        self.offer().options(&rejected)
    }
}

impl Plan {
    fn remembered(&self) -> Vec<Choice> {
        let all = REJECTED.lock().unwrap_or_else(PoisonError::into_inner);
        all.as_ref()
            .and_then(|m| m.get(&self.scope))
            .cloned()
            .unwrap_or_default()
    }

    fn remember(&self, rejected: Vec<Choice>) {
        let mut all = REJECTED.lock().unwrap_or_else(PoisonError::into_inner);
        let known = all
            .get_or_insert_default()
            .entry(self.scope.clone())
            .or_default();
        for choice in rejected {
            if !known.contains(&choice) {
                known.push(choice);
            }
        }
    }

    fn best(&self, rejected: &[Choice]) -> Choice {
        let mut left = self.candidates.iter().filter(|c| !rejected.contains(c));
        *left.next().unwrap_or(&Choice::Omit)
    }

    /// What to send, given what was rejected before.
    #[cfg(test)]
    pub(crate) fn choice(&self) -> Choice {
        self.best(&self.remembered())
    }

    /// Sends the request, trying the next candidate when the provider does not take one.
    pub(crate) async fn send(
        &self,
        options: &ProviderOptions,
        body: impl Fn(Choice) -> Result<Value, Error>,
        post: impl Fn(&Value) -> Result<RequestBuilder, Error>,
    ) -> Result<Sent, Error> {
        let mut rejected = self.remembered();
        let known = rejected.len();
        let mut choice = self.best(&rejected);
        let asked = choice;
        let mut sent = body(choice)?;
        loop {
            let error = match http::send(post(&sent)?, options).await {
                Ok(response) => {
                    // Only now is it certain that the setting was the problem.
                    if rejected.len() > known {
                        self.remember(rejected);
                    }
                    return Ok(Sent {
                        response,
                        adjusted: (choice != asked).then_some((asked, choice)),
                    });
                }
                Err(error) => error,
            };
            match rejection(&error) {
                None => return Err(error),
                Some(Rejection::Value) => rejected.push(choice),
                Some(Rejection::Parameter) => rejected.extend(
                    (self.candidates.iter()).filter(|c| c.effort().is_some() || **c == choice),
                ),
            }
            let next = self.best(&rejected);
            let body = body(next)?;
            // Nothing left to try, or `extra_body` sets it.
            if body == sent {
                return Err(error);
            }
            tracing::info!(model = %self.scope.2, rejected = ?choice, next = ?next,
                "the provider does not take this thinking setting; trying another");
            (choice, sent) = (next, body);
        }
    }
}

/// An answer, and what the setting had to be changed from and to for it.
#[derive(Debug)]
pub(crate) struct Sent {
    pub response: Response,
    adjusted: Option<(Choice, Choice)>,
}

impl Sent {
    /// `events` of the answer, after one that tells of the change.
    pub(crate) fn stream(
        adjusted: Option<StreamEvent>,
        events: impl Stream<Item = Result<StreamEvent, Error>> + Send + 'static,
    ) -> ChatStream {
        Box::pin(stream::iter(adjusted.map(Ok)).chain(events))
    }

    pub(crate) fn adjusted(&self) -> Option<StreamEvent> {
        let (asked, sent) = self.adjusted?;
        Some(StreamEvent::ThinkingAdjusted {
            asked: asked.name().into(),
            sent: sent.name().into(),
        })
    }
}

/// `levels` by distance from `want`. Of two at the same distance the weaker one comes first, or
/// the stronger one if `up`.
fn nearest(want: Level, levels: impl IntoIterator<Item = Level>, up: bool) -> Vec<Level> {
    let mut out: Vec<Level> = levels.into_iter().collect();
    let distance = |l: Level| (l as i32 - want as i32).abs();
    out.sort_by_key(|&l| (distance(l), (l > want) != up));
    out
}

/// What a model takes, as far as the protocol can say it.
#[derive(Debug, Clone)]
struct Offer {
    thinks: bool,
    levels: Vec<Level>,
    /// How "do not think" is said, if it can be.
    off: Option<Choice>,
    up: bool,
}

impl Offer {
    /// `support` is `None` for a model that is not listed.
    fn new(
        protocol: WireProtocol,
        vendor: Vendor,
        model: &str,
        support: Option<ThinkingSupport>,
    ) -> Self {
        let mut offer = Self {
            thinks: support.as_ref().is_none_or(|s| s.thinks),
            levels: Vec::new(),
            off: None,
            // Z.ai documents its levels that way: medium is high, and xhigh is max.
            up: vendor == Vendor::Zai,
        };
        if !offer.thinks {
            return offer;
        }
        // These are sent a token budget, whatever levels are listed.
        let budget = match protocol {
            WireProtocol::AnthropicMessages => claude::takes_budget(model).then_some(true),
            WireProtocol::Gemini => takes_budget(model).then(|| !model.contains("-pro")),
            _ => None,
        };
        if let Some(can_be_off) = budget {
            offer.levels = vec![Level::Low, Level::Medium, Level::High];
            offer.off = can_be_off.then_some(Choice::Off);
            return offer;
        }
        // Their Chat Completions have a switch, and levels only for some models.
        let switch_only = protocol == WireProtocol::OpenaiChat
            && matches!(vendor, Vendor::Deepseek | Vendor::Kimi);
        (offer.levels, offer.off) = match support {
            None if switch_only => (Vec::new(), Some(Choice::Off)),
            None => (Level::ALL.to_vec(), Some(Choice::Off)),
            // OpenRouter calls it `none` for every model.
            Some(s) if s.none || (s.toggle && vendor == Vendor::Openrouter) => {
                (s.levels, Some(Choice::None))
            }
            Some(s) => (s.levels, s.toggle.then_some(Choice::Off)),
        };
        match protocol {
            WireProtocol::AnthropicMessages => offer.levels.retain(|l| *l != Level::Minimal),
            // Has no way to say "off".
            WireProtocol::Gemini => {
                offer.levels.retain(|l| *l != Level::Max);
                offer.off = None;
            }
            _ => {}
        }
        offer
    }

    fn candidates(&self, config: &ThinkingConfig) -> Vec<Choice> {
        if !self.thinks {
            return vec![Choice::Omit];
        }
        let mut out = Vec::new();
        let levels = self.levels.iter().copied();
        if config.enabled {
            if let Some(effort) = config.effort {
                let levels = nearest(effort.into(), levels, self.up);
                out.extend(levels.into_iter().map(Choice::Level));
            }
            out.push(Choice::On);
        } else {
            out.extend(self.off);
            // The least thinking there is.
            out.extend(levels.map(Choice::Level));
        }
        out.push(Choice::Omit);
        out
    }

    fn options(&self, rejected: &[Choice]) -> ThinkingOptions {
        let ok = |c: &Choice| !rejected.contains(c);
        let levels = self.levels.iter().copied();
        let levels: Vec<_> = (levels.filter(|l| ok(&Choice::Level(*l))))
            .map(ReasoningEffort::from)
            .collect();
        ThinkingOptions {
            off: self.off.as_ref().is_some_and(ok),
            switch: levels.is_empty() && self.off.is_some() && ok(&Choice::On),
            levels,
            up: self.up,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rejection {
    /// This setting; another one may do.
    Value,
    /// The model takes no level at all.
    Parameter,
}

/// Whether the provider refused the thinking setting. Errors that only mention thinking (a lost
/// signature, a budget above `max_tokens`) are not about it, and trying again would hide them.
fn rejection(error: &Error) -> Option<Rejection> {
    let Error::Api {
        status: Some(400 | 422),
        message,
        body,
    } = error
    else {
        return None;
    };
    let json = body
        .as_deref()
        .and_then(|b| serde_json::from_str::<Value>(b).ok());
    // Without a message of its own the body stands in for it, and that may quote the conversation.
    let own = body.as_deref().and_then(extract_error_message).is_some();
    let text = match json.as_ref().map(said_about) {
        Some(said) if !own && !said.is_empty() => said,
        Some(said) => format!("{message}\n{said}"),
        None => message.clone(),
    }
    .to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| text.contains(w));

    if has(&[
        "signature",
        "thinking block",
        "budget_tokens",
        "max_tokens",
        "reasoning_content",
        "messages.",
        "context length",
    ]) {
        return None;
    }
    let level = has(&[
        "effort",
        "thinking_level",
        "thinkinglevel",
        "thinking level",
        "reasoning level",
    ]);
    let switch = has(&["thinking", "reasoning"])
        && has(&["disable", "turned off", "turn off", "'none'", "\"none\""]);
    if !level && !switch {
        return None;
    }
    if level
        && has(&[
            "unsupported parameter",
            "unsupported_parameter",
            "unrecognized request argument",
            "unknown parameter",
            "unknown_parameter",
            "unknown name",
            "unknown field",
            "extra inputs are not permitted",
            "extra_forbidden",
        ])
    {
        return Some(Rejection::Parameter);
    }
    has(&[
        "not support",
        "n't support",
        "unsupported",
        "only support",
        "supported values",
        "invalid",
        "must be",
        "should be",
        "expected",
        "not allowed",
        "not permitted",
        "not available",
        "not one of",
        "not a valid",
        "unknown",
        "unrecognized",
        "cannot",
        "can't",
        "can not",
        "requires",
        "always",
    ])
    .then_some(Rejection::Value)
}

/// What an error body says beyond its message: OpenAI's `param` and `code`, and the places and
/// messages of a validation error (FastAPI's `detail`), without the input it quotes.
fn said_about(body: &Value) -> String {
    let body = body.get(0).unwrap_or(body);
    let mut out = Vec::new();
    let error = body.get("error").unwrap_or(body);
    for key in ["param", "code"] {
        out.extend(error.get(key).and_then(Value::as_str).map(str::to_string));
    }
    for item in body
        .get("detail")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let place = item
            .get("loc")
            .and_then(Value::as_array)
            .into_iter()
            .flatten();
        out.push(
            place
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("."),
        );
        for key in ["msg", "type"] {
            out.extend(item.get(key).and_then(Value::as_str).map(str::to_string));
        }
    }
    out.join("\n")
}

#[cfg(test)]
mod tests;
