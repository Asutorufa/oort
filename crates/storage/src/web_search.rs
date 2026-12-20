//! Settings of the built-in `web_search` tool (#262).

use async_trait::async_trait;
use oort_agent::StoreError;
use serde::{Deserialize, Serialize};

use crate::{SqliteSessionStore, classify};

/// The stored settings; `api_key` is a literal or `env:NAME` (masked by the API).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow)]
pub struct WebSearchSettings {
    /// `auto`, `duckduckgo`, `tavily`, `brave`, `searxng`, `serper`, `google` or `disabled`.
    pub provider: String,
    pub api_key: Option<String>,
    pub base_url: Option<String>,
    /// Google Custom Search's Search Engine ID (`cx`).
    #[serde(default)]
    pub search_engine_id: Option<String>,
}

impl Default for WebSearchSettings {
    fn default() -> Self {
        Self {
            provider: "auto".into(),
            api_key: None,
            base_url: None,
            search_engine_id: None,
        }
    }
}

#[async_trait]
pub trait WebSearchStore: Send + Sync {
    async fn get_web_search_settings(&self) -> Result<WebSearchSettings, StoreError>;
    async fn save_web_search_settings(
        &self,
        settings: &WebSearchSettings,
    ) -> Result<WebSearchSettings, StoreError>;
}

#[async_trait]
impl WebSearchStore for SqliteSessionStore {
    async fn get_web_search_settings(&self) -> Result<WebSearchSettings, StoreError> {
        Ok(sqlx::query_as(
            "SELECT provider, api_key, base_url, search_engine_id FROM web_search_settings \
             WHERE id = 1",
        )
        .fetch_optional(&self.read_pool)
        .await
        .map_err(classify)?
        .unwrap_or_default())
    }

    async fn save_web_search_settings(
        &self,
        s: &WebSearchSettings,
    ) -> Result<WebSearchSettings, StoreError> {
        sqlx::query(
            "INSERT INTO web_search_settings \
             (id, provider, api_key, base_url, search_engine_id, updated_at) \
             VALUES (1, ?, ?, ?, ?, strftime('%Y-%m-%dT%H:%M:%fZ', 'now')) \
             ON CONFLICT (id) DO UPDATE SET provider = excluded.provider, \
             api_key = excluded.api_key, base_url = excluded.base_url, \
             search_engine_id = excluded.search_engine_id, updated_at = excluded.updated_at",
        )
        .bind(&s.provider)
        .bind(&s.api_key)
        .bind(&s.base_url)
        .bind(&s.search_engine_id)
        .execute(&self.write_pool)
        .await
        .map_err(classify)?;
        self.get_web_search_settings().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn settings_default_round_trip_and_are_checked() {
        let s = SqliteSessionStore::in_memory().await.unwrap();
        assert_eq!(
            s.get_web_search_settings().await.unwrap(),
            WebSearchSettings::default()
        );
        let saved = WebSearchSettings {
            provider: "tavily".into(),
            api_key: Some("env:TAVILY_API_KEY".into()),
            base_url: None,
            search_engine_id: None,
        };
        assert_eq!(s.save_web_search_settings(&saved).await.unwrap(), saved);
        for provider in ["serper", "google"] {
            let google = WebSearchSettings {
                provider: provider.into(),
                api_key: Some("env:GOOGLE_SEARCH_API_KEY".into()),
                search_engine_id: Some("a1b2c3:xyz".into()),
                ..saved.clone()
            };
            assert_eq!(s.save_web_search_settings(&google).await.unwrap(), google);
        }
        let bad = WebSearchSettings {
            provider: "bing".into(),
            ..saved
        };
        assert!(s.save_web_search_settings(&bad).await.is_err());
    }
}
