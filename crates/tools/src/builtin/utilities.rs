//! `current_time` (the system prompt never carries the time: it would break the prefix cache)
//! and `web_fetch` (HTTP(S) → readable text, with SSRF protection; images come back as
//! pictures for the model, see [`super::images`]).

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use oort_agent::{LocalTool, LocalToolExecutor, ToolContext, ToolError, ToolOutput};
use serde_json::{Value, json};

use super::{BuiltinContext, MAX_RAW_OUTPUT_BYTES, html, images, str_arg, tool_def};

pub struct CurrentTime;

tool_def!(CurrentTime, "current_time", true,
    "Current date and time (UTC and the server's local time zone). The conversation does not include the time otherwise.",
    { "type": "object", "properties": {} });

/// IANA name of the local zone when it can be found (`TZ`, `/etc/localtime`).
fn zone_name() -> Option<String> {
    if let Ok(tz) = std::env::var("TZ")
        && !tz.is_empty()
    {
        return Some(tz.trim_start_matches(':').to_string());
    }
    let target = std::fs::read_link("/etc/localtime").ok()?;
    let s = target.to_string_lossy();
    s.split("zoneinfo/").nth(1).map(str::to_string)
}

#[async_trait]
impl LocalTool for CurrentTime {
    async fn run(&self, _args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let utc = chrono::Utc::now();
        let local = chrono::Local::now();
        Ok(ToolOutput::ok(
            json!({
                "utc": utc.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                "local": local.to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
                "utc_offset": local.format("%:z").to_string(),
                "timezone": zone_name(),
                "weekday": local.format("%A").to_string(),
                "unix_ms": utc.timestamp_millis(),
            })
            .to_string(),
        ))
    }
}

/// `web_fetch` limits.
#[derive(Debug, Clone)]
pub struct WebFetchOptions {
    pub timeout: Duration,
    /// Most of a response body that is read.
    pub max_bytes: usize,
    /// Allow loopback / private / link-local targets (tests, trusted setups). Off by default.
    pub allow_private: bool,
}

impl Default for WebFetchOptions {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(20),
            max_bytes: MAX_RAW_OUTPUT_BYTES,
            allow_private: false,
        }
    }
}

/// Addresses a fetch may not reach (SSRF): loopback, private, link-local, CGNAT, ULA, …
pub fn is_blocked(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
                || o[0] == 0
                || (o[0] == 100 && (64..128).contains(&o[1]))
                || (o[0] == 192 && o[1] == 0 && o[2] == 0)
                || o[0] >= 240
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_blocked(IpAddr::V4(v4));
            }
            let seg = v6.segments();
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (seg[0] & 0xfe00) == 0xfc00
                || (seg[0] & 0xffc0) == 0xfe80
        }
    }
}

pub struct WebFetch {
    ctx: BuiltinContext,
}

tool_def!(WebFetch, "web_fetch", true,
"Fetch an http(s) URL and return its readable text (HTML converted to Markdown). Long responses are shortened and cached; read the rest with read_tool_output. An image URL comes back as the picture itself.",
{
    "type": "object",
    "properties": {
        "url": { "type": "string", "description": "Full http:// or https:// URL to fetch" }
    },
    "required": ["url"]
});

/// Resolves and vets `url`'s host; returns an address to pin the connection to (so a second
/// DNS answer cannot redirect it somewhere private).
async fn vet(url: &url::Url, allow_private: bool) -> Result<SocketAddr, ToolError> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err(ToolError::InvalidArguments(
            "only http and https URLs are allowed".into(),
        ));
    }
    let host = url
        .host_str()
        .ok_or_else(|| ToolError::InvalidArguments("URL has no host".into()))?;
    let port = url.port_or_known_default().unwrap_or(80);
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.trim_matches(['[', ']']), port))
        .await
        .map_err(|e| ToolError::Failed(format!("cannot resolve {host}: {e}")))?
        .collect();
    let first = *addrs
        .first()
        .ok_or_else(|| ToolError::Failed(format!("{host} has no address")))?;
    if !allow_private && let Some(bad) = addrs.iter().find(|a| is_blocked(a.ip())) {
        return Err(ToolError::Failed(format!(
            "refusing to fetch {host}: it resolves to a local or private address ({})",
            bad.ip()
        )));
    }
    Ok(first)
}

/// A successful response, after redirects (each hop vetted).
pub(super) struct Got {
    pub url: url::Url,
    /// Lower-cased `Content-Type`, empty when absent.
    pub ctype: String,
    pub response: reqwest::Response,
}

