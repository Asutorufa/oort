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
            serper: format!("{base}/serper"),
            google: format!("{base}/google"),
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
        search_engine_id: None,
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

#[test]
fn parses_google_results_from_serper_and_custom_search() {
    let serper = json!({
        "answerBox": { "title": "Rust", "link": "https://rust-lang.org", "answer": "A language" },
        "organic": [
            { "title": "Rust", "link": "https://rust-lang.org", "snippet": "dup" },
            { "title": "Book", "link": "https://doc.rust-lang.org/book", "snippet": "Learn" },
            { "title": "no link" }
        ]
    });
    let hits = parse_serper(&serper);
    assert_eq!(hits.len(), 2, "{hits:?}");
    assert_eq!(hits[0].snippet, "A language");
    assert_eq!(hits[1].url, "https://doc.rust-lang.org/book");
    assert!(parse_serper(&json!({})).is_empty());
    let google = json!({ "items": [{ "title": "G", "link": "https://g.dev", "snippet": "gs" }] });
    assert_eq!(
        parse_google(&google),
        vec![SearchHit {
            title: "G".into(),
            url: "https://g.dev".into(),
            snippet: "gs".into()
        }]
    );
    assert!(parse_google(&json!({ "searchInformation": {} })).is_empty());
}

#[tokio::test]
async fn serper_and_google_send_their_keys_and_explain_failures() {
    use axum::extract::Query;
    use axum::response::IntoResponse;
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let (s1, s2) = (seen.clone(), seen.clone());
    let app = Router::new()
        .route(
            "/serper",
            post(move |h: HeaderMap, axum::Json(body): axum::Json<Value>| {
                let seen = s1.clone();
                async move {
                    let key = h.get("x-api-key").and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
                    if key != "sk" {
                        return (StatusCode::FORBIDDEN, "bad key").into_response();
                    }
                    seen.lock().unwrap().push(format!("serper {} {}", body["q"], body["num"]));
                    axum::Json(json!({ "organic": [{ "title": "S", "link": "https://s.dev", "snippet": "s" }] })).into_response()
                }
            }),
        )
        .route(
            "/google",
            get(move |Query(q): Query<std::collections::HashMap<String, String>>| {
                let seen = s2.clone();
                async move {
                    if q.get("key").map(String::as_str) != Some("gk") {
                        return (StatusCode::BAD_REQUEST, "API key not valid").into_response();
                    }
                    seen.lock().unwrap().push(format!("google {} {} {}", q["cx"], q["q"], q["num"]));
                    axum::Json(json!({ "items": [{ "title": "G", "link": "https://g.dev", "snippet": "g" }] })).into_response()
                }
            }),
        );
    let base = serve(app).await;
    let google = |key: Option<&str>, cx: Option<&str>| {
        let mut c = cfg(SearchBackend::Google, key, None).unwrap();
        c.search_engine_id = cx.map(Into::into);
        tool(Ok(c), &base)
    };

    let out = run(
        &tool(cfg(SearchBackend::Serper, Some("sk"), None), &base),
        json!({ "query": "rust", "max_results": 3 }),
    )
    .await
    .unwrap();
    assert!(
        out.contains("(serper)") && out.contains("https://s.dev"),
        "{out}"
    );
    let out = run(
        &google(Some("gk"), Some("cx1")),
        json!({ "query": "rust", "max_results": 50 }),
    )
    .await
    .unwrap();
    assert!(
        out.contains("(google)") && out.contains("https://g.dev"),
        "{out}"
    );
    assert_eq!(
        *seen.lock().unwrap(),
        ["serper \"rust\" 3", "google cx1 rust 10"]
    );

    // Missing key, missing cx, refused key: each says what to fix.
    let err = run(
        &tool(cfg(SearchBackend::Serper, None, None), &base),
        json!({ "query": "q" }),
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(err.contains("serper needs an API key"), "{err}");
    let err = run(&google(Some("gk"), None), json!({ "query": "q" }))
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("Search Engine ID (cx)"), "{err}");
    let err = run(&google(None, Some("cx1")), json!({ "query": "q" }))
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("google needs an API key"), "{err}");
    let err = run(
        &tool(cfg(SearchBackend::Serper, Some("nope"), None), &base),
        json!({ "query": "q" }),
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(
        err.contains("HTTP 403") && err.contains("check the API key"),
        "{err}"
    );
    let err = run(&google(Some("nope"), Some("cx1")), json!({ "query": "q" }))
        .await
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("HTTP 400") && err.contains("Search Engine ID"),
        "{err}"
    );
}
