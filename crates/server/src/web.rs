//! Web UI delivery: a folder on disk (`OORT_WEB_DIST`), the copy embedded in the binary
//! (feature `embed-web`), or none (API only).

use std::path::Path;

use axum::Router;
use tower_http::services::{ServeDir, ServeFile};

/// Mounts the web UI as the router's fallback, so every route registered on `app` wins.
pub(crate) fn mount(app: Router, web_dist: Option<&Path>) -> Router {
    if let Some(dist) = web_dist {
        tracing::info!("Serving web UI from filesystem: {}", dist.display());
        let index = dist.join("index.html");
        return app.fallback_service(ServeDir::new(dist).fallback(ServeFile::new(index)));
    }
    #[cfg(feature = "embed-web")]
    {
        tracing::info!("Serving embedded web UI");
        app.fallback(embedded::serve)
    }
    #[cfg(not(feature = "embed-web"))]
    {
        tracing::info!("Web UI disabled (set OORT_WEB_DIST or build with --features embed-web)");
        app
    }
}

#[cfg(feature = "embed-web")]
mod embedded {
    use std::borrow::Cow;
    use std::fmt::Write;
    use std::path::Path;

    use axum::body::{Body, Bytes};
    use axum::http::{HeaderMap, Method, StatusCode, Uri, header};
    use axum::response::{IntoResponse, Response};

    /// `web/dist` as it was at build time. Debug builds read it from disk instead.
    #[derive(rust_embed::Embed)]
    #[folder = "../../web/dist"]
    struct WebAssets;

    const INDEX: &str = "index.html";
    /// Vite puts a content hash in these names, so a URL's content never changes.
    const IMMUTABLE: &str = "public, max-age=31536000, immutable";
    /// Everything else is revalidated, so a new binary is picked up on the next load.
    const REVALIDATE: &str = "no-cache";

    pub(super) async fn serve(method: Method, uri: Uri, headers: HeaderMap) -> Response {
        let path = uri.path().trim_start_matches('/');
        // An unknown API route must never answer with the UI.
        if path == "api" || path.starts_with("api/") {
            return StatusCode::NOT_FOUND.into_response();
        }
        if method != Method::GET && method != Method::HEAD {
            return (
                StatusCode::METHOD_NOT_ALLOWED,
                [(header::ALLOW, "GET, HEAD")],
            )
                .into_response();
        }

        let mut resolved = if path.is_empty() { INDEX } else { path };
        let file = match WebAssets::get(resolved) {
            Some(file) => file,
            None if is_client_route(resolved) => {
                resolved = INDEX;
                match WebAssets::get(INDEX) {
                    Some(file) => file,
                    None => return StatusCode::NOT_FOUND.into_response(),
                }
            }
            None => return StatusCode::NOT_FOUND.into_response(),
        };

        let etag = etag(&file.metadata.sha256_hash());
        let cache = if resolved.starts_with("assets/") {
            IMMUTABLE
        } else {
            REVALIDATE
        };
        let validators = [
            (header::ETAG, etag.clone()),
            (header::CACHE_CONTROL, cache.to_owned()),
        ];
        if not_modified(&headers, &etag) {
            return (StatusCode::NOT_MODIFIED, validators).into_response();
        }

        let mime = mime_guess::from_path(resolved).first_or_octet_stream();
        let content_type = if resolved.ends_with(".webmanifest") {
            "application/manifest+json; charset=utf-8".to_owned()
        } else if mime.essence_str() == "text/html" {
            "text/html; charset=utf-8".to_owned()
        } else {
            mime.to_string()
        };
        let length = file.data.len().to_string();
        let body = if method == Method::HEAD {
            Body::empty()
        } else {
            Body::from(match file.data {
                Cow::Borrowed(data) => Bytes::from_static(data),
                Cow::Owned(data) => Bytes::from(data),
            })
        };
        (
            validators,
            [
                (header::CONTENT_TYPE, content_type),
                (header::CONTENT_LENGTH, length),
            ],
            body,
        )
            .into_response()
    }

    /// A path the frontend router owns: neither under `assets/` nor a file name.
    fn is_client_route(path: &str) -> bool {
        let last = path.rsplit('/').next().unwrap_or(path);
        !path.starts_with("assets/") && Path::new(last).extension().is_none()
    }

