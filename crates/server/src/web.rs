//! Web UI delivery: a folder on disk (`--web-dist`), the copy embedded in the binary
//! (feature `embed-web`), or none (API only).

use std::path::Path;

use axum::Router;
use tower_http::services::{ServeDir, ServeFile};

/// Mounts the web UI as the router's fallback, so every route registered on `app` wins.
pub(crate) fn mount(app: Router, web_dist: Option<&Path>) -> Router {
    if let Some(dist) = web_dist {
        tracing::info!("Serving web UI from filesystem: {}", dist.display());
    } else if cfg!(feature = "embed-web") {
        tracing::info!("Serving embedded web UI");
    } else {
        tracing::info!("Web UI disabled (pass --web-dist or build with --features embed-web)");
    }
    files(app, web_dist)
}

/// [`mount`] without a word in the log.
pub(crate) fn files(app: Router, web_dist: Option<&Path>) -> Router {
    if let Some(dist) = web_dist {
        let index = dist.join("index.html");
        return app.fallback_service(ServeDir::new(dist).fallback(ServeFile::new(index)));
    }
    #[cfg(feature = "embed-web")]
    return app.fallback(embedded::serve);
    #[cfg(not(feature = "embed-web"))]
    app
}

/// Whether the UI [`files`] serves has the file `name`.
pub(crate) fn has_file(web_dist: Option<&Path>, name: &str) -> bool {
    if let Some(dist) = web_dist {
        return dist.join(name).is_file();
    }
    #[cfg(feature = "embed-web")]
    return embedded::has(name);
    #[cfg(not(feature = "embed-web"))]
    false
}

#[cfg(feature = "embed-web")]
mod embedded {
    use std::fmt::Write as _;
    use std::io::Read as _;
    use std::path::Path;

    use axum::body::{Body, Bytes};
    use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
    use axum::response::{IntoResponse, Response};
    use flate2::read::GzDecoder;

    /// A file of `web/dist`.
    #[derive(Clone)]
    struct Asset {
        /// Of the uncompressed file.
        sha256: [u8; 32],
        /// Length of the uncompressed file.
        raw_len: usize,
        /// Whether `data` is gzip. Not brotli: browsers only accept that over HTTPS and on
        /// localhost, and plain HTTP on the LAN is served too.
        gzip: bool,
        data: Bytes,
    }

    /// An [`Asset`] in the table `build.rs` writes.
    #[cfg(web_packed)]
    struct Packed {
        path: &'static str,
        sha256: [u8; 32],
        raw_len: usize,
        gzip: bool,
        data: &'static [u8],
    }

    /// `web/dist` at build time, sorted by path.
    #[cfg(web_packed)]
    static PACKED: &[Packed] = include!(concat!(env!("OUT_DIR"), "/web_assets.rs"));

    #[cfg(web_packed)]
    fn find(path: &str) -> Option<Asset> {
        let index = PACKED.binary_search_by_key(&path, |file| file.path).ok()?;
        let file = &PACKED[index];
        Some(Asset {
            sha256: file.sha256,
            raw_len: file.raw_len,
            gzip: file.gzip,
            data: Bytes::from_static(file.data),
        })
    }

    /// Debug builds read the folder, so a frontend build shows up without a Rust one.
    #[cfg(not(web_packed))]
    fn find(path: &str) -> Option<Asset> {
        use std::path::Component;

        use sha2::{Digest, Sha256};

        let inside = Path::new(path)
            .components()
            .all(|part| matches!(part, Component::Normal(_)));
        if !inside {
            return None;
        }
        let data = std::fs::read(Path::new(DIST).join(path)).ok()?;
        Some(Asset {
            sha256: Sha256::digest(&data).into(),
            raw_len: data.len(),
            gzip: false,
            data: data.into(),
        })
    }

    #[cfg(any(test, not(web_packed)))]
    const DIST: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../web/dist");

    pub(super) fn has(path: &str) -> bool {
        find(path).is_some()
    }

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

