//! How a Claude model is told to think: with an effort level from 4.6 on, with a token budget
//! before (<https://platform.claude.com/docs/en/build-with-claude/thinking/reference/configuration>).

use crate::vendor::model_name;

/// `opus-5-6` of `us.anthropic.claude-opus-5-6-v1:0` or `anthropic/claude-opus-5.6`.
fn after_claude(name: &str) -> Option<&str> {
    Some(&name[name.find("claude-")? + "claude-".len()..])
}

fn is_claude(model: &str) -> bool {
    after_claude(&model_name(model)).is_some()
}

/// Takes `thinking: adaptive` and `output_config.effort`; those after 4.6 answer HTTP 400 to a
/// budget. The models that need one are a closed set, so any other Claude is taken for a new one.
pub(super) fn is_adaptive(model: &str) -> bool {
    let name = model_name(model);
    let Some(rest) = after_claude(&name) else {
        return false;
    };
    let mut parts = rest.split(['-', '.', '@', ':', '[']);
    let family = parts.next().unwrap_or_default();
    // `claude-3-7-sonnet`, `claude-2.1`, `claude-instant-1`.
    if family.parse::<u32>().is_ok() || family == "instant" {
        return false;
    }
    // Two digits at most: what follows may be a date.
    let mut number = || parts.next().filter(|p| p.len() <= 2)?.parse::<u32>().ok();
    match (number(), number()) {
        (Some(major), minor) => (major, minor.unwrap_or(0)) >= (4, 6),
        (None, _) => true,
    }
}

/// One of the closed set that is given a token budget. All of them can be told not to think.
pub(crate) fn takes_budget(model: &str) -> bool {
    is_claude(model) && !is_adaptive(model)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_old_models_take_a_budget() {
        for old in [
            "claude-2.1",
            "claude-instant-1",
            "claude-3-7-sonnet-20250219",
            "claude-sonnet-4-20250514",
            "claude-opus-4-5-20251101",
            "claude-haiku-4-5",
            "anthropic/claude-opus-4.1",
        ] {
            assert!(takes_budget(old), "{old}");
        }
        for new in [
            "claude-opus-4-6",
            "claude-mythos-preview",
            "anthropic/claude-opus-4.8",
            "us.anthropic.claude-opus-5-20260601-v1:0",
            "claude-sonnet-5-5@20261001",
            "claude-opus-5-6[1m]",
            "claude-fable-7",
            "claude-x",
        ] {
            assert!(is_adaptive(new), "{new}");
        }
        assert!(!takes_budget("glm-5.3") && !is_adaptive("glm-5.3"));
    }
}
