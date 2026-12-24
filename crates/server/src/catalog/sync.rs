//! Fetching a newer models.dev catalog and its logos, and keeping them for the next start.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use futures_util::StreamExt;
use oort_catalog::Catalog;
use reqwest::header::{ACCEPT_ENCODING, CONTENT_ENCODING, ETAG, IF_NONE_MATCH};
use reqwest::{Client, Response, StatusCode};
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, OnceCell, Semaphore};

use crate::now_ms;

pub const DEFAULT_URL: &str = "https://models.dev/api.json";

const FILE: &str = "models-dev.json";
const META: &str = "models-dev.meta.json";
const LOGOS: &str = "models-dev-logos";
const MAX_CATALOG: usize = 64 * 1024 * 1024;
const MAX_LOGO: usize = 64 * 1024;
const REFRESH_AFTER_MS: i64 = 24 * 60 * 60 * 1000;
const CHECK_EVERY: Duration = Duration::from_secs(60 * 60);

/// `~/.oort/catalog`, unless `--catalog-dir` says otherwise.
pub fn default_dir() -> PathBuf {
    crate::worktree_api::default_worktree_dir().with_file_name("catalog")
}

type SyncError = Box<dyn std::error::Error + Send + Sync>;

/// What is known about the saved catalog.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Meta {
    /// Where it is from: an ETag means nothing to another server.
    url: String,
    etag: Option<String>,
    /// Unix milliseconds of the last answer.
    checked_at: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct SyncStatus {
    /// Whether newer catalogs are fetched at all.
    pub online: bool,
    /// Unix milliseconds of the last successful check; `None` while the bundled one is in use.
    pub checked_at: Option<i64>,
}

/// Offline by default: nothing is fetched or saved.
pub struct CatalogSync {
    dir: PathBuf,
    /// `None`: offline.
    url: Option<String>,
    /// Of the catalog in use, if it was saved here. Held while fetching: one at a time.
    meta: Mutex<Option<Meta>>,
    /// Logo fetches at a time.
    logos: Semaphore,
    logo_client: OnceLock<Client>,
    /// What models.dev answers for a provider without a logo.
    stand_in: OnceCell<Vec<u8>>,
}

impl Default for CatalogSync {
    fn default() -> Self {
        Self {
            dir: PathBuf::new(),
            url: None,
            meta: Mutex::default(),
            logos: Semaphore::new(8),
            logo_client: OnceLock::new(),
            stand_in: OnceCell::new(),
        }
    }
}

fn client(timeout: Duration) -> Result<Client, reqwest::Error> {
    Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(timeout)
        .build()
}

/// The body, unless it is larger than `max`.
async fn body(response: Response, max: usize) -> Result<Vec<u8>, SyncError> {
    let mut out = Vec::new();
    let mut chunks = response.bytes_stream();
    while let Some(chunk) = chunks.next().await {
        out.extend_from_slice(&chunk?);
        if out.len() > max {
            return Err("the answer is too large".into());
        }
    }
    Ok(out)
}

/// Replaces `path`, or leaves it as it was.
fn replace(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    std::fs::write(&tmp, contents)
        .and_then(|()| std::fs::rename(&tmp, path))
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
}

impl CatalogSync {
    /// An empty `url` is offline: what was saved before is still used.
    pub fn new(dir: PathBuf, url: &str) -> Self {
        Self {
            dir,
            url: Some(url.trim().to_string()).filter(|u| !u.is_empty()),
            ..Self::default()
        }
    }

    /// Uses the saved catalog, if there is a readable one.
    pub async fn load(&self) {
        let mut slot = self.meta.lock().await;
        if let Some((catalog, meta)) = self.saved().await {
            oort_catalog::install(catalog);
            *slot = Some(meta);
        }
    }

    async fn saved(&self) -> Option<(Catalog, Meta)> {
        let dir = self.dir.clone();
        tokio::task::spawn_blocking(move || {
            let json = std::fs::read(dir.join(FILE)).ok()?;
            match Catalog::parse(&json) {
                Ok(catalog) => {
                    let meta = std::fs::read(dir.join(META)).ok();
                    let meta = meta.and_then(|m| serde_json::from_slice(&m).ok());
                    Some((catalog, meta.unwrap_or_default()))
                }
                Err(e) => {
                    tracing::warn!(error = %e, "the saved model catalog is unusable");
                    None
                }
            }
        })
        .await
        .ok()?
    }

    pub async fn status(&self) -> SyncStatus {
        SyncStatus {
            online: self.url.is_some(),
            // Not waiting for a fetch that is under way.
            checked_at: match self.meta.try_lock() {
                Ok(meta) => meta.as_ref().map(|m| m.checked_at).filter(|t| *t > 0),
                Err(_) => None,
            },
        }
    }

    /// Fetches the catalog now, and uses it if it changed.
    pub async fn refresh(&self) -> Result<(), SyncError> {
        let mut slot = self.meta.lock().await;
        self.refresh_into(&mut slot).await
    }

