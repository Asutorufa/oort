//! The look of a bot's chats (#309): an accent theme and a chat scene. Unset, a chat looks as the
//! user set the app. Only the web UI reads it, so it also changes running chats.
//!
//! Every bot has a scene of its `own`: the web UI makes it of the bot's avatar, until the bot
//! writes a page itself (`save_bot`'s `scene_html`). Whether it is used is the user's choice.

use axum::extract::{Path, State};
use axum::response::Response;
use serde_json::{Value, json};

use crate::api::ApiError;
use crate::registry::Registry;
use crate::routes::AppState;

/// The accent themes (the web's `THEMES`, `theme/ThemeProvider.tsx`).
pub const ACCENTS: [&str; 5] = ["forest", "observatory", "terracotta", "lunar", "native"];

/// What a chat scene may be besides one of a plugin (the web's `scene/scenes.ts`).
pub const SCENES: [&str; 7] = [
    "off",
    "auto",
    "own",
    "spring-sakura",
    "summer-water",
    "autumn-leaves",
    "winter-snow",
];

/// Largest page of a scene a bot makes.
pub const MAX_PAGE: usize = 128 * 1024;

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

pub fn check_page(html: &str) -> Result<(), String> {
    if html.len() > MAX_PAGE {
        return Err(format!(
            "scene_html is too large ({} bytes; at most {MAX_PAGE})",
            html.len()
        ));
    }
    if !html.contains("<script") {
        return Err("scene_html must be an HTML page with an inline <script>".into());
    }
    Ok(())
}

/// `GET /api/presets/{id}/scene`: the page a bot made, confined like a plugin's.
pub(crate) async fn scene(
    State(m): State<AppState>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let bot = m.registry().config.get_preset(&id).await?.bot;
    let html = bot
        .scene_html
        .ok_or_else(|| ApiError::NotFound(format!("scene of bot `{id}`")))?;
    Ok(crate::plugins::api::scene_page(&html))
}

/// The arguments of `save_bot` for it, to put among its properties.
pub(super) fn properties() -> [(&'static str, Value); 3] {
    let accents: Vec<_> = [DEFAULT].into_iter().chain(ACCENTS).collect();
    [
        (
            "accent",
            json!({ "type": "string", "enum": accents, "description": "Colors of the bot's chats: forest (green), observatory (ink on warm paper), terracotta (red-brown), lunar (black and white), native (green on neutral gray, like a desktop app); default follows the user's own setting" }),
        ),
        (
            "chat_scene",
            json!({ "type": "string", "description": format!("Animated scene over the bot's chats: {DEFAULT} (follows the user's own setting), off, auto (by season), own (the bot's own: its avatar living on the composer, or its scene_html), {}, or plugin:<plugin>/<scene> for one of an active plugin (list_plugins)", SCENES[3..].join(", ")) }),
        ),
        (
            "scene_html",
            json!({ "type": "string", "description": "A scene the bot makes for itself: one HTML page as save_plugin says of a chat scene, whose `layout` also has bot: {name, face (emoji or letter), image? (an ImageBitmap for drawImage)}. It replaces the bot's own scene and turns it on. An empty string goes back to the one every bot has. Make it fit the bot's character, light, and mostly see-through: the chat is read below it" }),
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
    match args.get("scene_html") {
        None | Some(Value::Null) => {}
        Some(Value::String(html)) if html.trim().is_empty() => bot.scene_html = None,
        Some(Value::String(html)) => {
            check_page(html)?;
            bot.scene_html = Some(html.clone());
            // Made to be seen, unless the call says otherwise.
            if given(args, "chat_scene")?.is_none() {
                bot.chat_scene = Some("own".into());
            }
        }
        Some(_) => return Err("`scene_html` must be a string".into()),
    }
    Ok(())
}

/// Leaves a scene's page out of what `get_bot` says, unless it was asked for.
pub(super) fn summarize_page(bot: &mut Value) {
    let Some(html) = bot.get("scene_html").and_then(Value::as_str) else {
        return;
    };
    let note = format!(
        "[{} bytes; call get_bot with include_scene: true to read it]",
        html.len()
    );
    bot["scene_html"] = note.into();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_looks_there_can_be_are_taken() {
        for ok in [
            "off",
            "auto",
            "own",
            "winter-snow",
            "plugin:oort-rainy-day/rain",
        ] {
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
        assert!(check_accent("lunar").is_ok() && check_accent("native").is_ok());
        assert!(check_accent("violet").is_err());
        assert!(check_page("<script>1</script>").is_ok());
        assert!(check_page("rain, please").is_err());
        assert!(check_page(&format!("<script>{}</script>", "x".repeat(MAX_PAGE))).is_err());
    }
}
