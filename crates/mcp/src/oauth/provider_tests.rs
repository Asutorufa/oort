//! [`OAuthTokenProvider`] against a token endpoint that rotates refresh tokens.

use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use async_trait::async_trait;
use mockito::Matcher;
use oort_agent::{OAuthClientSource, OAuthStatus, OAuthTokenRecord, OAuthTokenStore, StoreError};

use super::{OAuthTokenProvider, now_ms};
use crate::transport::{TokenProvider, TransportError};

#[derive(Default)]
struct MemStore(StdMutex<Option<OAuthTokenRecord>>);

impl MemStore {
    fn get(&self) -> OAuthTokenRecord {
        self.0.lock().unwrap().clone().unwrap()
    }
}

#[async_trait]
impl OAuthTokenStore for MemStore {
    async fn get_oauth_token(&self, _: &str) -> Result<Option<OAuthTokenRecord>, StoreError> {
        Ok(self.0.lock().unwrap().clone())
    }
    async fn put_oauth_token(&self, rec: &OAuthTokenRecord) -> Result<(), StoreError> {
        *self.0.lock().unwrap() = Some(rec.clone());
        Ok(())
    }
    async fn delete_oauth_token(&self, _: &str) -> Result<(), StoreError> {
        *self.0.lock().unwrap() = None;
        Ok(())
    }
}

/// A provider whose stored access token `at_1` (refresh token `rt_1`) is expired or not.
fn setup(server: &mockito::Server, expired: bool) -> (Arc<MemStore>, Arc<OAuthTokenProvider>) {
    let now = now_ms();
    let store = Arc::new(MemStore::default());
    *store.0.lock().unwrap() = Some(OAuthTokenRecord {
        server_id: "s".into(),
        issuer: server.url(),
        resource: "https://h/mcp".into(),
        token_endpoint: format!("{}/token", server.url()),
        registration_endpoint: None,
        client_id: "c".into(),
        client_secret: None,
        client_source: OAuthClientSource::Dcr,
        redirect_uri: String::new(),
        access_token: Some("at_1".into()),
        refresh_token: Some("rt_1".into()),
        expires_at: Some(if expired { now - 1000 } else { now + 3_600_000 }),
        scopes: String::new(),
        status: OAuthStatus::Connected,
        updated_at: now,
    });
    let provider = Arc::new(OAuthTokenProvider::new("s", store.clone()));
    (store, provider)
}

const ROTATED: &str = r#"{"access_token":"at_2","refresh_token":"rt_2","expires_in":3600}"#;

fn refresh_with(rt: &str) -> Matcher {
    Matcher::AllOf(vec![
        Matcher::UrlEncoded("grant_type".into(), "refresh_token".into()),
        Matcher::UrlEncoded("refresh_token".into(), rt.into()),
    ])
}

#[tokio::test]
async fn transient_failure_keeps_authorization() {
    let mut s = mockito::Server::new_async().await;
    let (store, provider) = setup(&s, true);
    for status in [503, 502, 429] {
        let down = s
            .mock("POST", "/token")
            .with_status(status)
            .with_body("try later")
            .expect(1)
            .create_async()
            .await;
        let err = provider.token().await.unwrap_err();
        assert!(matches!(err, TransportError::Io(_)), "{status}: {err}");
        down.assert_async().await;
        down.remove_async().await;
        let rec = store.get();
        assert_eq!(rec.status, OAuthStatus::Connected);
        assert_eq!(rec.refresh_token.as_deref(), Some("rt_1"));
    }

    // Nothing listens there: a network error is transient too.
    let mut rec = store.get();
    rec.token_endpoint = "http://127.0.0.1:1/token".into();
    store.put_oauth_token(&rec).await.unwrap();
    assert!(matches!(provider.token().await, Err(TransportError::Io(_))));
    assert_eq!(store.get().status, OAuthStatus::Connected);

    // Once the endpoint is back, the stored grant still works.
    rec.token_endpoint = format!("{}/token", s.url());
    store.put_oauth_token(&rec).await.unwrap();
    let ok = s
        .mock("POST", "/token")
        .match_body(refresh_with("rt_1"))
        .with_body(ROTATED)
        .expect(1)
        .create_async()
        .await;
    assert_eq!(provider.token().await.unwrap(), "at_2");
    ok.assert_async().await;
    assert_eq!(store.get().refresh_token.as_deref(), Some("rt_2"));
}

#[tokio::test]
async fn rejected_grant_requires_reauthorization() {
    let mut s = mockito::Server::new_async().await;
    let (store, provider) = setup(&s, true);
    let m = s
        .mock("POST", "/token")
        .with_status(400)
        .with_body(r#"{"error":"invalid_grant"}"#)
        .expect(1)
        .create_async()
        .await;
    assert!(matches!(
        provider.token().await,
        Err(TransportError::Unauthorized)
    ));
    assert_eq!(store.get().status, OAuthStatus::AuthRequired);
    // No further refresh attempts until the user authorizes again.
    assert!(matches!(
        provider.token().await,
        Err(TransportError::Unauthorized)
    ));
    m.assert_async().await;
}

#[tokio::test]
async fn concurrent_callers_share_one_refresh() {
    let mut s = mockito::Server::new_async().await;
    let (store, provider) = setup(&s, true);
    let m = s
        .mock("POST", "/token")
        .match_body(refresh_with("rt_1"))
        .with_body(ROTATED)
        .expect(1)
        .create_async()
        .await;
    let calls = (0..8).map(|_| {
        let p = provider.clone();
        tokio::spawn(async move { p.token().await })
    });
    for r in futures_util::future::join_all(calls).await {
        assert_eq!(r.unwrap().unwrap(), "at_2");
    }
    m.assert_async().await;
    assert_eq!(store.get().refresh_token.as_deref(), Some("rt_2"));
}

#[tokio::test]
async fn concurrent_401s_for_one_token_refresh_once() {
    let mut s = mockito::Server::new_async().await;
    let (_store, provider) = setup(&s, false);
    let m = s
        .mock("POST", "/token")
        .match_body(refresh_with("rt_1"))
        .with_body(ROTATED)
        .expect(1)
        .create_async()
        .await;
    // A 401 for a token that is not the stored one changes nothing.
    provider.invalidate("at_0").await;
    assert_eq!(provider.token().await.unwrap(), "at_1");

    // Two requests sent `at_1` and both got a 401.
    provider.invalidate("at_1").await;
    assert_eq!(provider.token().await.unwrap(), "at_2");
    provider.invalidate("at_1").await;
    assert_eq!(provider.token().await.unwrap(), "at_2");
    m.assert_async().await;
}

#[tokio::test]
async fn cancelled_caller_still_stores_the_rotated_token() {
    let mut s = mockito::Server::new_async().await;
    let (store, provider) = setup(&s, true);
    let m = s
        .mock("POST", "/token")
        .match_body(refresh_with("rt_1"))
        .with_chunked_body(|w| {
            std::thread::sleep(Duration::from_millis(300));
            w.write_all(ROTATED.as_bytes())
        })
        .expect(1)
        .create_async()
        .await;
    // The caller gives up (a connect timeout) while the authorization server rotates.
    let r = tokio::time::timeout(Duration::from_millis(50), provider.token()).await;
    assert!(r.is_err(), "the caller timed out");

    // The next caller waits for that refresh instead of presenting `rt_1` again.
    assert_eq!(provider.token().await.unwrap(), "at_2");
    assert_eq!(store.get().refresh_token.as_deref(), Some("rt_2"));
    m.assert_async().await;
}
