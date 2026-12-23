//! How a Claude model is told to think: with an effort level from 4.6 on, with a token budget
//! before (<https://platform.claude.com/docs/en/build-with-claude/thinking/reference/configuration>).

use crate::types::ReasoningEffort;
use crate::vendor::model_name;

/// A model that takes `thinking: adaptive` and `output_config.effort`. Those after 4.6 answer
/// HTTP 400 to a budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Adaptive {
    xhigh: bool,
    /// Answers HTTP 400 when asked not to think.
    pub(super) always: bool,
}

impl Adaptive {
    /// `None`: an older Claude, or not one.
    pub(super) fn of(model: &str) -> Option<Self> {
        let name = model_name(model);
        // Also `us.anthropic.claude-…`; OpenRouter writes `4.7`.
        let rest = &name[name.find("claude-")? + "claude-".len()..];
        let mut parts = rest.split(['-', '.', '@', ':', '[']);
        let family = parts.next()?;
        // Two digits at most: what follows may be a date.
        let mut number = || parts.next().filter(|p| p.len() <= 2)?.parse::<u32>().ok();
        let (major, minor) = (number(), number().unwrap_or(0));
        let version = match (family, major) {
            ("mythos", None) if rest.starts_with("mythos-preview") => (4, 6),
            (_, major) => (major?, minor),
        };
        let always = match family {
            "fable" | "mythos" => true,
            "opus" | "sonnet" => version >= (5, 5),
            _ => false,
        };
        (family.parse::<u32>().is_err() && version >= (4, 6)).then_some(Self {
            xhigh: version >= (4, 7),
            always,
        })
    }

    pub(super) fn effort(self, effort: ReasoningEffort) -> &'static str {
        match effort {
            ReasoningEffort::Low => "low",
            ReasoningEffort::Medium => "medium",
            ReasoningEffort::XHigh if self.xhigh => "xhigh",
            ReasoningEffort::High | ReasoningEffort::XHigh => "high",
            ReasoningEffort::Max => "max",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn models_are_told_apart_by_family_and_version() {
        for old in [
            "claude-3-7-sonnet-20250219",
            "claude-sonnet-4-20250514",
            "claude-opus-4-5-20251101",
            "claude-haiku-4-5",
            "anthropic/claude-opus-4.1",
            "claude-x",
            "glm-5.3",
        ] {
            assert_eq!(Adaptive::of(old), None, "{old}");
        }
        for (model, xhigh, always) in [
            ("claude-opus-4-6", false, false),
            ("claude-mythos-preview", false, true),
            ("claude-opus-4-7", true, false),
            ("anthropic/claude-opus-4.8", true, false),
            ("us.anthropic.claude-opus-5-20260601-v1:0", true, false),
            ("claude-haiku-5-5", true, false),
            ("claude-sonnet-5-5@20261001", true, true),
            ("claude-opus-5-6[1m]", true, true),
            ("claude-fable-5", true, true),
        ] {
            assert_eq!(
                Adaptive::of(model),
                Some(Adaptive { xhigh, always }),
                "{model}"
            );
        }
    }
}
