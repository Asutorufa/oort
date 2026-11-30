//! Plain HTTP and HTTPS on one port: protocol detection, HTTP/2 and SSE, the `required`
//! redirect, stalled connections and shutdown.

mod common;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use common::*;
use oort_server::{Protocols, Registry, SessionManager, TlsMode, TlsSettings, router, serve};
use oort_storage::SqliteSessionStore;
use reqwest::{Certificate, Client, ClientBuilder, StatusCode, Version};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

struct Dual {
    addr: SocketAddr,
    cert: Certificate,
    manager: Arc<SessionManager>,
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

async fn start(tag: &str, mode: TlsMode, handshake_timeout: Duration) -> Dual {
    let dir = temp_dir(tag);
    let settings = TlsSettings {
        mode,
        dir: Some(dir.clone()),
        ..Default::default()
    };
    // `off` creates no certificate; the clients still need one to trust.
    Protocols::from_settings(&TlsSettings {
        mode: TlsMode::Auto,
        ..settings.clone()
    })
    .unwrap();
    let cert = Certificate::from_pem(&std::fs::read(dir.join("cert.pem")).unwrap()).unwrap();
    let protocols = Protocols::from_settings(&settings)
        .unwrap()
        .with_handshake_timeout(handshake_timeout);

    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let builtin = Arc::new(oort_server::tools::builtin_executor(&dir));
    let manager = SessionManager::new(store.clone(), Arc::new(Registry::new(store, builtin)));
    let app = router(manager.clone(), None);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (stop, stopped) = oneshot::channel::<()>();
    let on_stop = manager.clone();
    let task = tokio::spawn(serve(listener, app, protocols, async move {
        let _ = stopped.await;
        on_stop.shutdown().await;
    }));
    Dual {
        addr,
        cert,
        manager,
        stop,
        task,
    }
}

impl Dual {
    fn url(&self, scheme: &str, path: &str) -> String {
        format!("{scheme}://{}{path}", self.addr)
    }

    fn builder(&self) -> ClientBuilder {
        Client::builder().tls_certs_only([self.cert.clone()])
    }

    /// One client per protocol: (name, scheme, expected version, client).
    fn clients(&self) -> Vec<(&'static str, &'static str, Version, Client)> {
        let build = |b: ClientBuilder| b.build().unwrap();
        vec![
            ("http/1.1", "http", Version::HTTP_11, build(self.builder())),
            (
                "h2c",
                "http",
                Version::HTTP_2,
                build(self.builder().http2_prior_knowledge()),
            ),
            (
                "tls http/1.1",
                "https",
                Version::HTTP_11,
                build(self.builder().http1_only()),
            ),
            // Negotiated with ALPN.
            ("tls h2", "https", Version::HTTP_2, build(self.builder())),
        ]
    }

