//! The look of a shared page: the web client's own stylesheets, so that a shared chat looks like
//! the chat. A page carries what it needs of them, for the theme it was shared in.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::LazyLock;

use serde::{Deserialize, Serialize};

const TOKENS: &str = include_str!("../../../web/src/theme/tokens.css");
const MESSAGE: &str = include_str!("../../../web/src/styles/message.css");
const TIMELINE: &str = include_str!("../../../web/src/styles/tool-timeline.css");

/// Defines a setting of the web client whose names are the same in Rust, JSON and CSS.
macro_rules! setting {
    ($(#[$doc:meta])* $name:ident { $first:ident = $first_str:literal $(, $rest:ident = $rest_str:literal)* }) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all = "lowercase")]
        pub enum $name {
            #[default]
            $first,
            $($rest),*
        }

        impl $name {
            pub fn as_str(self) -> &'static str {
                match self {
                    Self::$first => $first_str,
                    $(Self::$rest => $rest_str),*
                }
            }
        }
    };
}

setting!(Mode { Light = "light", Dark = "dark" });
setting!(
    /// Accent preset (Settings → General & appearance).
    Theme { Forest = "forest", Observatory = "observatory", Terracotta = "terracotta", Lunar = "lunar", Native = "native" }
);
setting!(
    /// Tone of the surfaces in light mode.
    Surface { Tinted = "tinted", Mist = "mist", Crisp = "crisp" }
);
setting!(
    /// Language of the interface: it chooses the fonts of CJK text.
    Lang { En = "en", Ja = "ja", Ko = "ko" }
);

/// The appearance the person who shares has chosen in the web client.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Look {
    pub mode: Mode,
    pub theme: Theme,
    pub surface: Surface,
    pub lang: Lang,
}

impl Look {
    /// What the client puts on `<html>`, except for the language.
    pub(crate) fn attributes(&self) -> String {
        format!(
            "data-theme=\"{}\" data-mode=\"{}\" data-surface=\"{}\"",
            self.theme.as_str(),
            self.mode.as_str(),
            self.surface.as_str()
        )
    }

    /// Every design token as this look has it.
    fn tokens(&self) -> BTreeMap<&'static str, &'static str> {
        let mut rules: Vec<(usize, &str)> = TOKEN_RULES
            .iter()
            .filter_map(|(selectors, body)| {
                let weights = split_top(selectors).filter_map(|s| self.weight(s).ok()?);
                Some((weights.max()?, body.as_str()))
            })
            .collect();
        // The cascade: the more specific rule wins, of equal ones the later.
        rules.sort_by_key(|(weight, _)| *weight);
        rules
            .iter()
            .flat_map(|(_, body)| body.split(';'))
            .filter_map(|d| d.split_once(':'))
            .map(|(name, value)| (name.trim(), value.trim()))
            .collect()
    }

    /// The design tokens as declarations.
    pub(crate) fn variables(&self) -> String {
        self.tokens()
            .iter()
            .filter(|(name, _)| !name.starts_with("--swatch-"))
            .fold(String::new(), |mut out, (name, value)| {
                let _ = write!(out, "{name}:{value};");
                out
            })
    }

    /// The variables a canvas is written against (`readThemeTokens` in the web client).
    pub(crate) fn canvas_variables(&self) -> String {
        const NAMES: [(&str, &str); 10] = [
            ("--bg", "--bg-canvas"),
            ("--surface", "--bg-surface"),
            ("--text", "--text-primary"),
            ("--text-secondary", "--text-secondary"),
            ("--text-muted", "--text-muted"),
            ("--border", "--border-default"),
            ("--accent", "--accent"),
            ("--ok", "--ok"),
            ("--warn", "--warn"),
            ("--danger", "--danger"),
        ];
        let tokens = self.tokens();
        let mut out = String::new();
        for (name, token) in NAMES {
            let _ = write!(
                out,
                "{name}:{};",
                tokens.get(token).copied().unwrap_or_default()
            );
        }
        let _ = write!(out, "color-scheme:{};", self.mode.as_str());
        out
    }

    /// How specific a selector of `tokens.css` is if it matches `<html>` with this look.
    /// `Err` for one this cannot read.
    fn weight(&self, selector: &str) -> Result<Option<usize>, ()> {
        let mut rest = selector.trim();
        let mut weight = 0;
        let mut matches = true;
        while !rest.is_empty() {
            if let Some(r) = rest.strip_prefix(":root") {
                rest = r;
            } else if let Some(r) = rest.strip_prefix(":not(") {
                let (inner, r) = r.split_once(')').ok_or(())?;
                for s in split_top(inner) {
                    matches &= self.weight(s)?.is_none();
                }
                rest = r;
            } else if let Some(r) = rest.strip_prefix('[') {
                let (inner, r) = r.split_once(']').ok_or(())?;
                let (name, value) = match inner.split_once('=') {
                    Some((n, v)) => (n, Some(v.trim_matches('"'))),
                    None => (inner, None),
                };
                let own = match name {
                    "data-mode" => self.mode.as_str(),
                    "data-theme" => self.theme.as_str(),
                    "data-surface" => self.surface.as_str(),
                    _ => return Err(()),
                };
                matches &= value.is_none_or(|v| v == own);
                rest = r;
            } else if rest.starts_with(' ') {
                // Something inside the page (the chat of a bot in the app), so never `<html>`.
                return Ok(None);
            } else {
                return Err(());
            }
            weight += 1;
        }
        Ok(matches.then_some(weight))
    }
}

