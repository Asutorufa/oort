//! Which thinking levels a model takes (`reasoning_options`).

use serde::Deserialize;

/// A thinking level as models.dev and the vendors name them, weakest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Level {
    Minimal,
    Low,
    Medium,
    High,
    XHigh,
    Max,
}

impl Level {
    pub const ALL: [Self; 6] = [
        Self::Minimal,
        Self::Low,
        Self::Medium,
        Self::High,
        Self::XHigh,
        Self::Max,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Minimal => "minimal",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::XHigh => "xhigh",
            Self::Max => "max",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|l| l.as_str() == s)
    }
}

/// One entry of `reasoning_options`. Values are kept loose: a new one must not make the model
/// unreadable.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ReasoningOption {
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub values: Vec<serde_json::Value>,
}

/// What a model lets a request choose.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ThinkingSupport {
    /// Whether it thinks at all.
    pub thinks: bool,
    /// Weakest first; empty when there is nothing to choose.
    pub levels: Vec<Level>,
    /// Takes `none` as a level.
    pub none: bool,
    /// Can be told not to think by a switch of its own.
    pub toggle: bool,
}

impl ThinkingSupport {
    pub(crate) fn of(options: &[ReasoningOption]) -> Self {
        let mut out = Self {
            thinks: true,
            ..Self::default()
        };
        for option in options {
            match option.kind.as_str() {
                "toggle" => out.toggle = true,
                "effort" => {
                    for value in option.values.iter().filter_map(|v| v.as_str()) {
                        out.none |= value == "none";
                        out.levels.extend(Level::parse(value));
                    }
                }
                _ => {}
            }
        }
        out.levels.sort_unstable();
        out.levels.dedup();
        out
    }
}