        let name = if path.is_empty() { INDEX } else { path };
        if let Some(asset) = find(name) {
            return respond(name, asset, &method, &headers);
        }
        match find(INDEX) {
            Some(index) if is_client_route(name) => respond(INDEX, index, &method, &headers),
            _ => StatusCode::NOT_FOUND.into_response(),
        }
    }

    fn respond(name: &str, asset: Asset, method: &Method, request: &HeaderMap) -> Response {
        let etag = etag(&asset.sha256);
        let cache = if name.starts_with("assets/") {
            IMMUTABLE
        } else {
            REVALIDATE
        };
        let mut response = Response::new(Body::empty());
        let matches = not_modified(request, &etag);
        let headers = response.headers_mut();
        headers.insert(header::ETAG, ascii(etag));
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
        if asset.gzip {
            headers.insert(
                header::VARY,
                HeaderValue::from_name(header::ACCEPT_ENCODING),
            );
        }
        if matches {
            *response.status_mut() = StatusCode::NOT_MODIFIED;
            return response;
        }

        headers.insert(header::CONTENT_TYPE, ascii(content_type(name)));
        // The compression layer leaves a response with an encoding alone, and still compresses
        // an unpacked one for a client that takes brotli only.
        let as_stored = !asset.gzip || accepts_gzip(request);
        if asset.gzip && as_stored {
            headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
        }
        let length = if as_stored {
            asset.data.len()
        } else {
            asset.raw_len
        };
        headers.insert(header::CONTENT_LENGTH, length.into());
        if method != Method::HEAD {
            *response.body_mut() = Body::from(if as_stored {
                asset.data
            } else {
                unpack(&asset)
            });
        }
        response
    }

    fn unpack(asset: &Asset) -> Bytes {
        let mut raw = Vec::with_capacity(asset.raw_len);
        GzDecoder::new(&asset.data[..])
            .read_to_end(&mut raw)
            .expect("build.rs packed valid gzip");
        raw.into()
    }

    fn content_type(name: &str) -> String {
        if name.ends_with(".webmanifest") {
            return "application/manifest+json; charset=utf-8".to_owned();
        }
        let mime = mime_guess::from_path(name).first_or_octet_stream();
        if mime.essence_str() == "text/html" {
            "text/html; charset=utf-8".to_owned()
        } else {
            mime.to_string()
        }
    }

    fn ascii(value: String) -> HeaderValue {
        HeaderValue::try_from(value).expect("tags and media types are ASCII")
    }

    /// Whether `Accept-Encoding` allows gzip: by name, else by `*`, and not with `q=0`
    /// (RFC 9110 §12.5.3). Without the header the plain file is the safe answer.
    fn accepts_gzip(headers: &HeaderMap) -> bool {
        let mut wildcard = false;
        for item in headers
            .get_all(header::ACCEPT_ENCODING)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .flat_map(|value| value.split(','))
        {
            let mut parts = item.split(';').map(str::trim);
            let coding = parts.next().unwrap_or_default();
            let allowed = parts
                .filter_map(|param| param.split_once('='))
                .find(|(name, _)| name.trim().eq_ignore_ascii_case("q"))
                .is_none_or(|(_, q)| q.trim().parse::<f32>().is_ok_and(|q| q > 0.0));
            if coding.eq_ignore_ascii_case("gzip") || coding.eq_ignore_ascii_case("x-gzip") {
                return allowed;
            }
            if coding == "*" {
                wildcard = allowed;
            }
        }
        wildcard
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
        use flate2::Compression;
        use flate2::write::GzEncoder;
        use std::io::Write as _;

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

        /// Paths of the files in `web/dist`, relative to it.
        fn dist_files() -> Vec<String> {
            fn walk(dir: &Path, files: &mut Vec<String>) {
                for entry in std::fs::read_dir(dir).unwrap() {
                    let path = entry.unwrap().path();
                    if path.is_dir() {
                        walk(&path, files);
                    } else {
                        let name = path.strip_prefix(DIST).unwrap().to_str().unwrap();
                        files.push(name.replace('\\', "/"));
                    }
                }
            }
            let mut files = Vec::new();
            walk(Path::new(DIST), &mut files);
            files
        }

        const SCRIPT: &str = "assets/app-1.js";

        /// A script as `build.rs` packs it (debug builds have no packed files), and its text.
        fn packed() -> (Asset, Vec<u8>) {
            let raw = b"console.log('oort');\n".repeat(200);
            let mut encoder = GzEncoder::new(Vec::new(), Compression::best());
            encoder.write_all(&raw).unwrap();
            let asset = Asset {
                sha256: [7; 32],
                raw_len: raw.len(),
                gzip: true,
                data: encoder.finish().unwrap().into(),
            };
            (asset, raw)
        }

        fn accept(encoding: &str) -> HeaderMap {
            let mut headers = HeaderMap::new();
            headers.insert(header::ACCEPT_ENCODING, encoding.parse().unwrap());
            headers
        }

        async fn body_of(response: Response) -> Bytes {
            to_bytes(response.into_body(), usize::MAX).await.unwrap()
        }

        #[tokio::test]
        async fn packed_asset_is_sent_as_stored_when_gzip_is_accepted() {
            let (asset, _) = packed();
            let response = respond(SCRIPT, asset.clone(), &Method::GET, &accept("gzip, br"));
            assert_eq!(header_of(&response, header::CONTENT_ENCODING), "gzip");
            assert_eq!(header_of(&response, header::VARY), "accept-encoding");
            assert_eq!(header_of(&response, header::CACHE_CONTROL), IMMUTABLE);
            assert_eq!(
                header_of(&response, header::CONTENT_LENGTH),
                asset.data.len().to_string()
            );
            let body = body_of(response).await;
            assert_eq!(body.as_ptr(), asset.data.as_ptr(), "not copied");
            assert_eq!(body, asset.data);
        }

        #[tokio::test]
        async fn packed_asset_is_unpacked_when_gzip_is_not_accepted() {
            let (asset, raw) = packed();
            for headers in [HeaderMap::new(), accept("identity"), accept("gzip;q=0, br")] {
                let response = respond(SCRIPT, asset.clone(), &Method::GET, &headers);
                assert!(!response.headers().contains_key(header::CONTENT_ENCODING));
                assert_eq!(header_of(&response, header::VARY), "accept-encoding");
                assert_eq!(
                    header_of(&response, header::CONTENT_LENGTH),
                    raw.len().to_string()
                );
                assert_eq!(body_of(response).await, raw);
            }
        }

        #[tokio::test]
        async fn head_and_not_modified_have_the_headers_of_a_get_without_its_body() {
            let (asset, _) = packed();
            for headers in [accept("gzip"), HeaderMap::new()] {
                let get = respond(SCRIPT, asset.clone(), &Method::GET, &headers);
                let head = respond(SCRIPT, asset.clone(), &Method::HEAD, &headers);
                assert_eq!(head.status(), StatusCode::OK);
                assert_eq!(head.headers(), get.headers());
                assert!(body_of(head).await.is_empty());
            }

            let mut headers = accept("gzip");
            headers.insert(header::IF_NONE_MATCH, ascii(etag(&asset.sha256)));
            let response = respond(SCRIPT, asset, &Method::GET, &headers);
            assert_eq!(response.status(), StatusCode::NOT_MODIFIED);
            assert_eq!(header_of(&response, header::VARY), "accept-encoding");
            assert!(!response.headers().contains_key(header::CONTENT_ENCODING));
            assert!(body_of(response).await.is_empty());
        }

        #[test]
        fn accept_encoding_decides_on_gzip() {
            for yes in [
                "gzip",
                "GZIP",
                "x-gzip",
                "gzip, deflate, br, zstd",
                "br;q=1.0, gzip;q=0.8, *;q=0.1",
                "deflate, *",
                "*;q=0, gzip",
            ] {
                assert!(accepts_gzip(&accept(yes)), "{yes}");
            }
            for no in [
                "",
                "br",
                "identity",
                "gzip;q=0",
                "gzip; Q=0.000",
                "*, gzip;q=0",
                "gzip;q=0, *",
                "*;q=0",
                "gzip;q=oops",
            ] {
                assert!(!accepts_gzip(&accept(no)), "{no}");
            }
            assert!(!accepts_gzip(&HeaderMap::new()));
        }

        /// In a release build this checks what `build.rs` packed.
        #[test]
        fn every_file_is_found_with_its_content() {
            use sha2::{Digest, Sha256};

            let files = dist_files();
            #[cfg(web_packed)]
            assert_eq!(files.len(), PACKED.len());
            for name in files {
                let raw = std::fs::read(Path::new(DIST).join(&name)).unwrap();
                let asset = find(&name).unwrap_or_else(|| panic!("{name} is missing"));
                assert_eq!(asset.raw_len, raw.len(), "{name}");
                assert_eq!(asset.sha256[..], Sha256::digest(&raw)[..], "{name}");
                let data = if asset.gzip {
                    unpack(&asset)
                } else {
                    asset.data
                };
                assert!(data == raw, "{name}");
            }
            for outside in ["../package.json", "assets/../../package.json", "assets"] {
                assert!(find(outside).is_none(), "{outside}");
            }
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
            let name = dist_files()
                .into_iter()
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
