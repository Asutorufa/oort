//! `media_cards`: image, title and description cards (characters, places, products, picks).
//! Images and links are only ever real addresses: http(s), or an attachment of the session.

use serde_json::Value;

use super::{Check, arr, text_of};

pub(super) const MAX_ITEMS: usize = 24;
const LAYOUTS: [&str; 2] = ["list", "grid"];
const MAX_TEXT: usize = 2_000;

fn web_url(s: &str) -> bool {
    let lower = s.trim_start().to_ascii_lowercase();
    (lower.starts_with("https://") || lower.starts_with("http://"))
        && url::Url::parse(s.trim()).is_ok_and(|u| u.host_str().is_some())
}

/// An image the browser may load: a web address or one of Oort's own attachments.
fn image_url(s: &str) -> bool {
    web_url(s) || (s.starts_with("/api/attachments/") && !s.contains("..") && !s.contains("//"))
}

pub(super) fn media_cards(data: &Value, at: &str) -> Check {
    if let Some(layout) = data.get("layout").filter(|l| !l.is_null())
        && !layout.as_str().is_some_and(|l| LAYOUTS.contains(&l))
    {
        return Err(format!("`{at}.layout` must be \"list\" or \"grid\""));
    }
    let items = arr(data, at, "items")?;
    if items.is_empty() || items.len() > MAX_ITEMS {
        return Err(format!("`{at}.items` must have 1 to {MAX_ITEMS} entries"));
    }
    for (i, it) in items.iter().enumerate() {
        let what = format!("items[{i}]");
        if !it.is_object() {
            return Err(format!("{what} must be an object with `title`"));
        }
        if text_of(it, "title").is_none() {
            return Err(format!("{what} needs a non-empty `title`"));
        }
        for key in ["title", "subtitle", "description", "badge"] {
            match it.get(key) {
                None | Some(Value::Null) => {}
                Some(Value::String(s)) if s.len() <= MAX_TEXT => {}
                Some(Value::String(_)) => {
                    return Err(format!("{what}.{key} is too long (max {MAX_TEXT} bytes)"));
                }
                Some(_) => return Err(format!("{what}.{key} must be a string")),
            }
        }
        if let Some(v) = it.get("image_url").filter(|v| !v.is_null())
            && !v.as_str().is_some_and(image_url)
        {
            return Err(format!(
                "{what}.image_url must be an http(s) address or /api/attachments/…; use a \
                     real image URL (from web_search with include_images, or an attachment), \
                     never a guessed one"
            ));
        }
        if let Some(v) = it.get("url").filter(|v| !v.is_null())
            && !v.as_str().is_some_and(web_url)
        {
            return Err(format!("{what}.url must be an http(s) address"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::validate;

    fn cards(data: serde_json::Value) -> Result<(), String> {
        validate(&json!({ "widget_type": "media_cards", "data": data })).map(|_| ())
    }

    #[test]
    fn media_cards_take_real_addresses_only() {
        let item = json!({
            "title": "Kyoto",
            "subtitle": "City",
            "description": "Temples and gardens.",
            "image_url": "https://upload.wikimedia.org/k.jpg",
            "url": "https://en.wikipedia.org/wiki/Kyoto",
            "badge": "Top pick"
        });
        assert!(cards(json!({ "items": [item.clone()] })).is_ok());
        assert!(cards(json!({ "layout": "grid", "items": [{ "title": "A", "image_url": "/api/attachments/abc" }] })).is_ok());

        let bad = [
            (json!({ "items": [] }), "1 to 24"),
            (json!({}), "`data.items` must be an array"),
            (
                json!({ "layout": "masonry", "items": [item.clone()] }),
                "\"list\" or \"grid\"",
            ),
            (
                json!({ "items": [{ "description": "no title" }] }),
                "needs a non-empty `title`",
            ),
            (
                json!({ "items": [{ "title": "x", "image_url": "javascript:alert(1)" }] }),
                "never a guessed one",
            ),
            (
                json!({ "items": [{ "title": "x", "image_url": "data:image/png;base64,AA" }] }),
                "image_url",
            ),
            (
                json!({ "items": [{ "title": "x", "image_url": "/api/attachments/../secrets" }] }),
                "image_url",
            ),
            (
                json!({ "items": [{ "title": "x", "url": "javascript:alert(1)" }] }),
                "url must be an http(s)",
            ),
            (
                json!({ "items": [{ "title": "x", "url": "/api/attachments/a" }] }),
                "url must be an http(s)",
            ),
            (
                json!({ "items": [{ "title": "x", "badge": 3 }] }),
                "badge must be a string",
            ),
        ];
        for (data, msg) in bad {
            let e = cards(data.clone()).unwrap_err();
            assert!(e.contains(msg), "{data}: {e}");
        }
        let many: Vec<_> = (0..25)
            .map(|i| json!({ "title": format!("t{i}") }))
            .collect();
        assert!(cards(json!({ "items": many })).is_err());

        // Nested in a panel too.
        let tabs = json!({ "widget_type": "tabs", "data": { "panels": [
            { "label": "A", "blocks": [{ "type": "media_cards", "data": { "items": [item] } }] },
            { "label": "B", "blocks": [{ "type": "media_cards", "data": { "items": [{ "title": "y", "image_url": "javascript:x" }] } }] }
        ] } });
        let e = validate(&tabs).unwrap_err();
        assert!(e.contains("image_url"), "{e}");
    }
}