    async fn refresh_into(&self, slot: &mut Option<Meta>) -> Result<(), SyncError> {
        let (catalog, meta) = self.fetch(slot.as_ref()).await?;
        if let Some(catalog) = catalog {
            tracing::info!(
                providers = catalog.providers().count(),
                "model catalog updated"
            );
            oort_catalog::install(catalog);
        }
        *slot = Some(meta);
        Ok(())
    }

    /// The catalog if it is not the one `known` describes. Saves what it returns.
    async fn fetch(&self, known: Option<&Meta>) -> Result<(Option<Catalog>, Meta), SyncError> {
        let url = self.url.as_ref().ok_or("updates are turned off")?;
        // Decompressed here: reqwest's `gzip` feature would apply to every client of the program.
        let mut request = client(Duration::from_secs(60))?
            .get(url)
            .header(ACCEPT_ENCODING, "gzip");
        let etag = known.filter(|m| m.url == *url).and_then(|m| m.etag.clone());
        if let Some(etag) = &etag {
            request = request.header(IF_NONE_MATCH, etag);
        }
        let response = request.send().await?;
        let mut meta = Meta {
            url: url.clone(),
            etag: etag.clone(),
            checked_at: now_ms(),
        };
        let dir = self.dir.clone();
        if etag.is_some() && response.status() == StatusCode::NOT_MODIFIED {
            replace(&dir.join(META), &serde_json::to_vec(&meta)?)?;
            return Ok((None, meta));
        }
        let response = response.error_for_status()?;
        let header = |name| {
            let value = response.headers().get(name)?;
            value.to_str().ok().map(str::to_string)
        };
        meta.etag = header(ETAG);
        let gzip = header(CONTENT_ENCODING).is_some_and(|e| e.eq_ignore_ascii_case("gzip"));
        let bytes = body(response, MAX_CATALOG).await?;
        tokio::task::spawn_blocking(move || {
            let json = if gzip {
                let mut json = Vec::new();
                flate2::read::GzDecoder::new(bytes.as_slice())
                    .take(MAX_CATALOG as u64 + 1)
                    .read_to_end(&mut json)?;
                json
            } else {
                bytes
            };
            // Read before it replaces the last good one.
            let catalog = Catalog::parse(&json)?;
            replace(&dir.join(FILE), &json)?;
            replace(&dir.join(META), &serde_json::to_vec(&meta)?)?;
            Ok((Some(catalog), meta))
        })
        .await?
    }

    /// Keeps the catalog no older than a day, for as long as the server runs.
    pub fn spawn(self: &Arc<Self>) {
        if self.url.is_none() {
            return;
        }
        let sync = Arc::downgrade(self);
        tokio::spawn(async move {
            while let Some(sync) = sync.upgrade() {
                let mut slot = sync.meta.lock().await;
                let age = slot.as_ref().map(|m| now_ms() - m.checked_at);
                // Also when the clock was set back.
                if age.is_none_or(|ms| !(0..REFRESH_AFTER_MS).contains(&ms))
                    && let Err(e) = sync.refresh_into(&mut slot).await
                {
                    tracing::warn!(error = %e, "model catalog not updated; using the last one");
                }
                drop(slot);
                drop(sync);
                tokio::time::sleep(CHECK_EVERY).await;
            }
        });
    }

    /// The logo of a models.dev provider, fetched once and then kept.
    pub async fn logo(&self, id: &str) -> Option<Vec<u8>> {
        let safe = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-' || c == b'_';
        if self.dir.as_os_str().is_empty() || id.is_empty() || !id.bytes().all(safe) {
            return None;
        }
        let path = self.dir.join(LOGOS).join(format!("{id}.svg"));
        if let Ok(svg) = tokio::fs::read(&path).await {
            return Some(svg);
        }
        let base = reqwest::Url::parse(self.url.as_ref()?).ok()?;
        let url = |id: &str| base.join(&format!("/logos/{id}.svg")).ok();
        let (own, unknown) = (url(id)?, url("unknown")?);
        let _slot = self.logos.acquire().await.ok()?;
        let http = match self.logo_client.get() {
            Some(http) => http,
            None => {
                let http = client(Duration::from_secs(10)).ok()?;
                self.logo_client.get_or_init(|| http)
            }
        };
        let stand_in = self
            .stand_in
            .get_or_try_init(|| fetch_logo(http, unknown))
            .await
            .ok();
        match fetch_logo(http, own).await {
            // The same picture for many providers tells nothing.
            Ok(svg) if stand_in == Some(&svg) => None,
            Ok(svg) => {
                if let Err(e) = replace(&path, &svg) {
                    tracing::warn!(error = %e, "logo not saved");
                }
                Some(svg)
            }
            Err(e) => {
                tracing::debug!(error = %e, id, "no logo");
                None
            }
        }
    }
}

async fn fetch_logo(http: &Client, url: reqwest::Url) -> Result<Vec<u8>, SyncError> {
    let response = http.get(url).send().await?;
    let svg = body(response.error_for_status()?, MAX_LOGO).await?;
    let text = std::str::from_utf8(&svg)?.trim_start();
    if !text.starts_with("<svg") && !text.starts_with("<?xml") {
        return Err("not an SVG".into());
    }
    Ok(svg)
}

#[cfg(test)]
mod tests;
