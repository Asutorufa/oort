//! `web_search` (#262): a search any model can use, whatever its provider offers. Backends:
//! DuckDuckGo (no key, the fallback), Tavily, Brave, a self-hosted SearXNG, and Google results
//! through Serper.dev or the Google Custom Search JSON API. The settings are
//! the application's ([`WebSearchSource`]), read at every call; results come back in one short
//! format, ready for `web_fetch` / `view_image`.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use oort_agent::{LocalTool, ToolContext, ToolError, ToolOutput};
use serde_json::{Value, json};

use super::{html, str_arg, tool_def};

pub const WEB_SEARCH: &str = "web_search";
const DEFAULT_RESULTS: usize = 5;
const MAX_RESULTS: usize = 10;
const SNIPPET_CHARS: usize = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchBackend {
    Duckduckgo,
    Tavily,
    Brave,
    Searxng,
    /// Google results through Serper.dev.
    Serper,
    /// The Google Custom Search JSON API (an API key and a Search Engine ID, `cx`).
    Google,
}

impl SearchBackend {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Duckduckgo => "duckduckgo",
            Self::Tavily => "tavily",
            Self::Brave => "brave",
            Self::Searxng => "searxng",
            Self::Serper => "serper",
            Self::Google => "google",
        }
    }
}

/// A backend ready to be asked: its key resolved, its URL checked.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchConfig {
    pub backend: SearchBackend,
    pub api_key: Option<String>,
    /// SearXNG's base URL (the only host a SearXNG search ever goes to).
    pub base_url: Option<String>,
    /// Google Custom Search's Search Engine ID (`cx`).
    pub search_engine_id: Option<String>,
}

/// Where the settings come from. `Err` says why there is no search (turned off, a missing key)
/// in words for the model.
#[async_trait]
pub trait WebSearchSource: Send + Sync {
    async fn config(&self) -> Result<SearchConfig, String>;
}

/// The public endpoints (tests point them elsewhere).
#[derive(Debug, Clone)]
pub struct SearchEndpoints {
    pub duckduckgo: String,
    pub tavily: String,
    pub brave: String,
    pub serper: String,
    pub google: String,
    pub brave_images: String,
    pub serper_images: String,
}

