//! Persistence for speech-to-text (voice input) and text-to-speech (voice output) preferences.

use async_trait::async_trait;
use oort_agent::StoreError;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::Row;

use crate::SqliteSessionStore;

/// Persisted audio preferences for voice input (`voice`) and TTS output (`tts`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AudioSettingsRecord {
    pub voice: Value,
    pub tts: Value,
}

impl Default for AudioSettingsRecord {
    fn default() -> Self {
        Self {
            voice: Value::Object(Default::default()),
            tts: Value::Object(Default::default()),
        }
    }
}

/// Partial update payload for [`AudioStore::save_audio_settings`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AudioSettingsUpdate {
    #[serde(default)]
    pub voice: Option<Value>,
    #[serde(default)]
    pub tts: Option<Value>,
}

#[async_trait]
pub trait AudioStore: Send + Sync {
    /// Returns the persisted voice input and TTS preferences.
    async fn get_audio_settings(&self) -> Result<AudioSettingsRecord, StoreError>;

    /// Updates `voice` and/or `tts` preferences, preserving any omitted section.
    async fn save_audio_settings(
        &self,
        update: AudioSettingsUpdate,
    ) -> Result<AudioSettingsRecord, StoreError>;
}

fn parse_object(raw: &str) -> Value {
    match serde_json::from_str::<Value>(raw) {
        Ok(v @ Value::Object(_)) => v,
        _ => Value::Object(Default::default()),
    }
}

#[async_trait]
impl AudioStore for SqliteSessionStore {
    async fn get_audio_settings(&self) -> Result<AudioSettingsRecord, StoreError> {
        let row = sqlx::query("SELECT voice_json, tts_json FROM audio_settings WHERE id = 1")
            .fetch_optional(&self.read_pool)
            .await
            .map_err(|e| StoreError::Backend(e.to_string()))?;

        Ok(match row {
            Some(r) => {
                let voice_raw: String = r.get("voice_json");
                let tts_raw: String = r.get("tts_json");
                AudioSettingsRecord {
                    voice: parse_object(&voice_raw),
                    tts: parse_object(&tts_raw),
                }
            }
            None => AudioSettingsRecord::default(),
        })
    }

    async fn save_audio_settings(
        &self,
        update: AudioSettingsUpdate,
    ) -> Result<AudioSettingsRecord, StoreError> {
        let mut current = self.get_audio_settings().await?;
        if let Some(voice) = update.voice
            && voice.is_object()
        {
            current.voice = voice;
        }
        if let Some(tts) = update.tts
            && tts.is_object()
        {
            current.tts = tts;
        }
        let voice_json = serde_json::to_string(&current.voice)
            .map_err(|e| StoreError::Backend(e.to_string()))?;
        let tts_json =
            serde_json::to_string(&current.tts).map_err(|e| StoreError::Backend(e.to_string()))?;

        self.run_write("save_audio_settings", || async {
            sqlx::query(
                "INSERT INTO audio_settings (id, voice_json, tts_json, updated_at)
             VALUES (1, ?, ?, datetime('now'))
             ON CONFLICT(id) DO UPDATE SET
               voice_json = excluded.voice_json,
               tts_json = excluded.tts_json,
               updated_at = excluded.updated_at",
            )
            .bind(&voice_json)
            .bind(&tts_json)
            .execute(&self.write_pool)
            .await
            .map_err(|e| StoreError::Backend(e.to_string()))
        })
        .await?;

        Ok(current)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn audio_settings_roundtrip_and_partial_updates() {
        let s = SqliteSessionStore::in_memory().await.unwrap();
        let initial = s.get_audio_settings().await.unwrap();
        assert_eq!(initial, AudioSettingsRecord::default());

        let saved_voice = s
            .save_audio_settings(AudioSettingsUpdate {
                voice: Some(
                    serde_json::json!({ "engine": "whisper", "whisperModel": "whisper-1" }),
                ),
                tts: None,
            })
            .await
            .unwrap();
        assert_eq!(saved_voice.voice["engine"], "whisper");
        assert_eq!(saved_voice.tts, serde_json::json!({}));

        let saved_tts = s
            .save_audio_settings(AudioSettingsUpdate {
                voice: None,
                tts: Some(serde_json::json!({ "engine": "api", "speed": 1.25 })),
            })
            .await
            .unwrap();
        assert_eq!(saved_tts.voice["engine"], "whisper");
        assert_eq!(saved_tts.tts["engine"], "api");
        assert_eq!(saved_tts.tts["speed"], 1.25);

        let reloaded = s.get_audio_settings().await.unwrap();
        assert_eq!(reloaded, saved_tts);
    }
}
