//! Which thinking setting a request is sent with.
//!
//! The levels a model takes come from the models.dev catalog ([`oort_catalog`]): the level asked
//! for is replaced by the nearest one. A model that is not listed gets what was asked for. When
//! the provider answers that it does not take the setting (HTTP 400), the next candidate is tried,
//! and what was rejected is remembered for the endpoint and model.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use oort_catalog::overlay::provider_id;
use oort_catalog::{Level, ThinkingSupport};
use reqwest::{RequestBuilder, Response};
use serde_json::Value;

use crate::Error;
use crate::error::extract_error_message;
use crate::http;
use crate::models::WireProtocol;
use crate::types::{ReasoningEffort, ThinkingConfig, Vendor};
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
}

impl From<ReasoningEffort> for Level {
    fn from(effort: ReasoningEffort) -> Self {
        match effort {
            ReasoningEffort::Low => Self::Low,
            ReasoningEffort::Medium => Self::Medium,
            ReasoningEffort::High => Self::High,
            ReasoningEffort::XHigh => Self::XHigh,
            ReasoningEffort::Max => Self::Max,
        }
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

impl Plan {
    pub(crate) fn new(
        protocol: WireProtocol,
        vendor: Vendor,
        options: &ProviderOptions,
        base_url: &str,
        model: &str,
        config: Option<&ThinkingConfig>,
    ) -> Self {
        let candidates = match config {
            None => vec![Choice::Omit],
            Some(config) => {
                let id = options.catalog_id.as_deref().unwrap_or(vendor.as_str());
                let support =
                    oort_catalog::current().thinking(provider_id(id, Some(base_url)), model);
                candidates(protocol, vendor, support, config)
            }
        };
        Self {
            scope: (protocol, base_url.to_string(), model.to_string()),
            candidates,
        }
    }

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
    ) -> Result<Response, Error> {
        let mut rejected = self.remembered();
        let known = rejected.len();
        let mut choice = self.best(&rejected);
        let mut sent = body(choice)?;
        loop {
            let error = match http::send(post(&sent)?, options).await {
                Ok(response) => {
                    // Only now is it certain that the setting was the problem.
                    if rejected.len() > known {
                        self.remember(rejected);
                    }
                    return Ok(response);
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

/// `levels` by distance from `want`. Of two at the same distance the weaker one comes first, or
/// the stronger one if `up`.
fn nearest(want: Level, levels: impl IntoIterator<Item = Level>, up: bool) -> Vec<Level> {
    let mut out: Vec<Level> = levels.into_iter().collect();
    let distance = |l: Level| (l as i32 - want as i32).abs();
    out.sort_by_key(|&l| (distance(l), (l > want) != up));
    out
}

fn candidates(
    protocol: WireProtocol,
    vendor: Vendor,
    support: Option<ThinkingSupport>,
    config: &ThinkingConfig,
) -> Vec<Choice> {
    if support.as_ref().is_some_and(|s| !s.thinks) {
        return vec![Choice::Omit];
    }
    // Their Chat Completions have a switch, and levels only for some models.
    let switch_only = protocol == WireProtocol::OpenaiChat
        && matches!(vendor, Vendor::Deepseek | Vendor::Kimi)
        && support.is_none();
    let mut levels = match &support {
        _ if switch_only => Vec::new(),
        Some(s) => s.levels.clone(),
        None => Level::ALL.to_vec(),
    };
    if protocol == WireProtocol::AnthropicMessages {
        levels.retain(|l| *l != Level::Minimal);
    }
    let mut out = Vec::new();
    if config.enabled {
        if let Some(effort) = config.effort {
            // Z.ai documents its levels that way: medium is high, and xhigh is max.
            let up = vendor == Vendor::Zai;
            out.extend(
                nearest(effort.into(), levels, up)
                    .into_iter()
                    .map(Choice::Level),
            );
        }
        out.push(Choice::On);
    } else {
        // Gemini has no way to say it. OpenRouter calls it `none` for every model.
        if protocol != WireProtocol::Gemini {
            match &support {
                Some(s) if s.none || (s.toggle && vendor == Vendor::Openrouter) => {
                    out.push(Choice::None);
                }
                Some(s) if !s.toggle => {}
                _ => out.push(Choice::Off),
            }
        }
        // The least thinking there is.
        out.extend(levels.into_iter().map(Choice::Level));
    }
    out.push(Choice::Omit);
    out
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
