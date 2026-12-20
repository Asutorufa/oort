use std::sync::Mutex;

use axum::Router;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use serde_json::json;

use super::*;

const DDG_PAGE: &str = r#"
<div class="result"><h2><a rel="nofollow" class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.com%2Fa%3Fx%3D1&amp;rut=1">Example <b>A</b></a></h2>
<a class="result__snippet" href="x">First &amp; <b>best</b> snippet</a></div>
<div class="result"><h2><a rel="nofollow" class="result__a" href="https://example.org/b">Example B</a></h2>
<a class="result__snippet" href="y">Second</a></div>
<div class="result"><a class="result__a" href="javascript:void(0)">Ad</a></div>
"#;

#[test]
fn parses_every_backend_and_formats_results() {
    let hits = parse_duckduckgo(DDG_PAGE);
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].url, "https://example.com/a?x=1");
    assert_eq!(hits[0].title, "Example A");
    assert_eq!(hits[0].snippet, "First & best snippet");
    assert_eq!(hits[1].url, "https://example.org/b");

    let tavily = json!({ "results": [{ "title": "T", "url": "https://t.dev", "content": "tc" }, { "title": "no url" }] });
    assert_eq!(
        parse_tavily(&tavily),
        vec![SearchHit {
            title: "T".into(),
            url: "https://t.dev".into(),
            snippet: "tc".into()
        }]
    );
    let brave = json!({ "web": { "results": [{ "title": "B", "url": "https://b.dev", "description": "a <strong>bold</strong> claim" }] } });
    assert_eq!(parse_brave(&brave)[0].snippet, "a bold claim");
    let searx = json!({ "results": [{ "title": "", "url": "http://s.dev", "content": "sc" }] });
    assert_eq!(parse_searxng(&searx)[0].title, "http://s.dev");

    let text = format_hits("rust", SearchBackend::Brave, &parse_brave(&brave));
    assert!(text.starts_with("Results for \"rust\" (brave):"), "{text}");
    assert!(text.contains("1. B\n   https://b.dev\n   a bold claim"));
    assert!(format_hits("x", SearchBackend::Tavily, &[]).contains("No results"));
}

struct Fixed(Result<SearchConfig, String>);

#[async_trait]
impl WebSearchSource for Fixed {
    async fn config(&self) -> Result<SearchConfig, String> {
        self.0.clone()
    }
}

async fn serve(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    base
}

fn tool(cfg: Result<SearchConfig, String>, base: &str) -> WebSearch {
    WebSearch {
        source: Arc::new(Fixed(cfg)),
        endpoints: SearchEndpoints {
            duckduckgo: format!("{base}/ddg"),
            tavily: format!("{base}/tavily"),
            brave: format!("{base}/brave"),
        },
        timeout: Duration::from_secs(5),
    }
}

fn cfg(
    backend: SearchBackend,
    key: Option<&str>,
    base_url: Option<&str>,
) -> Result<SearchConfig, String> {
    Ok(SearchConfig {
        backend,
        api_key: key.map(Into::into),
        base_url: base_url.map(Into::into),
    })
}

async fn run(t: &WebSearch, args: Value) -> Result<String, ToolError> {
    t.run(args, ToolContext::new("c", Default::default()))
        .await
        .map(|o| o.content)
}

#[tokio::test]
async fn backends_send_their_keys_and_errors_read_well() {
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let (s1, s2) = (seen.clone(), seen.clone());
    let app = Router::new()
        .route("/ddg", post(|| async { DDG_PAGE }))
        .route(
            "/tavily",
            post(move |h: HeaderMap, axum::Json(body): axum::Json<Value>| {
                let seen = s1.clone();
                async move {
                    seen.lock().unwrap().push(format!("{:?} {}", h.get("authorization"), body["max_results"]));
                    axum::Json(json!({ "results": [{ "title": "T", "url": "https://t.dev", "content": "c" }] }))
                }
            }),
        )
        .route(
            "/brave",
            get(move |h: HeaderMap| {
                let seen = s2.clone();
                async move {
                    if h.get("x-subscription-token").is_none() {
                        return (StatusCode::UNAUTHORIZED, "no token").into_response();
                    }
                    seen.lock().unwrap().push("brave".into());
                    axum::Json(json!({ "web": { "results": [{ "title": "B", "url": "https://b.dev", "description": "d" }] } })).into_response()
                }
            }),
        )
        .route("/searx/search", get(|| async { axum::Json(json!({ "results": [{ "title": "S", "url": "https://s.dev", "content": "c" }] })) }))
        .route("/blocked", post(|| async { (StatusCode::ACCEPTED, "<div class=\"anomaly-modal\"></div>") }));
    let base = serve(app).await;
    use axum::response::IntoResponse;

    let out = run(
        &tool(cfg(SearchBackend::Duckduckgo, None, None), &base),
        json!({ "query": "rust", "max_results": 1 }),
    )
    .await
    .unwrap();
    assert!(out.contains("1. Example A") && !out.contains("2."), "{out}");

    let out = run(
        &tool(cfg(SearchBackend::Tavily, Some("tv-key"), None), &base),
        json!({ "query": "rust", "max_results": 50 }),
    )
    .await
    .unwrap();
    assert!(out.contains("https://t.dev"));
    assert_eq!(seen.lock().unwrap()[0], "Some(\"Bearer tv-key\") 10");

    let out = run(
        &tool(cfg(SearchBackend::Brave, Some("bk"), None), &base),
        json!({ "query": "q" }),
    )
    .await
    .unwrap();
    assert!(out.contains("(brave)"));
    let searx = format!("{base}/searx/");
    let out = run(
        &tool(cfg(SearchBackend::Searxng, None, Some(&searx)), &base),
        json!({ "query": "q" }),
    )
    .await
    .unwrap();
    assert!(out.contains("https://s.dev"));

    // Errors say what to do.
    let err = run(
        &tool(cfg(SearchBackend::Brave, None, None), &base),
        json!({ "query": "q" }),
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("API key"), "{err}");
    let err = run(
        &tool(cfg(SearchBackend::Searxng, None, None), &base),
        json!({ "query": "q" }),
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("SearXNG needs its URL"));
    let mut blocked = tool(cfg(SearchBackend::Duckduckgo, None, None), &base);
    blocked.endpoints.duckduckgo = format!("{base}/blocked");
    let err = run(&blocked, json!({ "query": "q" }))
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("Tavily") && err.contains("SearXNG"), "{err}");
    let err = run(
        &tool(Err("web search is turned off".into()), &base),
        json!({ "query": "q" }),
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("turned off"));
    assert!(
        run(
            &tool(cfg(SearchBackend::Tavily, Some("k"), None), &base),
            json!({ "query": "  " })
        )
        .await
        .is_err()
    );
}