    async fn stop(self) {
        let _ = self.stop.send(());
        tokio::time::timeout(Duration::from_secs(5), self.task)
            .await
            .expect("shutdown did not finish")
            .unwrap();
    }
}

#[tokio::test]
async fn health_and_sse_over_every_protocol_on_one_port() {
    let s = start("tls-dual", TlsMode::Auto, Duration::from_secs(10)).await;
    let created: Value = Client::new()
        .post(s.url("http", "/api/sessions"))
        .json(&json!({ "provider_id": "mock", "title": "t" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let events = format!("/api/sessions/{}/events", created["id"].as_str().unwrap());

    for (name, scheme, version, client) in s.clients() {
        let r = client
            .get(s.url(scheme, "/api/health"))
            .send()
            .await
            .unwrap_or_else(|e| panic!("{name}: {e:?}"));
        assert_eq!(r.status(), StatusCode::OK, "{name}");
        assert_eq!(r.version(), version, "{name}");

        let r = client.get(s.url(scheme, &events)).send().await.unwrap();
        assert_eq!(r.headers()["content-type"], "text/event-stream", "{name}");
        let got = read_sse(r, |e| !e.is_empty()).await;
        assert!(!got.is_empty(), "{name}: no event");
    }
    s.stop().await;
}

#[tokio::test]
async fn required_mode_redirects_plain_http() {
    let s = start("tls-required", TlsMode::Required, Duration::from_secs(10)).await;
    for (name, scheme, _, _) in s.clients() {
        let b = s.builder().redirect(reqwest::redirect::Policy::none());
        let client = match name {
            "h2c" => b.http2_prior_knowledge(),
            _ => b,
        }
        .build()
        .unwrap();
        let r = client
            .post(s.url(scheme, "/api/sessions/search?q=a%20b"))
            .send()
            .await
            .unwrap();
        if scheme == "http" {
            assert_eq!(r.status(), StatusCode::PERMANENT_REDIRECT, "{name}");
            assert_eq!(
                r.headers()["location"],
                s.url("https", "/api/sessions/search?q=a%20b").as_str(),
                "{name}"
            );
        } else {
            // Reaches the API (this route has no POST).
            assert_eq!(r.status(), StatusCode::METHOD_NOT_ALLOWED, "{name}");
        }
    }
    // The redirect leads to a working address.
    let r = s
        .builder()
        .build()
        .unwrap()
        .get(s.url("http", "/api/health"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(r.url().scheme(), "https");
    s.stop().await;
}

#[tokio::test]
async fn off_mode_serves_plain_http_only() {
    let s = start("tls-off", TlsMode::Off, Duration::from_secs(10)).await;
    let client = s.builder().build().unwrap();
    let r = client.get(s.url("http", "/api/health")).send().await;
    assert_eq!(r.unwrap().status(), StatusCode::OK);
    let r = client.get(s.url("https", "/api/health")).send().await;
    assert!(r.is_err());
    s.stop().await;
}

/// Waits for the server to close the connection.
async fn closed(mut stream: TcpStream) {
    let mut buf = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut buf))
        .await
        .expect("connection left open")
        .ok();
}

#[tokio::test]
async fn stalled_connections_time_out() {
    let s = start("tls-stall", TlsMode::Auto, Duration::from_millis(200)).await;
    // Nothing sent: stalls while peeking.
    closed(TcpStream::connect(s.addr).await.unwrap()).await;
    // The start of a ClientHello, then nothing: stalls in the handshake.
    for hello in [&[0x16][..], &[0x16, 0x03, 0x01]] {
        let mut stream = TcpStream::connect(s.addr).await.unwrap();
        stream.write_all(hello).await.unwrap();
        closed(stream).await;
    }
    // The listener is unaffected.
    let r = reqwest::get(s.url("http", "/api/health")).await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    s.stop().await;
}

#[tokio::test]
async fn shutdown_does_not_wait_for_idle_stalled_or_streaming_connections() {
    let s = start("tls-shutdown", TlsMode::Auto, Duration::from_secs(60)).await;
    let silent = TcpStream::connect(s.addr).await.unwrap();
    let mut handshaking = TcpStream::connect(s.addr).await.unwrap();
    handshaking.write_all(&[0x16, 0x03]).await.unwrap();

    // Keep-alive clients and an open event stream.
    let created: Value = Client::new()
        .post(s.url("http", "/api/sessions"))
        .json(&json!({ "provider_id": "mock", "title": "t" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let events = format!("/api/sessions/{}/events", created["id"].as_str().unwrap());
    let mut open = Vec::new();
    for (_, scheme, _, client) in s.clients() {
        let r = client.get(s.url(scheme, &events)).send().await.unwrap();
        open.push((client, r));
    }

    let (manager, addr) = (s.manager.clone(), s.addr);
    s.stop().await;
    assert!(manager.closing().is_cancelled());
    closed(silent).await;
    closed(handshaking).await;
    assert!(TcpStream::connect(addr).await.is_err(), "still listening");
}
