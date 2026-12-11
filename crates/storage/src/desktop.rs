//! Persistence for Desktop & system tray settings (`Settings → Desktop & tray`, #115).
//!
//! Stored as an opaque JSON object; the server owns its schema (`oort_tray::DesktopSettings`).

use async_trait::async_trait;
use oort_agent::StoreError;
use serde_json::Value;
use sqlx::Row;

use crate::SqliteSessionStore;

#[async_trait]
pub trait DesktopSettingsStore: Send + Sync {
    /// The saved settings object (`{}` when never saved).
    async fn get_desktop_settings(&self) -> Result<Value, StoreError>;

    /// Replaces the saved settings object.
    async fn save_desktop_settings(&self, settings: &Value) -> Result<(), StoreError>;
}

#[async_trait]
impl DesktopSettingsStore for SqliteSessionStore {
    async fn get_desktop_settings(&self) -> Result<Value, StoreError> {
        let row = sqlx::query("SELECT settings_json FROM desktop_settings WHERE id = 1")
            .fetch_optional(&self.read_pool)
            .await
            .map_err(|e| StoreError::Backend(e.to_string()))?;
        let raw: String = row.map(|r| r.get("settings_json")).unwrap_or_default();
        Ok(match serde_json::from_str::<Value>(&raw) {
            Ok(v @ Value::Object(_)) => v,
            _ => Value::Object(Default::default()),
        })
    }

    async fn save_desktop_settings(&self, settings: &Value) -> Result<(), StoreError> {
        if !settings.is_object() {
            return Err(StoreError::Backend(
                "desktop settings must be a JSON object".into(),
            ));
        }
        let json =
            serde_json::to_string(settings).map_err(|e| StoreError::Backend(e.to_string()))?;
        self.run_write("save_desktop_settings", || async {
            sqlx::query(
                "INSERT INTO desktop_settings (id, settings_json, updated_at)
             VALUES (1, ?, datetime('now'))
             ON CONFLICT(id) DO UPDATE SET
               settings_json = excluded.settings_json,
               updated_at = excluded.updated_at",
            )
            .bind(&json)
            .execute(&self.write_pool)
            .await
            .map_err(|e| StoreError::Backend(e.to_string()))
        })
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn desktop_settings_roundtrip() {
        let s = SqliteSessionStore::in_memory().await.unwrap();
        assert_eq!(
            s.get_desktop_settings().await.unwrap(),
            serde_json::json!({})
        );
        let v = serde_json::json!({
            "tray_mode": "auto",
            "background_mode": true,
            "launch_at_login": true,
            "open_browser_on_launch": false
        });
        s.save_desktop_settings(&v).await.unwrap();
        assert_eq!(s.get_desktop_settings().await.unwrap(), v);
        assert!(
            s.save_desktop_settings(&serde_json::json!([1]))
                .await
                .is_err()
        );
    }
}
