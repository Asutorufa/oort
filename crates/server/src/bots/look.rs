//! The look of a bot's chats (#309): an accent theme and a chat scene of its own. Unset, a chat
//! looks as the user set the app. Only the web UI reads it, so it also changes running chats.

use serde_json::{Value, json};

use crate::registry::Registry;

/// The accent themes (the web's `THEMES`, `theme/ThemeProvider.tsx`).
pub const ACCENTS: [&str; 4] = ["forest", "observatory", "terracotta", "lunar"];

/// What a chat scene may be besides one of a plugin (the web's `scene/scenes.ts`).
pub const SCENES: [&str; 6] = [
    "off",
    "auto",
    "spring-sakura",
    "summer-water",
    "autumn-leaves",
    "winter-snow",
];

/// In `save_bot`: back to what the user set for the app.
const DEFAULT: &str = "default";

/// Checks a look as it will be saved.
pub fn check(accent: Option<&str>, scene: Option<&str>) -> Result<(), String> {
    accent.map_or(Ok(()), check_accent)?;
    scene.map_or(Ok(()), check_scene)
}

pub fn check_accent(accent: &str) -> Result<(), String> {
    if ACCENTS.contains(&accent) {
        return Ok(());
    }
    Err(format!(
        "unknown accent `{accent}` (expected {})",
        ACCENTS.join(", ")
    ))
}

/// Whether `scene` can be one. That its plugin is on is not asked: the scene comes back with it.
pub fn check_scene(scene: &str) -> Result<(), String> {
    let of_plugin = scene
        .strip_prefix("plugin:")
        .and_then(|s| s.split_once('/'))
        .is_some_and(|(plugin, id)| oort_plugins::valid_id(plugin) && oort_plugins::valid_id(id));
    if of_plugin || SCENES.contains(&scene) {
        return Ok(());
    }
    Err(format!(
        "unknown chat scene `{scene}` (expected {} or plugin:<plugin>/<scene>)",
        SCENES.join(", ")
    ))
}

/// The arguments of `save_bot` for it, to put among its properties.
pub(super) fn properties() -> [(&'static str, Value); 2] {
    let accents: Vec<_> = [DEFAULT].into_iter().chain(ACCENTS).collect();
    [
        (
            "accent",
            json!({ "type": "string", "enum": accents, "description": "Colors of the bot's chats: forest (green), observatory (ink on warm paper), terracotta (red-brown), lunar (black and white); default follows the user's own setting" }),
        ),
        (
            "chat_scene",
            json!({ "type": "string", "description": format!("Animated scene over the bot's chats: {DEFAULT} (follows the user's own setting), off, auto (by season), {}, or plugin:<plugin>/<scene> for one of an active plugin (list_plugins)", SCENES[2..].join(", ")) }),
        ),
    ]
}

/// Reads an argument of `save_bot`: `None` when it is not given, `Some(None)` to unset it.
fn given(args: &Value, key: &str) -> Result<Option<Option<String>>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(
            Some(s.trim().to_string()).filter(|s| !s.is_empty() && s != DEFAULT),
        )),
        Some(_) => Err(format!("`{key}` must be a string")),
    }
}

/// Puts what a `save_bot` call says about the look into `bot`. A scene must be there now: the
/// model can correct a name nobody would find out about otherwise.
pub(super) fn apply(
    reg: &Registry,
    args: &Value,
    bot: &mut oort_agent::BotProfile,
) -> Result<(), String> {
    if let Some(accent) = given(args, "accent")? {
        accent.as_deref().map_or(Ok(()), check_accent)?;
        bot.accent = accent;
    }
    if let Some(scene) = given(args, "chat_scene")? {
        if let Some(s) = &scene
            && !SCENES.contains(&s.as_str())
        {
            let there: Vec<String> = reg
                .plugins
                .chat_scenes()
                .into_iter()
                .map(|(plugin, decl)| format!("plugin:{plugin}/{}", decl.id))
                .collect();
            if !there.contains(s) {
                let known: Vec<&str> = [DEFAULT]
                    .into_iter()
                    .chain(SCENES)
                    .chain(there.iter().map(String::as_str))
                    .collect();
                return Err(format!(
                    "`chat_scene` must be one of {}, not `{s}`",
                    known.join(", ")
                ));
            }
        }
        bot.chat_scene = scene;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_looks_there_can_be_are_taken() {
        for ok in ["off", "auto", "winter-snow", "plugin:oort-rainy-day/rain"] {
            assert!(check_scene(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "rain",
            "plugin:",
            "plugin:a",
            "plugin:a/",
            "plugin:a/b/c",
            "plugin:../x",
            "plugin:A/b",
        ] {
            assert!(check_scene(bad).is_err(), "{bad}");
        }
        assert!(check_accent("lunar").is_ok());
        assert!(check_accent("violet").is_err());
    }
}