impl Default for SearchEndpoints {
    fn default() -> Self {
        Self {
            duckduckgo: "https://html.duckduckgo.com/html/".into(),
            tavily: "https://api.tavily.com/search".into(),
            brave: "https://api.search.brave.com/res/v1/web/search".into(),
            serper: "https://google.serper.dev/search".into(),
            google: "https://www.googleapis.com/customsearch/v1".into(),
            brave_images: "https://api.search.brave.com/res/v1/images/search".into(),
            serper_images: "https://google.serper.dev/images".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SearchHit {
    pub title: String,
    pub url: String,
    pub snippet: String,
}

pub struct WebSearch {
    pub source: Arc<dyn WebSearchSource>,
    pub endpoints: SearchEndpoints,
    pub timeout: Duration,
}

impl WebSearch {
    pub fn new(source: Arc<dyn WebSearchSource>) -> Self {
        Self {
            source,
            endpoints: SearchEndpoints::default(),
            timeout: Duration::from_secs(20),
        }
    }
}

tool_def!(WebSearch, "web_search", true,
"Search the web and get the top results (title, URL, snippet). Read a result with web_fetch; an image URL can be viewed with view_image. Use specific queries; search again with other words when the results miss. With include_images, an [Images] section lists real image URLs (for media_cards or view_image): use only those, never guessed ones.",
{
    "type": "object",
    "properties": {
        "query": { "type": "string", "description": "What to search for" },
        "max_results": { "type": "integer", "minimum": 1, "maximum": 10, "description": "How many results (default 5, at most 10)" },
        "include_images": { "type": "boolean", "description": "Also find images for the query (default false)" }
    },
    "required": ["query"]
});

#[async_trait]
impl LocalTool for WebSearch {
    async fn run(&self, args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let query = str_arg(&args, "query")?.trim();
        if query.is_empty() {
            return Err(ToolError::InvalidArguments(
                "`query` must not be empty".into(),
            ));
        }
        let n = args
            .get("max_results")
            .and_then(Value::as_u64)
            .map_or(DEFAULT_RESULTS, |n| (n as usize).clamp(1, MAX_RESULTS));
        let with_images = args
            .get("include_images")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let cfg = self.source.config().await.map_err(ToolError::Failed)?;
        let found = search_all(&cfg, &self.endpoints, self.timeout, query, n, with_images)
            .await
            .map_err(ToolError::Failed)?;
        let mut out = format_hits(query, cfg.backend, &found.hits);
        if let Some(images) = &found.images {
            out.push_str(&images::format_images(images));
        }
        Ok(ToolOutput::ok(out))
    }
}

/// Runs one search (also the settings page's connection test).
pub async fn search(
    cfg: &SearchConfig,
    endpoints: &SearchEndpoints,
    timeout: Duration,
    query: &str,
    n: usize,
) -> Result<Vec<SearchHit>, String> {
    Ok(search_all(cfg, endpoints, timeout, query, n, false)
        .await?
        .hits)
}

/// Web results, and with `images` the images found for the query (or why there are none: a
/// failed image search does not fail the web results).
pub struct SearchResults {
    pub hits: Vec<SearchHit>,
    pub images: Option<Result<Vec<ImageHit>, String>>,
}

pub async fn search_all(
    cfg: &SearchConfig,
    endpoints: &SearchEndpoints,
    timeout: Duration,
    query: &str,
    n: usize,
    images: bool,
) -> Result<SearchResults, String> {
    let http = reqwest::Client::builder()
        .timeout(timeout)
        // A result page never sends us elsewhere (SearXNG stays on its configured host).
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("Mozilla/5.0 (compatible; Oort/1.0; +https://github.com/Asutorufa/oort)")
        .build()
        .map_err(|e| e.to_string())?;
    let key = || api_key(cfg);
    let failed = failed_with(cfg);
    let mut tavily_images = Vec::new();
    let mut hits = match cfg.backend {
        SearchBackend::Duckduckgo => {
            let resp = http
                .post(&endpoints.duckduckgo)
                .form(&[("q", query), ("kl", "wt-wt")])
                .send()
                .await
                .map_err(&failed)?;
            let status = resp.status();
            let body = resp.text().await.map_err(&failed)?;
            if !status.is_success() || looks_blocked(&body) {
                return Err(ddg_blocked(status.as_u16()));
            }
            parse_duckduckgo(&body)
        }
        SearchBackend::Tavily => {
            let body = json!({
                "query": query,
                "max_results": n,
                "search_depth": "basic",
                "include_images": images
            });
            let v = json_of(
                http.post(&endpoints.tavily)
                    .bearer_auth(key()?)
                    .json(&body)
                    .send()
                    .await
                    .map_err(&failed)?,
                cfg.backend,
            )
            .await?;
            tavily_images = images::parse_tavily_images(&v);
            parse_tavily(&v)
        }
        SearchBackend::Brave => {
            let v = json_of(
                http.get(&endpoints.brave)
                    .query(&[("q", query), ("count", &n.to_string())])
                    .header("X-Subscription-Token", key()?)
                    .header("Accept", "application/json")
                    .send()
                    .await
                    .map_err(&failed)?,
                cfg.backend,
            )
            .await?;
            parse_brave(&v)
        }
        SearchBackend::Searxng => {
            let url = searxng_url(cfg)?;
            let v = json_of(
                http.get(url)
                    .query(&[("q", query), ("format", "json")])
                    .send()
                    .await
                    .map_err(&failed)?,
                cfg.backend,
            )
            .await?;
            parse_searxng(&v)
        }
        SearchBackend::Serper => {
            let v = json_of(
                http.post(&endpoints.serper)
                    .header("X-API-KEY", key()?)
                    .json(&json!({ "q": query, "num": n }))
                    .send()
                    .await
                    .map_err(&failed)?,
                cfg.backend,
            )
            .await?;
            parse_serper(&v)
        }
        SearchBackend::Google => {
            let key = key()?;
            let cx = google_cx(cfg)?;
            // Google returns at most 10 results a request.
            let num = n.clamp(1, 10).to_string();
            let v = json_of(
                http.get(&endpoints.google)
                    .query(&[("key", key), ("cx", cx), ("q", query), ("num", &num)])
                    .send()
                    .await
                    .map_err(&failed)?,
                cfg.backend,
            )
            .await?;
            parse_google(&v)
        }
    };
    hits.truncate(n);
    let images = match (images, cfg.backend) {
        (false, _) => None,
        (true, SearchBackend::Tavily) => Some(Ok(tavily_images)),
        (true, _) => Some(images::search_images(&http, cfg, endpoints, query).await),
    };
    Ok(SearchResults {
        hits,
        images: images.map(|r| {
            r.map(|mut list| {
                list.truncate(images::MAX_IMAGES);
                list
            })
        }),
    })
}

fn api_key(cfg: &SearchConfig) -> Result<&str, String> {
    cfg.api_key
        .as_deref()
        .filter(|k| !k.trim().is_empty())
        .ok_or_else(|| {
            format!(
                "{} needs an API key: set it in Settings → Web search",
                cfg.backend.as_str()
            )
        })
}

/// A request error, without its URL: Google's carries the API key.
fn failed_with(cfg: &SearchConfig) -> impl Fn(reqwest::Error) -> String + '_ {
    move |e| {
        format!(
            "{} search failed: {}",
            cfg.backend.as_str(),
            e.without_url()
        )
    }
}

/// SearXNG's search URL under its configured base.
fn searxng_url(cfg: &SearchConfig) -> Result<url::Url, String> {
    let base = cfg
        .base_url
        .as_deref()
        .map(|b| b.trim().trim_end_matches('/'))
        .filter(|b| !b.is_empty())
        .ok_or("SearXNG needs its URL: set it in Settings → Web search")?;
    let url =
        url::Url::parse(&format!("{base}/search")).map_err(|e| format!("SearXNG URL: {e}"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("SearXNG URL must be http(s)".into());
    }
    Ok(url)
}

/// Google Custom Search's Search Engine ID.
fn google_cx(cfg: &SearchConfig) -> Result<&str, String> {
    cfg.search_engine_id
        .as_deref()
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .ok_or_else(|| {
            "Google Custom Search needs its Search Engine ID (cx): set it in Settings → Web search"
                .to_string()
        })
}

async fn json_of(resp: reqwest::Response, backend: SearchBackend) -> Result<Value, String> {
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        let hint = match (status.as_u16(), backend) {
            (401 | 403, _) => " (check the API key)",
            // Google answers a bad key or `cx` with 400.
            (400, SearchBackend::Google) => " (check the API key and Search Engine ID)",
            (429, _) => " (rate limited: try again later)",
            _ => "",
        };
        return Err(format!(
            "{} search failed: HTTP {status}{hint}: {}",
            backend.as_str(),
            clip(&text, 200)
        ));
    }
    serde_json::from_str(&text).map_err(|e| {
        format!(
            "{} returned something that is not JSON: {e}",
            backend.as_str()
        )
    })
}

fn ddg_blocked(status: u16) -> String {
    format!(
        "DuckDuckGo did not answer (HTTP {status}): it limits automated searches. Set up Tavily, \
         Brave (both with free API keys), Google through Serper or Custom Search, or a \
         self-hosted SearXNG in Settings → Web search."
    )
}

fn looks_blocked(body: &str) -> bool {
    body.contains("anomaly-modal") || body.contains("challenge-form")
}

fn text(v: &Value, k: &str) -> String {
    v.get(k)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string()
}

fn hit(title: String, url: String, snippet: String) -> Option<SearchHit> {
    (url.starts_with("http://") || url.starts_with("https://")).then(|| SearchHit {
        title: if title.is_empty() { url.clone() } else { title },
        snippet: clip(&snippet, SNIPPET_CHARS),
        url,
    })
}

pub fn parse_tavily(v: &Value) -> Vec<SearchHit> {
    list(&v["results"], |r| {
        hit(text(r, "title"), text(r, "url"), text(r, "content"))
    })
}

pub fn parse_brave(v: &Value) -> Vec<SearchHit> {
    list(&v["web"]["results"], |r| {
        hit(
            text(r, "title"),
            text(r, "url"),
            strip_tags(&text(r, "description")),
        )
    })
}

pub fn parse_searxng(v: &Value) -> Vec<SearchHit> {
    list(&v["results"], |r| {
        hit(text(r, "title"), text(r, "url"), text(r, "content"))
    })
}

/// Serper's `organic` results, after its answer box when that has a link.
pub fn parse_serper(v: &Value) -> Vec<SearchHit> {
    let answer = v.get("answerBox").and_then(|a| {
        let snippet = [text(a, "answer"), text(a, "snippet")]
            .into_iter()
            .find(|s| !s.is_empty())
            .unwrap_or_default();
        hit(text(a, "title"), text(a, "link"), snippet)
    });
    let organic = list(&v["organic"], |r| {
        hit(text(r, "title"), text(r, "link"), text(r, "snippet"))
    });
    answer
        .into_iter()
        .chain(organic)
        .fold(Vec::new(), |mut out, h| {
            if !out.iter().any(|o: &SearchHit| o.url == h.url) {
                out.push(h);
            }
            out
        })
}

/// Google Custom Search's `items`.
pub fn parse_google(v: &Value) -> Vec<SearchHit> {
    list(&v["items"], |r| {
        hit(text(r, "title"), text(r, "link"), text(r, "snippet"))
    })
}

fn list(v: &Value, f: impl Fn(&Value) -> Option<SearchHit>) -> Vec<SearchHit> {
    v.as_array().into_iter().flatten().filter_map(f).collect()
}

/// DuckDuckGo's HTML results page: `result__a` links (through its `/l/?uddg=` redirect) and
/// `result__snippet` texts, in order.
pub fn parse_duckduckgo(page: &str) -> Vec<SearchHit> {
    static LINK: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r#"(?s)<a[^>]*class="result__a"[^>]*href="([^"]+)"[^>]*>(.*?)</a>"#)
            .expect("valid regex")
    });
    static SNIPPET: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r#"(?s)class="result__snippet"[^>]*>(.*?)</a>"#).expect("valid regex")
    });
    let links: Vec<(usize, String, String)> = LINK
        .captures_iter(page)
        .map(|c| {
            (
                c.get(0).map_or(0, |m| m.end()),
                c[1].to_string(),
                c[2].to_string(),
            )
        })
        .collect();
    let mut out = vec![];
    for (i, (end, href, title)) in links.iter().enumerate() {
        // The snippet between this link and the next one.
        let until = links.get(i + 1).map_or(page.len(), |l| l.0);
        let snippet = SNIPPET
            .captures(&page[*end..until.max(*end)])
            .map(|c| strip_tags(&c[1]))
            .unwrap_or_default();
        if let Some(h) = hit(strip_tags(title), ddg_target(href), snippet) {
            out.push(h);
        }
    }
    out
}

