//! [`OAuthTokenProvider`]: bearer tokens for one MCP server from an [`OAuthTokenStore`],
//! refreshed before expiry and after a `401`.
//!
//! Authorization servers that rotate refresh tokens and detect reuse (OAuth 2.1) revoke the
//! whole grant when an already-rotated refresh token is presented again. So:
//! - refreshes for one server are serialized (share one provider per server);
//! - a refresh and the write of its result run in a detached task that holds the lock, so a
//!   caller that is cancelled (a connect timeout) never loses a rotated token;
//! - `invalidate` names the rejected token, and only that token forces a refresh: requests
//!   that failed with the same token share one refresh;
//! - only a rejection by the authorization server marks the server `auth_required`; network
//!   errors and server errors leave it connected for the next attempt.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use oort_agent::{OAuthStatus, OAuthTokenRecord, OAuthTokenStore};
use tokio::sync::{Mutex, OwnedMutexGuard};

use super::{Client, REFRESH_SKEW_MS, apply_tokens, now_ms, refresh};
use crate::transport::{TokenProvider, TransportError};

/// Bearer tokens for one MCP server from the token store, refreshed when needed.
///
/// Use one provider per server (clones of one `Arc`): refreshes are serialized per provider.
pub struct OAuthTokenProvider {
    inner: Arc<Inner>,
    /// Serializes refreshes. Holds the access token a server rejected with a `401` (if it is
    /// still the stored one, the next `token()` refreshes even though it looks valid).
    rejected: Arc<Mutex<Option<String>>>,
}

struct Inner {
    server_id: String,
    store: Arc<dyn OAuthTokenStore>,
    http: reqwest::Client,
}

impl OAuthTokenProvider {
    pub fn new(server_id: impl Into<String>, store: Arc<dyn OAuthTokenStore>) -> Self {
        Self {
            inner: Arc::new(Inner {
                server_id: server_id.into(),
                store,
                http: reqwest::Client::builder()
                    .timeout(Duration::from_secs(30))
                    .build()
                    .unwrap_or_default(),
            }),
            rejected: Arc::new(Mutex::new(None)),
        }
    }

    pub fn server_id(&self) -> &str {
        &self.inner.server_id
    }
}

impl Inner {
    async fn mark_auth_required(&self, mut rec: OAuthTokenRecord, why: &str) -> TransportError {
        tracing::warn!(server = %self.server_id, reason = %why, "MCP OAuth: re-authorization required");
        rec.status = OAuthStatus::AuthRequired;
        rec.updated_at = now_ms();
        let _ = self.store.put_oauth_token(&rec).await;
        TransportError::Unauthorized
    }

    /// Refreshes and stores the result, holding the refresh lock throughout. Runs detached
    /// from the caller so that cancelling the caller cannot drop a rotated refresh token.
    async fn refresh(
        &self,
        rec: OAuthTokenRecord,
        refresh_token: String,
        mut rejected: OwnedMutexGuard<Option<String>>,
    ) -> Result<String, TransportError> {
        let client = Client {
            client_id: rec.client_id.clone(),
            client_secret: rec.client_secret.clone(),
        };
        match refresh(
            &self.http,
            &rec.token_endpoint,
            &client,
            &refresh_token,
            &rec.resource,
        )
        .await
        {
            Ok(t) => {
                let mut rec = rec;
                apply_tokens(&mut rec, t, now_ms());
                self.store
                    .put_oauth_token(&rec)
                    .await
                    .map_err(|e| TransportError::Io(e.to_string()))?;
                *rejected = None;
                tracing::info!(server = %self.server_id, "MCP OAuth token refreshed");
                Ok(rec.access_token.unwrap_or_default())
            }
            Err(e) if e.is_transient() => {
                tracing::warn!(server = %self.server_id, error = %e, "MCP OAuth token refresh failed; will retry");
                Err(TransportError::Io(format!(
                    "OAuth token refresh failed: {e}"
                )))
            }
            Err(e) => Err(self.mark_auth_required(rec, &e.to_string()).await),
        }
    }
}

#[async_trait]
impl TokenProvider for OAuthTokenProvider {
    async fn token(&self) -> Result<String, TransportError> {
        let mut rejected = self.rejected.clone().lock_owned().await;
        let rec = self
            .inner
            .store
            .get_oauth_token(&self.inner.server_id)
            .await
            .map_err(|e| TransportError::Io(e.to_string()))?
            .ok_or(TransportError::Unauthorized)?;
        if rec.status == OAuthStatus::AuthRequired {
            return Err(TransportError::Unauthorized);
        }
        let is_rejected = rejected.is_some() && *rejected == rec.access_token;
        if !is_rejected {
            // Someone already replaced the rejected token.
            *rejected = None;
        }
        let expiring = rec
            .expires_at
            .is_some_and(|at| at - REFRESH_SKEW_MS <= now_ms());
        if let Some(token) = &rec.access_token
            && !expiring
            && !is_rejected
        {
            return Ok(token.clone());
        }
        let Some(refresh_token) = rec.refresh_token.clone() else {
            return Err(self
                .inner
                .mark_auth_required(rec, "token expired and no refresh token")
                .await);
        };
        let inner = self.inner.clone();
        tokio::spawn(async move { inner.refresh(rec, refresh_token, rejected).await })
            .await
            .map_err(|e| TransportError::Io(format!("OAuth token refresh task: {e}")))?
    }

    /// Called after a `401` for `failed_token`: the next `token()` refreshes if that token is
    /// still the stored one, and returns the newer one if another caller already refreshed.
    async fn invalidate(&self, failed_token: &str) {
        *self.rejected.lock().await = Some(failed_token.to_string());
    }
}