/// `a, b:not(c, d)` → `a`, `b:not(c, d)`.
fn split_top(selectors: &str) -> impl Iterator<Item = &str> {
    let mut depth = 0;
    selectors.split(move |c| {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
        c == ',' && depth == 0
    })
}

static TOKEN_RULES: LazyLock<Vec<(String, String)>> = LazyLock::new(|| {
    small(TOKENS)
        .split('}')
        .filter_map(|rule| rule.split_once('{'))
        .map(|(selectors, body)| (selectors.trim().to_string(), body.trim().to_string()))
        .collect()
});

/// Without comments and line breaks.
fn small(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some((before, after)) = rest.split_once("/*") {
        out.push_str(before);
        rest = after.split_once("*/").map_or("", |(_, r)| r);
    }
    out.push_str(rest);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Text, bubbles, Markdown and code.
pub(crate) fn message_css() -> &'static str {
    static CSS: LazyLock<String> = LazyLock::new(|| small(MESSAGE));
    &CSS
}

/// Rows of tool calls and reasoning.
pub(crate) fn timeline_css() -> &'static str {
    static CSS: LazyLock<String> = LazyLock::new(|| small(TIMELINE));
    &CSS
}

/// What a page without the app does differently: nothing scrolls inside of it, and what is folded
/// is a `<details>`.
pub(crate) const PAGE_CSS: &str = ".mermaid-stage{max-height:none}\
.mermaid-stage img{display:block;margin:auto;max-width:100%;height:auto}\
.think-viewport,.tl-out,.tl-panel pre.tl-out{max-height:none;overflow:visible}\
.markdown img{max-width:100%;height:auto}\
details>summary{list-style:none}details>summary::-webkit-details-marker{display:none}\
details[open]>summary .tl-chev{transform:rotate(90deg)}";

#[cfg(test)]
mod tests {
    use super::*;

    fn look(mode: Mode, theme: Theme, surface: Surface) -> Look {
        Look {
            mode,
            theme,
            surface,
            ..Look::default()
        }
    }

    #[test]
    fn every_rule_of_the_tokens_is_understood() {
        assert!(TOKEN_RULES.len() > 10 && !small(TOKENS).contains('@'));
        for s in TOKEN_RULES.iter().flat_map(|(s, _)| split_top(s)) {
            assert!(Look::default().weight(s).is_ok(), "cannot read `{s}`");
        }
    }

    #[test]
    fn tokens_follow_the_cascade_of_the_app() {
        use {Mode::*, Surface::*, Theme::*};
        let value = |l: Look, name: &str| l.tokens()[name];
        for (l, bubble, accent) in [
            (look(Light, Forest, Tinted), "#E9F0EC", "#2F6B52"),
            (look(Light, Terracotta, Tinted), "#F3EAE5", "#C2593E"),
            (look(Light, Terracotta, Crisp), "#F2F4F7", "#C2593E"),
            (look(Light, Observatory, Mist), "#EBF1F8", "#1C1B18"),
            (look(Dark, Forest, Crisp), "#232327", "#5FA987"),
            (look(Dark, Observatory, Tinted), "#262420", "#EAE4D6"),
            (look(Light, Native, Tinted), "#F1F1F3", "#1D1D20"),
            (look(Light, Native, Crisp), "#F1F1F3", "#1D1D20"),
            (look(Light, Native, Mist), "#F1F1F3", "#1D1D20"),
            (look(Dark, Native, Tinted), "#2D2D2F", "#EDEDEF"),
        ] {
            assert_eq!(value(l, "--bg-user-bubble"), bubble, "{l:?}");
            assert_eq!(value(l, "--accent"), accent, "{l:?}");
        }
        let dark = look(Dark, Lunar, Tinted).canvas_variables();
        assert!(
            dark.starts_with("--bg:#141416;") && dark.contains("--accent:#F4F4F5;"),
            "{dark}"
        );
        assert!(dark.ends_with("color-scheme:dark;") && !dark.contains("var("));
    }

    #[test]
    fn stylesheets_are_complete_and_stay_inside_a_style_element() {
        for css in [message_css(), timeline_css()] {
            assert!(!css.contains("/*") && !css.contains('<') && !css.contains("url("));
            assert_eq!(css.matches('{').count(), css.matches('}').count());
        }
        for class in [
            ".bubble.user",
            ".row-assistant",
            ".markdown th",
            ".code-head",
            ".hljs-keyword",
        ] {
            assert!(message_css().contains(class), "{class}");
        }
    }
}
