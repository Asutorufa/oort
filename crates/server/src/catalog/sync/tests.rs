use std::sync::atomic::{AtomicUsize, Ordering};

use axum::Router;
use axum::extract::Path as Param;
use axum::http::HeaderMap;
use axum::response::IntoResponse;
use axum::routing::get;

use super::*;

const TINY: &str = r#"{
    "anthropic": { "id": "anthropic", "name": "A", "models": { "m": { "id": "m" } } },
    "google": { "id": "google", "name": "G", "models": { "m": { "id": "m" } } },
    "openai": { "id": "openai", "name": "O", "models": { "m": { "id": "m" } } }
}"#;

/// Serves `api.json` (`"v1"`, gzipped when asked for) and logos.
async fn models_dev(catalog: &'static str) -> (String, Arc<AtomicUsize>) {
    let logos = Arc::new(AtomicUsize::new(0));
    let hits = logos.clone();
    let app = Router::new()
        .route(
            "/api.json",
            get(move |headers: HeaderMap| async move {
                if headers.get(IF_NONE_MATCH).is_some_and(|e| e == "\"v1\"") {
                    return StatusCode::NOT_MODIFIED.into_response();
                }
                assert_eq!(headers[ACCEPT_ENCODING], "gzip");
                let mut gz = flate2::read::GzEncoder::new(catalog.as_bytes(), Default::default());
                let mut out = Vec::new();
                gz.read_to_end(&mut out).unwrap();
                ([(ETAG, "\"v1\""), (CONTENT_ENCODING, "gzip")], out).into_response()
            }),
        )
        .route(
            "/logos/{file}",
            get(move |Param(file): Param<String>| async move {
                hits.fetch_add(1, Ordering::SeqCst);
                match file.as_str() {
                    "good.svg" => "<svg xmlns='http://www.w3.org/2000/svg'/>".to_string(),
                    "unknown.svg" | "plain.svg" => "<svg><!-- stand-in --></svg>".to_string(),
                    "huge.svg" => format!("<svg>{}</svg>", " ".repeat(MAX_LOGO)),
                    _ => "<!doctype html><script>alert(1)</script>".to_string(),
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/api.json", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, logos)
}

struct Dir(PathBuf);

impl Dir {
    fn new(tag: &str) -> Self {
        let name = format!("oort-catalog-{tag}-{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        Self(dir)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// These use `fetch` and `saved`, not `refresh` and `load`: installing a tiny catalog would change
// it for the other tests of this process.

#[tokio::test]
async fn a_newer_catalog_is_saved_and_then_only_checked() {
    let dir = Dir::new("fetch");
    let (url, _) = models_dev(TINY).await;
    let sync = CatalogSync::new(dir.0.clone(), &url);
    assert!(sync.saved().await.is_none());
    let (catalog, first) = sync.fetch(None).await.unwrap();
    assert!(catalog.unwrap().provider("openai").is_some());

    let (_, saved) = sync.saved().await.unwrap();
    assert_eq!(saved.etag.as_deref(), Some("\"v1\""));
    let (catalog, second) = sync.fetch(Some(&saved)).await.unwrap();
    assert!(catalog.is_none());
    assert_eq!(second.etag, first.etag);

    // An ETag of another server is not sent.
    let elsewhere = Meta {
        url: "https://other.example/api.json".into(),
        ..saved
    };
    assert!(sync.fetch(Some(&elsewhere)).await.unwrap().0.is_some());
}

#[tokio::test]
async fn an_unusable_answer_leaves_the_saved_catalog() {
    let dir = Dir::new("bad");
    let (good, _) = models_dev(TINY).await;
    CatalogSync::new(dir.0.clone(), &good)
        .fetch(None)
        .await
        .unwrap();
    let (bad, _) = models_dev("{}").await;
    let sync = CatalogSync::new(dir.0.clone(), &bad);
    assert!(sync.fetch(None).await.is_err());
    assert_eq!(sync.saved().await.unwrap().1.url, good);

    // Offline, the saved one is still used and nothing is asked for.
    let offline = CatalogSync::new(dir.0.clone(), " ");
    assert!(offline.saved().await.is_some() && offline.fetch(None).await.is_err());
    assert!(!offline.status().await.online);

    std::fs::write(dir.0.join(FILE), "{").unwrap();
    assert!(offline.saved().await.is_none());
}

#[tokio::test]
async fn logos_are_fetched_once_and_checked() {
    let dir = Dir::new("logos");
    let (url, hits) = models_dev(TINY).await;
    let sync = CatalogSync::new(dir.0.clone(), &url);
    assert!(sync.logo("good").await.unwrap().starts_with(b"<svg"));
    assert!(sync.logo("good").await.is_some());
    // Itself, and what is served for providers without one.
    assert_eq!(hits.load(Ordering::SeqCst), 2);
    assert!(sync.logo("plain").await.is_none());
    // Offline too, once it is here.
    let offline = CatalogSync::new(dir.0.clone(), "");
    assert!(offline.logo("good").await.is_some());

    assert!(sync.logo("page").await.is_none());
    assert!(sync.logo("huge").await.is_none());
    let asked = hits.load(Ordering::SeqCst);
    for id in ["", "../good", "a/b", "A", "a.b"] {
        assert!(sync.logo(id).await.is_none(), "{id}");
    }
    assert_eq!(hits.load(Ordering::SeqCst), asked);
}
