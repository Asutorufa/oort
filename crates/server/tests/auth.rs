//! Inbound authentication (#108): password login and session cookies, CSRF, API tokens,
//! trusted proxy headers and the login rate limit, through the real listener.

mod common;

use std::net::SocketAddr;
use std::sync::Arc;

use common::temp_dir;
use oort_server::auth::{AuthArgs, AuthConfig, AuthMode, IpNet};
use oort_server::{Protocols, Registry, SessionManager, TlsMode, TlsSettings, router, serve};
use oort_storage::SqliteSessionStore;
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

struct Srv {
    addr: SocketAddr,
    client: Client,
    stop: oneshot::Sender<()>,
}

impl Srv {
    async fn start(tag: &str, auth: AuthConfig) -> Self {
        let dir = temp_dir(tag);
        let protocols = Protocols::from_settings(&TlsSettings {
            mode: TlsMode::Off,
            ..Default::default()
        })
        .unwrap();
        let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
        let builtin = Arc::new(oort_server::tools::builtin_executor(&dir));
        let registry = Registry::new(store.clone(), builtin).with_auth(auth);
        let manager = SessionManager::new(store, Arc::new(registry));
        let app = router(manager.clone(), None);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (stop, stopped) = oneshot::channel::<()>();
        tokio::spawn(serve(listener, app, protocols, async move {
            let _ = stopped.await;
            manager.shutdown().await;
        }));
        Self {
            addr,
            client: Client::new(),
            stop,
        }
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}/api{path}", self.addr)
    }

    fn origin(&self) -> String {
        format!("http://{}", self.addr)
    }

    fn req(&self, method: &str, path: &str) -> reqwest::RequestBuilder {
        self.client.request(method.parse().unwrap(), self.url(path))
    }
}

async fn json_of(r: reqwest::Response) -> Value {
    r.json().await.unwrap()
}

fn password_auth(password: &str) -> AuthConfig {
    AuthArgs {
        password_hash: Some(oort_server::auth::hash_password(password).unwrap()),
        session_ttl_days: 30,
        ..Default::default()
    }
    .resolve()
    .unwrap()
}

fn cookie_of(r: &reqwest::Response) -> String {
    let set = r
        .headers()
        .get("set-cookie")
        .expect("a session cookie")
        .to_str()
        .unwrap()
        .to_string();
    assert!(set.contains("HttpOnly") && set.contains("SameSite=Lax") && set.contains("Path=/"));
    assert!(!set.contains("Secure"), "plain HTTP: no Secure flag");
    set.split(';').next().unwrap().to_string()
}