    fn etag(hash: &[u8]) -> String {
        // Weak: the same tag covers the compressed and the plain representation.
        let mut out = String::with_capacity(hash.len() * 2 + 4);
        out.push_str("W/\"");
        for byte in hash {
            let _ = write!(out, "{byte:02x}");
        }
        out.push('"');
        out
    }

    /// `If-None-Match` uses weak comparison and may list several tags (RFC 9110 §13.1.2).
    fn not_modified(headers: &HeaderMap, etag: &str) -> bool {
        headers
            .get_all(header::IF_NONE_MATCH)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .flat_map(|value| value.split(','))
            .map(str::trim)
            .any(|tag| tag == "*" || opaque(tag) == opaque(etag))
    }

    fn opaque(tag: &str) -> &str {
        tag.strip_prefix("W/").unwrap_or(tag)
    }

    #[cfg(test)]
    mod tests {
        use axum::body::to_bytes;
        use axum::http::HeaderValue;

        use super::*;

        async fn request(method: Method, path: &'static str, headers: HeaderMap) -> Response {
            serve(method, Uri::from_static(path), headers).await
        }

        async fn get(path: &'static str) -> Response {
            request(Method::GET, path, HeaderMap::new()).await
        }

        fn header_of(response: &Response, name: header::HeaderName) -> &str {
            response.headers()[name].to_str().unwrap()
        }

        #[tokio::test]
        async fn index_and_client_routes_serve_revalidated_html() {
            for path in ["/", "/index.html", "/settings", "/sessions/abc"] {
                let response = get(path).await;
                assert_eq!(response.status(), StatusCode::OK, "{path}");
                assert_eq!(
                    header_of(&response, header::CONTENT_TYPE),
                    "text/html; charset=utf-8"
                );
                assert_eq!(header_of(&response, header::CACHE_CONTROL), REVALIDATE);
            }
        }

        #[tokio::test]
        async fn hashed_assets_are_immutable() {
            let name = WebAssets::iter()
                .find(|p| p.starts_with("assets/") && p.ends_with(".js"))
                .expect("web/dist has a script");
            let uri: Uri = format!("/{name}").parse().unwrap();
            let response = serve(Method::GET, uri, HeaderMap::new()).await;
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(header_of(&response, header::CACHE_CONTROL), IMMUTABLE);
            assert!(header_of(&response, header::CONTENT_TYPE).contains("javascript"));
        }

        #[tokio::test]
        async fn missing_files_and_api_paths_are_not_found() {
            for path in [
                "/assets/gone.js",
                "/assets/gone",
                "/gone.png",
                "/api",
                "/api/nope",
            ] {
                assert_eq!(get(path).await.status(), StatusCode::NOT_FOUND, "{path}");
            }
        }

        #[tokio::test]
        async fn matching_etag_is_not_modified() {
            let first = get("/").await;
            let etag = header_of(&first, header::ETAG).to_owned();
            assert_eq!(etag.len(), 64 + 4);
            for value in [etag.clone(), format!("\"other\", {}", opaque(&etag))] {
                let mut headers = HeaderMap::new();
                headers.insert(
                    header::IF_NONE_MATCH,
                    HeaderValue::from_str(&value).unwrap(),
                );
                let response = request(Method::GET, "/", headers).await;
                assert_eq!(response.status(), StatusCode::NOT_MODIFIED);
                assert_eq!(header_of(&response, header::ETAG), etag);
                assert_eq!(header_of(&response, header::CACHE_CONTROL), REVALIDATE);
                assert!(
                    to_bytes(response.into_body(), usize::MAX)
                        .await
                        .unwrap()
                        .is_empty()
                );
            }
        }

        #[tokio::test]
        async fn only_get_and_head_are_allowed() {
            let head = request(Method::HEAD, "/", HeaderMap::new()).await;
            assert_eq!(head.status(), StatusCode::OK);
            assert_ne!(header_of(&head, header::CONTENT_LENGTH), "0");
            assert!(
                to_bytes(head.into_body(), usize::MAX)
                    .await
                    .unwrap()
                    .is_empty()
            );

            let post = request(Method::POST, "/", HeaderMap::new()).await;
            assert_eq!(post.status(), StatusCode::METHOD_NOT_ALLOWED);
        }
    }
}
