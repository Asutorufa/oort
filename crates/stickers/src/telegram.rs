//! Importing a Telegram sticker set by its link (`t.me/addstickers/<name>`) with the Bot API:
//! `getStickerSet`, then `getFile` and a download per sticker. Telegram's own emoji are kept
//! (they guide the tagging model); everything else is left for tagging.

use std::time::Duration;

use futures_util::{StreamExt, TryStreamExt, stream};
use oort_storage::stickers::{NewSticker, NewStickerPack};
use serde::Deserialize;

use super::pack::{self, MAX_STICKERS};

pub const DEFAULT_API: &str = "https://api.telegram.org";
const PARALLEL_DOWNLOADS: usize = 4;

/// The set name of `https://t.me/addstickers/<name>`, `tg://addstickers?set=<name>` or a bare
/// name.
/// The id an imported Telegram set gets as a pack.
pub fn pack_id(set_name: &str) -> String {
    pack::slug(set_name, true).replace('_', "-")
}

/// The id a sticker of an imported set gets, from its `file_unique_id` (stable across bots).
pub fn sticker_id(file_unique_id: &str) -> String {
    pack::slug(file_unique_id, false)
}

pub fn set_name(input: &str) -> Option<String> {
    let s = input.trim();
    let name = if let Some((_, rest)) = s.split_once("addstickers/") {
        rest
    } else if let Some((_, rest)) = s.split_once("addstickers?set=") {
        rest
    } else {
        s
    };
    let name = name.split(['?', '#', '/']).next().unwrap_or_default();
    (!name.is_empty()
        && name.len() <= 64
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
    .then(|| name.to_string())
}

#[derive(Deserialize)]
struct Reply<T> {
    ok: bool,
    result: Option<T>,
    description: Option<String>,
}

#[derive(Deserialize)]
struct StickerSet {
    name: String,
    title: String,
    stickers: Vec<TgSticker>,
}

#[derive(Deserialize)]
struct TgSticker {
    file_id: String,
    #[serde(default)]
    file_unique_id: String,
    #[serde(default)]
    emoji: Option<String>,
    #[serde(default)]
    is_animated: bool,
    #[serde(default)]
    is_video: bool,
}

#[derive(Deserialize)]
struct TgFile {
    #[serde(default)]
    file_path: Option<String>,
}

/// Errors never carry request URLs: they contain the bot token.
fn http_err(e: reqwest::Error) -> String {
    e.without_url().to_string()
}

async fn call<T: serde::de::DeserializeOwned>(
    client: &reqwest::Client,
    api: &str,
    token: &str,
    method: &str,
    query: &[(&str, &str)],
) -> Result<T, String> {
    let res = client
        .get(format!("{api}/bot{token}/{method}"))
        .query(query)
        .send()
        .await
        .map_err(|e| format!("Telegram {method}: {}", http_err(e)))?;
    let status = res.status();
    let reply: Reply<T> = res
        .json()
        .await
        .map_err(|e| format!("Telegram {method}: HTTP {status}: {}", http_err(e)))?;
    match (reply.ok, reply.result) {
        (true, Some(r)) => Ok(r),
        _ => Err(format!(
            "Telegram {method}: {}",
            reply
                .description
                .unwrap_or_else(|| format!("HTTP {status}"))
        )),
    }
}

/// Downloads a whole set as a pack.
pub async fn fetch(api: &str, token: &str, name: &str) -> Result<NewStickerPack, String> {
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(http_err)?;
    let set: StickerSet = call(&client, api, token, "getStickerSet", &[("name", name)]).await?;
    if set.stickers.is_empty() {
        return Err(format!("the sticker set `{name}` is empty"));
    }
    if set.stickers.len() > MAX_STICKERS {
        return Err(format!("a pack holds at most {MAX_STICKERS} stickers"));
    }
    let ids: Vec<String> = set.stickers.iter().map(|s| s.file_id.clone()).collect();
    let downloads = ids.into_iter().enumerate().map(|(i, file_id)| {
        let client = client.clone();
        let (api, token) = (api.to_string(), token.to_string());
        async move {
            let (api, token) = (api.as_str(), token.as_str());
            let file: TgFile = call(
                &client,
                api,
                token,
                "getFile",
                &[("file_id", file_id.as_str())],
            )
            .await?;
            let path = file
                .file_path
                .ok_or_else(|| format!("Telegram has no file for sticker {}", i + 1))?;
            let res = client
                .get(format!("{api}/file/bot{token}/{path}"))
                .send()
                .await
                .and_then(reqwest::Response::error_for_status)
                .map_err(|e| format!("downloading sticker {}: {}", i + 1, http_err(e)))?;
            if res
                .content_length()
                .is_some_and(|l| l > pack::MAX_FILE_BYTES as u64)
            {
                return Err(format!("sticker {} is too large", i + 1));
            }
            let bytes = res
                .bytes()
                .await
                .map_err(|e| format!("downloading sticker {}: {}", i + 1, http_err(e)))?;
            Ok::<_, String>((i, bytes.to_vec()))
        }
    });
    let mut files: Vec<(usize, Vec<u8>)> = stream::iter(downloads)
        .buffer_unordered(PARALLEL_DOWNLOADS)
        .try_collect()
        .await?;
    files.sort_by_key(|(i, _)| *i);

    let mut stickers = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for (i, bytes) in files {
        let s = &set.stickers[i];
        let expected = if s.is_animated {
            "tgs"
        } else if s.is_video {
            "webm"
        } else {
            "webp"
        };
        let format = pack::validate(&format!("sticker {}.{expected}", i + 1), &bytes)?;
        let mut id = sticker_id(&s.file_unique_id);
        if id.is_empty() || !seen.insert(id.clone()) {
            id = format!("s{:03}", i + 1);
            seen.insert(id.clone());
        }
        stickers.push(NewSticker {
            file: format!("{id}.{format}"),
            id,
            format: format.into(),
            emoji: s.emoji.clone().unwrap_or_default(),
            bytes: Some(bytes),
            ..Default::default()
        });
    }
    let mut id = pack_id(&set.name);
    if id.is_empty() {
        id = format!("telegram-{}", crate::now_ms());
    }
    Ok(NewStickerPack {
        id,
        name: set.title,
        version: "1".into(),
        builtin: false,
        telegram_set: Some(set.name),
        stickers,
    })
}

#[cfg(test)]
mod tests {
    use super::set_name;

    #[test]
    fn set_names_from_links() {
        assert_eq!(
            set_name("https://t.me/addstickers/CatMemes").as_deref(),
            Some("CatMemes")
        );
        assert_eq!(
            set_name("t.me/addstickers/Cat_Memes?x=1").as_deref(),
            Some("Cat_Memes")
        );
        assert_eq!(set_name("tg://addstickers?set=Abc").as_deref(), Some("Abc"));
        assert_eq!(set_name("Plain_Name").as_deref(), Some("Plain_Name"));
        assert_eq!(set_name("https://evil.example/../x"), None);
        assert_eq!(set_name(""), None);
    }
}
