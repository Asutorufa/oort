//! `web_search` with `include_images`: real image URLs for the query, from the same backend
//! (Tavily answers them with the web results; the others have an image search of their own).

use serde_json::Value;

use super::{
    SearchBackend, SearchConfig, SearchEndpoints, api_key, clip, failed_with, google_cx, json_of,
    searxng_url, text,
};

/// At most this many images are listed.
pub const MAX_IMAGES: usize = 10;

#[derive(Debug, Clone, PartialEq)]
pub struct ImageHit {
    pub title: String,
    /// The image itself.
    pub image_url: String,
    /// A smaller copy, often served by the search engine (more reliable to embed).
    pub thumbnail_url: Option<String>,
    /// The page the image is on.
    pub page_url: Option<String>,
}

fn web(s: String) -> Option<String> {
    (s.starts_with("https://") || s.starts_with("http://")).then_some(s)
}

fn image(title: String, image: String, thumbnail: String, page: String) -> Option<ImageHit> {
    let image_url = web(image)?;
    Some(ImageHit {
        title: clip(&title, 120),
        image_url,
        thumbnail_url: web(thumbnail),
        page_url: web(page),
    })
}

fn each(v: &Value, f: impl Fn(&Value) -> Option<ImageHit>) -> Vec<ImageHit> {
    let mut out: Vec<ImageHit> = Vec::new();
    for h in v.as_array().into_iter().flatten().filter_map(f) {
        if !out.iter().any(|o| o.image_url == h.image_url) {
            out.push(h);
        }
    }
    out
}

/// Tavily's `images`: URLs, or `{url, description}` objects.
pub fn parse_tavily_images(v: &Value) -> Vec<ImageHit> {
    each(&v["images"], |i| match i {
        Value::String(u) => image(String::new(), u.clone(), String::new(), String::new()),
        _ => image(
            text(i, "description"),
            text(i, "url"),
            String::new(),
            String::new(),
        ),
    })
}

pub fn parse_brave_images(v: &Value) -> Vec<ImageHit> {
    each(&v["results"], |r| {
        image(
            text(r, "title"),
            text(&r["properties"], "url"),
            text(&r["thumbnail"], "src"),
            text(r, "url"),
        )
    })
}

pub fn parse_serper_images(v: &Value) -> Vec<ImageHit> {
    each(&v["images"], |r| {
        image(
            text(r, "title"),
            text(r, "imageUrl"),
            text(r, "thumbnailUrl"),
            text(r, "link"),
        )
    })
}

pub fn parse_searxng_images(v: &Value) -> Vec<ImageHit> {
    each(&v["results"], |r| {
        image(
            text(r, "title"),
            text(r, "img_src"),
            text(r, "thumbnail_src"),
            text(r, "url"),
        )
    })
}

/// Google Custom Search with `searchType=image`: `link` is the image.
pub fn parse_google_images(v: &Value) -> Vec<ImageHit> {
    each(&v["items"], |r| {
        image(
            text(r, "title"),
            text(r, "link"),
            text(&r["image"], "thumbnailLink"),
            text(&r["image"], "contextLink"),
        )
    })
}

/// The image search of every backend but Tavily (whose images come with its web results).
pub(super) async fn search_images(
    http: &reqwest::Client,
    cfg: &SearchConfig,
    endpoints: &SearchEndpoints,
    query: &str,
) -> Result<Vec<ImageHit>, String> {
    let failed = failed_with(cfg);
    let n = MAX_IMAGES.to_string();
    Ok(match cfg.backend {
        SearchBackend::Duckduckgo => {
            return Err(
                "DuckDuckGo has no image search here: set up Brave, Serper, Google Custom \
                 Search, Tavily or SearXNG in Settings → Web search for images"
                    .into(),
            );
        }
        SearchBackend::Tavily => Vec::new(),
        SearchBackend::Brave => parse_brave_images(
            &json_of(
                http.get(&endpoints.brave_images)
                    .query(&[("q", query), ("count", &n)])
                    .header("X-Subscription-Token", api_key(cfg)?)
                    .header("Accept", "application/json")
                    .send()
                    .await
                    .map_err(&failed)?,
                cfg.backend,
            )
            .await?,
        ),
        SearchBackend::Serper => parse_serper_images(
            &json_of(
                http.post(&endpoints.serper_images)
                    .header("X-API-KEY", api_key(cfg)?)
                    .json(&serde_json::json!({ "q": query, "num": MAX_IMAGES }))
                    .send()
                    .await
                    .map_err(&failed)?,
                cfg.backend,
            )
            .await?,
        ),
        SearchBackend::Google => parse_google_images(
            &json_of(
                http.get(&endpoints.google)
                    .query(&[
                        ("key", api_key(cfg)?),
                        ("cx", google_cx(cfg)?),
                        ("q", query),
                        ("num", &n),
                        ("searchType", "image"),
                    ])
                    .send()
                    .await
                    .map_err(&failed)?,
                cfg.backend,
            )
            .await?,
        ),
        SearchBackend::Searxng => parse_searxng_images(
            &json_of(
                http.get(searxng_url(cfg)?)
                    .query(&[("q", query), ("format", "json"), ("categories", "images")])
                    .send()
                    .await
                    .map_err(&failed)?,
                cfg.backend,
            )
            .await?,
        ),
    })
}

/// The `[Images]` section of the result.
pub fn format_images(images: &Result<Vec<ImageHit>, String>) -> String {
    let list = match images {
        Err(e) => return format!("\n\n[Images]\nNo images: {e}"),
        Ok(list) if list.is_empty() => return "\n\n[Images]\nNo images found.".into(),
        Ok(list) => list,
    };
    let mut out = String::from(
        "\n\n[Images] (real URLs: use them as they are for media_cards image_url or view_image)\n",
    );
    for (i, h) in list.iter().enumerate() {
        let title = if h.title.is_empty() {
            "(untitled)"
        } else {
            &h.title
        };
        out.push_str(&format!(
            "\n{}. {title}\n   image_url: {}\n",
            i + 1,
            h.image_url
        ));
        if let Some(t) = &h.thumbnail_url {
            out.push_str(&format!("   thumbnail: {t}\n"));
        }
        if let Some(p) = &h.page_url {
            out.push_str(&format!("   page: {p}\n"));
        }
    }
    out
}