fn ddg_target(href: &str) -> String {
    let href = html::decode_entities(href);
    let absolute = if href.starts_with("//") {
        format!("https:{href}")
    } else {
        href.clone()
    };
    match url::Url::parse(&absolute) {
        Ok(u) if u.path() == "/l/" => u
            .query_pairs()
            .find(|(k, _)| k == "uddg")
            .map(|(_, v)| v.into_owned())
            .unwrap_or(absolute),
        _ => absolute,
    }
}

fn strip_tags(s: &str) -> String {
    static TAG: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"<[^>]*>").expect("valid regex"));
    let text = html::decode_entities(&TAG.replace_all(s, ""));
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn clip(s: &str, chars: usize) -> String {
    match s.char_indices().nth(chars) {
        Some((i, _)) => format!("{}…", s[..i].trim_end()),
        None => s.to_string(),
    }
}

/// The result as the model reads it.
pub fn format_hits(query: &str, backend: SearchBackend, hits: &[SearchHit]) -> String {
    if hits.is_empty() {
        return format!(
            "No results for \"{query}\" ({}). Try other words.",
            backend.as_str()
        );
    }
    let mut out = format!("Results for \"{query}\" ({}):\n", backend.as_str());
    for (i, h) in hits.iter().enumerate() {
        out.push_str(&format!("\n{}. {}\n   {}\n", i + 1, h.title, h.url));
        if !h.snippet.is_empty() {
            out.push_str(&format!("   {}\n", h.snippet));
        }
    }
    out.push_str("\nRead a page with web_fetch(url).");
    out
}

#[path = "web_search_images.rs"]
mod images;
pub use images::{ImageHit, MAX_IMAGES};

#[cfg(test)]
#[path = "web_search_tests.rs"]
mod tests;