#[tokio::test]
async fn password_login_cookie_csrf_tokens_and_logout() {
    let s = Srv::start("auth-password", password_auth("hunter2-hunter2")).await;

    // Public endpoints.
    assert_eq!(s.req("GET", "/health").send().await.unwrap().status(), 200);
    let st = json_of(s.req("GET", "/auth/status").send().await.unwrap()).await;
    assert_eq!(st["auth_required"], true);
    assert_eq!(st["authenticated"], false);
    assert_eq!(st["mode"], "password");
    assert_eq!(st["methods"], json!(["password", "token"]));

    // Everything else is closed.
    let r = s.req("GET", "/sessions").send().await.unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(json_of(r).await["code"], "unauthorized");
    assert_eq!(
        s.req("GET", "/sessions/x/events")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        s.req("GET", "/attachments/x")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );

    // A wrong password.
    let r = s
        .req("POST", "/auth/login")
        .json(&json!({ "password": "nope" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    assert!(r.headers().get("set-cookie").is_none());

    // The right one.
    let r = s
        .req("POST", "/auth/login")
        .header("user-agent", "test-agent")
        .json(&json!({ "password": "hunter2-hunter2" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let cookie = cookie_of(&r);
    assert!(cookie.starts_with("oort_session=oort_sess_"));

    let st = json_of(
        s.req("GET", "/auth/status")
            .header("cookie", &cookie)
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(st["authenticated"], true);
    assert_eq!(
        s.req("GET", "/sessions")
            .header("cookie", &cookie)
            .send()
            .await
            .unwrap()
            .status(),
        200
    );

    // Cookie + a foreign origin on a state-changing request: refused.
    let r = s
        .req("POST", "/auth/tokens")
        .header("cookie", &cookie)
        .header("origin", "https://evil.example")
        .json(&json!({ "name": "x" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);

    // From our own page: fine. The token is shown once.
    let r = s
        .req("POST", "/auth/tokens")
        .header("cookie", &cookie)
        .header("origin", s.origin())
        .json(&json!({ "name": "CI Deploy", "expires_in_days": 90 }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let created = json_of(r).await;
    let token = created["token"].as_str().unwrap().to_string();
    assert!(token.starts_with("oort_pat_"));
    assert_eq!(created["prefix"], &token[..13]);
    assert!(created["expires_at"].is_i64());

    // The token works as a Bearer, without CSRF checks.
    let r = s
        .req("GET", "/auth/tokens")
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let list = json_of(r).await;
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert!(list[0].get("token").is_none(), "never listed again");
    assert!(list[0]["last_used_at"].is_i64());
    assert_eq!(
        s.req("GET", "/sessions")
            .bearer_auth("oort_pat_wrong")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );

    // Login sessions: ours is current.
    let sessions = json_of(
        s.req("GET", "/auth/sessions")
            .header("cookie", &cookie)
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(sessions.as_array().unwrap().len(), 1);
    assert_eq!(sessions[0]["current"], true);
    assert_eq!(sessions[0]["user_agent"], "test-agent");
    assert_eq!(sessions[0]["ip"], "127.0.0.1");

    let cfg = json_of(
        s.req("GET", "/auth/config")
            .header("cookie", &cookie)
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(cfg["mode"], "password");
    assert_eq!(cfg["via"], "session");
    assert_eq!(cfg["password_configured"], true);
    assert_eq!(cfg["trusted_proxies"], json!(["127.0.0.1", "::1"]));

    // Revoking the token.
    let id = created["id"].as_str().unwrap();
    assert_eq!(
        s.req("DELETE", &format!("/auth/tokens/{id}"))
            .header("cookie", &cookie)
            .header("sec-fetch-site", "same-origin")
            .send()
            .await
            .unwrap()
            .status(),
        204
    );
    assert_eq!(
        s.req("GET", "/sessions")
            .bearer_auth(&token)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );

    // Logout ends the session.
    let r = s
        .req("POST", "/auth/logout")
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 204);
    assert!(
        r.headers()["set-cookie"]
            .to_str()
            .unwrap()
            .contains("Max-Age=0")
    );
    assert_eq!(
        s.req("GET", "/sessions")
            .header("cookie", &cookie)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );

    // Too many failures lock the address out with Retry-After.
    let mut last = StatusCode::OK;
    for _ in 0..6 {
        last = s
            .req("POST", "/auth/login")
            .json(&json!({ "password": "bad" }))
            .send()
            .await
            .unwrap()
            .status();
    }
    assert_eq!(last, StatusCode::TOO_MANY_REQUESTS);
    let r = s
        .req("POST", "/auth/login")
        .json(&json!({ "password": "hunter2-hunter2" }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        r.status(),
        StatusCode::TOO_MANY_REQUESTS,
        "even the right password"
    );
    assert!(r.headers().get("retry-after").is_some());
    let _ = s.stop.send(());
}

#[tokio::test]
async fn logout_all_and_token_login() {
    let mut auth = password_auth("pw-pw-pw-pw");
    auth.api_tokens = vec!["static-token-0123456789".into()];
    let s = Srv::start("auth-logout-all", auth).await;
    let r = s
        .req("POST", "/auth/login")
        .json(&json!({ "token": "static-token-0123456789" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let a = cookie_of(&r);
    let r = s
        .req("POST", "/auth/login")
        .json(&json!({ "password": "pw-pw-pw-pw" }))
        .send()
        .await
        .unwrap();
    let b = cookie_of(&r);
    assert_eq!(
        s.req("GET", "/sessions")
            .bearer_auth("static-token-0123456789")
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    let r = s
        .req("POST", "/auth/logout-all")
        .header("cookie", &a)
        .send()
        .await
        .unwrap();
    assert_eq!(json_of(r).await["revoked"], 2);
    for c in [a, b] {
        assert_eq!(
            s.req("GET", "/sessions")
                .header("cookie", c)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
    }
    let _ = s.stop.send(());
}

#[tokio::test]
async fn trusted_proxy_header() {
    let auth = AuthArgs {
        mode: Some(AuthMode::Proxy),
        proxy_header: Some("Cf-Access-Authenticated-User-Email".into()),
        session_ttl_days: 30,
        ..Default::default()
    }
    .resolve()
    .unwrap();
    let s = Srv::start("auth-proxy", auth).await;
    let r = s
        .req("GET", "/auth/config")
        .header("cf-access-authenticated-user-email", "me@example.com")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let cfg = json_of(r).await;
    assert_eq!(cfg["via"], "proxy");
    assert_eq!(cfg["proxy_user"], "me@example.com");
    assert_eq!(
        s.req("GET", "/sessions").send().await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    let _ = s.stop.send(());

    // The peer (127.0.0.1) is not a trusted proxy: the header means nothing.
    let auth = AuthArgs {
        mode: Some(AuthMode::Proxy),
        trusted_proxies: vec!["10.0.0.0/8".parse::<IpNet>().unwrap()],
        session_ttl_days: 30,
        ..Default::default()
    }
    .resolve()
    .unwrap();
    let s = Srv::start("auth-proxy-untrusted", auth).await;
    assert_eq!(
        s.req("GET", "/sessions")
            .header("remote-user", "me")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let _ = s.stop.send(());
}

#[tokio::test]
async fn no_auth_by_default() {
    let s = Srv::start("auth-none", AuthConfig::default()).await;
    let st = json_of(s.req("GET", "/auth/status").send().await.unwrap()).await;
    assert_eq!(st["auth_required"], false);
    assert_eq!(st["authenticated"], true);
    assert_eq!(st["mode"], "none");
    assert_eq!(
        s.req("GET", "/sessions").send().await.unwrap().status(),
        200
    );
    let _ = s.stop.send(());
}
