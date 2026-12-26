//! `[[chat_scenes]]`: animated scenes over the chat (#309).

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::valid_id;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatSceneDecl {
    /// Identifier within this plugin (`[a-z0-9-]`).
    pub id: String,
    /// Shown in Settings.
    pub name: String,
    /// A static HTML file of the plugin.
    pub entry: String,
    /// `MM-DD..MM-DD`, when "Auto" shows it: both days included, also over New Year. Without
    /// one it only shows when it is chosen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<String>,
}

pub(crate) fn validate(scenes: &[ChatSceneDecl]) -> Result<(), String> {
    let mut ids = BTreeSet::new();
    for s in scenes {
        if !valid_id(&s.id) {
            return Err(format!(
                "invalid chat scene id `{}` (1-64 lowercase letters, digits and -)",
                s.id
            ));
        }
        if !ids.insert(&s.id) {
            return Err(format!("chat scene `{}` is declared twice", s.id));
        }
        if s.name.trim().is_empty() {
            return Err(format!("chat scene `{}` needs a `name`", s.id));
        }
        if !s.entry.ends_with(".html") {
            return Err(format!("chat scene `{}` is not an .html file", s.entry));
        }
        if let Some(schedule) = &s.schedule
            && !valid_schedule(schedule)
        {
            return Err(format!(
                "chat scene `{}`: `schedule` must be `MM-DD..MM-DD`, not `{schedule}`",
                s.id
            ));
        }
    }
    Ok(())
}

/// The web UI reads it (`scene/scenes.ts`), by the calendar of the device.
fn valid_schedule(text: &str) -> bool {
    text.split_once("..")
        .is_some_and(|(from, to)| valid_day(from) && valid_day(to))
}

/// `MM-DD`, February 29 included.
fn valid_day(text: &str) -> bool {
    const DAYS: [u8; 12] = [31, 29, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let two = |s: &str| {
        (s.len() == 2 && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse::<u8>().ok())
            .flatten()
    };
    let Some((month, day)) = text.split_once('-') else {
        return false;
    };
    let (Some(month @ 1..=12), Some(day)) = (two(month), two(day)) else {
        return false;
    };
    (1..=DAYS[usize::from(month) - 1]).contains(&day)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Manifest, PluginError};

    fn with(scenes: &str) -> Result<Manifest, PluginError> {
        Manifest::parse(&format!(
            "[plugin]\nid = \"p\"\nname = \"P\"\nversion = \"1\"\n{scenes}"
        ))
    }

    fn scene(extra: &str) -> String {
        format!("[[chat_scenes]]\nid = \"rain\"\nname = \"Rain\"\nentry = \"rain.html\"\n{extra}")
    }

    #[test]
    fn scenes_are_read_and_are_not_commands() {
        let m = with(&scene("schedule = \"12-15..01-10\"\n")).unwrap();
        assert_eq!(m.chat_scenes[0].schedule.as_deref(), Some("12-15..01-10"));
        assert!(m.commands().is_empty());
        assert_eq!(with(&scene("")).unwrap().chat_scenes[0].schedule, None);
        assert!(with("").unwrap().chat_scenes.is_empty());
    }

    #[test]
    fn bad_scenes_are_explained() {
        let twice = format!("{}{}", scene(""), scene(""));
        for (toml, why) in [
            (twice.as_str(), "declared twice"),
            (&scene("").replace("\"rain\"", "\"Rain/1\""), "invalid"),
            (&scene("").replace("\"Rain\"", "\" \""), "`name`"),
            (&scene("").replace("rain.html", "rain.js"), ".html"),
            (&scene("color = 1\n"), "unknown field"),
            (&scene("schedule = \"june\"\n"), "MM-DD..MM-DD"),
        ] {
            let e = with(toml).unwrap_err().to_string();
            assert!(e.contains(why), "{toml}: {e}");
        }
    }

    #[test]
    fn schedules() {
        for ok in ["12-15..01-10", "02-29..02-29", "01-01..12-31"] {
            assert!(valid_schedule(ok), "{ok}");
        }
        for bad in [
            "",
            "12-15",
            "12-15..",
            "13-01..01-10",
            "00-01..01-10",
            "02-30..03-01",
            "04-31..05-01",
            "06-00..06-10",
            "1-1..2-2",
            "+1-01..02-02",
            "12-15..01-10..02-01",
        ] {
            assert!(!valid_schedule(bad), "{bad}");
        }
    }
}