/// GETs `start`, following up to five redirects, refusing private targets (SSRF).
pub(super) async fn get(
    web: &WebFetchOptions,
    start: &str,
    accept: &str,
) -> Result<Got, ToolError> {
    let mut url =
        url::Url::parse(start).map_err(|e| ToolError::InvalidArguments(format!("url: {e}")))?;
    for _hop in 0..6 {
        let addr = vet(&url, web.allow_private).await?;
        let host = url.host_str().unwrap_or_default().to_string();
        let client = reqwest::Client::builder()
            .timeout(web.timeout)
            .redirect(reqwest::redirect::Policy::none())
            .resolve(&host, addr)
            .user_agent("oort-web-fetch/0.1")
            .build()
            .map_err(|e| ToolError::Failed(e.to_string()))?;
        let resp = client
            .get(url.clone())
            .header("accept", accept)
            .send()
            .await
            .map_err(|e| ToolError::Failed(format!("fetch failed: {e}")))?;
        let status = resp.status();
        if status.is_redirection() {
            let loc = resp
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| ToolError::Failed(format!("HTTP {status} without Location")))?;
            url = url
                .join(loc)
                .map_err(|e| ToolError::Failed(format!("bad redirect: {e}")))?;
            continue;
        }
        if !status.is_success() {
            return Err(ToolError::Failed(format!("HTTP {status} for {url}")));
        }
        let ctype = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        return Ok(Got {
            url,
            ctype,
            response: resp,
        });
    }
    Err(ToolError::Failed("too many redirects".into()))
}

/// Reads at most `limit` bytes of a body; `true` when there was more.
pub(super) async fn read_body(
    mut resp: reqwest::Response,
    limit: usize,
) -> Result<(Vec<u8>, bool), ToolError> {
    let mut body = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| ToolError::Failed(e.to_string()))?
    {
        let room = limit - body.len();
        body.extend_from_slice(&chunk[..chunk.len().min(room)]);
        if chunk.len() > room {
            return Ok((body, true));
        }
    }
    Ok((body, false))
}

/// The picture at `url` and its media type, for the host itself. Other content is refused.
pub async fn fetch_image(
    web: &WebFetchOptions,
    url: &str,
    max: usize,
) -> Result<(String, Vec<u8>), ToolError> {
    let got = get(web, url, "image/*").await?;
    let (bytes, cut) = read_body(got.response, max).await?;
    if cut {
        return Err(ToolError::Failed(format!(
            "the picture is larger than {max} bytes"
        )));
    }
    let media_type = match images::sniff_image(&bytes) {
        Some(known) => known.to_string(),
        None if got.ctype.starts_with("image/") => got.ctype,
        None => return Err(ToolError::Failed("not a picture".into())),
    };
    Ok((media_type, bytes))
}

impl WebFetch {
    async fn fetch(&self, start: &str) -> Result<ToolOutput, ToolError> {
        let got = get(
            &self.ctx.web,
            start,
            "text/html, text/plain, application/json;q=0.9, image/*;q=0.8, */*;q=0.5",
        )
        .await?;
        let Got { url, ctype, .. } = &got;
        // A picture is shown to the model rather than turned into text.
        if ctype.starts_with("image/") {
            let label = url.to_string();
            let (bytes, cut) = read_body(got.response, images::MAX_IMAGE_BYTES).await?;
            if cut {
                return Err(images::too_large(&label));
            }
            return images::image_output(&label, &bytes);
        }
        let textual = ctype.is_empty()
            || ctype.starts_with("text/")
            || ctype.contains("json")
            || ctype.contains("xml");
        if !textual {
            return Err(ToolError::Failed(format!("not a text page ({ctype})")));
        }
        let limit = self.ctx.web.max_bytes;
        let (url, ctype) = (url.clone(), ctype.clone());
        let (body, cut) = read_body(got.response, limit).await?;
        let raw = String::from_utf8_lossy(&body);
        let is_html =
            ctype.contains("html") || (ctype.is_empty() && raw.trim_start().starts_with('<'));
        let mut text = if is_html {
            html::to_markdown(&raw, Some(&url))
        } else {
            raw.into_owned()
        };
        if cut {
            text.push_str(&format!("\n\n[response cut off after {limit} bytes]"));
        }
        // JSON goes out bare: a header would keep the engine from outlining it.
        if !is_html && text.trim_start().starts_with(['{', '[']) {
            return Ok(ToolOutput::ok(text));
        }
        Ok(ToolOutput::ok(format!("Source: {url}\n\n{text}")))
    }
}

#[async_trait]
impl LocalTool for WebFetch {
    async fn run(&self, args: Value, ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let url = str_arg(&args, "url")?;
        tokio::select! {
            _ = ctx.cancel.cancelled() => Err(ToolError::Cancelled),
            r = self.fetch(url) => r,
        }
    }
}

pub(super) fn add(ex: LocalToolExecutor, ctx: &BuiltinContext) -> LocalToolExecutor {
    let ex = ex
        .with_tool(Arc::new(CurrentTime))
        .with_tool(Arc::new(WebFetch { ctx: ctx.clone() }))
        .with_tool(images::tool(ctx));
    match &ctx.web_search {
        Some(source) => ex.with_tool(Arc::new(super::web_search::WebSearch::new(source.clone()))),
        None => ex,
    }
}
