//! Extensible Text-to-Speech (TTS) provider abstraction.
//!
//! New speech synthesis backends (e.g. ElevenLabs, VOICEVOX, Fish Audio, Edge TTS, Kokoro)
//! can be integrated by implementing [`TtsProvider`] and registering a [`TtsBackend`] variant.

use std::collections::BTreeMap;
use std::pin::Pin;
use std::time::Duration;

use async_trait::async_trait;
use axum::body::Bytes;
use futures_util::{Stream, TryStreamExt, stream};
use serde::{Deserialize, Serialize};

use crate::api::ApiError;

pub const MAX_TTS_CHARS: usize = 4096;
const TTS_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const TTS_READ_TIMEOUT: Duration = Duration::from_secs(60);

/// Supported TTS adapter kinds. Additional providers can be added here cleanly.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TtsBackend {
    /// OpenAI `/v1/audio/speech` wire format (OpenAI, Kokoro-FastAPI, OpenedAI Speech, LocalAI, etc.).
    #[default]
    OpenaiCompatible,
}

/// Supported output audio container formats.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AudioFormat {
    #[default]
    Mp3,
    Opus,
    Wav,
    Flac,
    Aac,
}

impl AudioFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mp3 => "mp3",
            Self::Opus => "opus",
            Self::Wav => "wav",
            Self::Flac => "flac",
            Self::Aac => "aac",
        }
    }

    pub fn content_type(self) -> &'static str {
        match self {
            Self::Mp3 => "audio/mpeg",
            Self::Opus => "audio/opus",
            Self::Wav => "audio/wav",
            Self::Flac => "audio/flac",
            Self::Aac => "audio/aac",
        }
    }
}

/// Normalized synthesis request passed to any [`TtsProvider`] implementation.
#[derive(Debug, Clone)]
pub struct SpeechRequest {
    pub text: String,
    pub model: String,
    pub voice: String,
    pub speed: f32,
    pub format: AudioFormat,
    pub language: Option<String>,
}

/// Synthesized audio payload returned by a [`TtsProvider`].
#[derive(Debug, Clone)]
pub struct SpeechAudio {
    pub bytes: Vec<u8>,
    pub content_type: String,
}

/// Boxed byte stream yielding audio chunks as they arrive from an upstream TTS provider.
pub type AudioByteStream =
    Pin<Box<dyn Stream<Item = Result<Bytes, std::io::Error>> + Send + 'static>>;

/// Streaming synthesized audio response returned by [`TtsProvider::synthesize_stream`].
pub struct SpeechAudioStream {
    pub stream: AudioByteStream,
    pub content_type: String,
}

/// Pluggable Text-to-Speech provider interface.
#[async_trait]
pub trait TtsProvider: Send + Sync {
    fn name(&self) -> &'static str;
    async fn synthesize(&self, req: &SpeechRequest) -> Result<SpeechAudio, ApiError>;

    /// Streams synthesized audio bytes as they are produced.
    ///
    /// Providers that support HTTP streaming should override this to forward chunks
    /// directly instead of buffering the entire audio payload in memory.
    async fn synthesize_stream(&self, req: &SpeechRequest) -> Result<SpeechAudioStream, ApiError> {
        let audio = self.synthesize(req).await?;
        let stream = stream::once(async move { Ok(Bytes::from(audio.bytes)) });
        Ok(SpeechAudioStream {
            stream: Box::pin(stream),
            content_type: audio.content_type,
        })
    }
}

/// Normalizes a provider or custom base URL into an `/audio/speech` endpoint URL.
pub fn speech_url(base: &str) -> String {
    let trimmed = base.trim().trim_end_matches('/');
    if trimmed.ends_with("/audio/speech") {
        return trimmed.to_owned();
    }
    if trimmed.ends_with("/v1") {
        return format!("{trimmed}/audio/speech");
    }
    format!("{trimmed}/v1/audio/speech")
}

/// Built-in OpenAI-compatible TTS provider (`POST /v1/audio/speech`).
pub struct OpenAiCompatTtsProvider {
    pub url: String,
    pub api_key: Option<String>,
    pub extra_headers: BTreeMap<String, String>,
}

impl OpenAiCompatTtsProvider {
    async fn send_request(
        &self,
        req: &SpeechRequest,
    ) -> Result<(reqwest::Response, String), ApiError> {
        let client = reqwest::Client::builder()
            .connect_timeout(TTS_CONNECT_TIMEOUT)
            .read_timeout(TTS_READ_TIMEOUT)
            .build()
            .map_err(|e| ApiError::Internal(format!("failed to build HTTP client: {e}")))?;

        let mut payload = serde_json::json!({
            "model": req.model,
            "input": req.text,
            "voice": req.voice,
            "response_format": req.format.as_str(),
            "speed": req.speed,
        });
        if let Some(lang) = req
            .language
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("auto"))
        {
            payload["language"] = serde_json::Value::String(lang.to_owned());
        }

        let mut http_req = client.post(&self.url).json(&payload);
        if let Some(key) = self.api_key.as_deref().filter(|k| !k.is_empty()) {
            http_req = http_req.bearer_auth(key);
        }
        for (k, v) in &self.extra_headers {
            http_req = http_req.header(k.as_str(), v.as_str());
        }

        let resp = http_req
            .send()
            .await
            .map_err(|e| ApiError::BadGateway(format!("TTS request failed: {e}")))?;

        let status = resp.status();
        let resp_ct = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);

        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            let detail = serde_json::from_str::<serde_json::Value>(&body)
                .ok()
                .and_then(|v| {
                    v.get("error")
                        .and_then(|e| e.get("message").or(Some(e)))
                        .and_then(|m| m.as_str())
                        .map(str::to_owned)
                })
                .unwrap_or_else(|| body.chars().take(300).collect());
            return Err(ApiError::BadGateway(format!(
                "TTS endpoint returned {status}: {detail}"
            )));
        }

        let content_type = resp_ct
            .filter(|ct| ct.starts_with("audio/") || ct == "application/octet-stream")
            .unwrap_or_else(|| req.format.content_type().to_owned());

        Ok((resp, content_type))
    }
}

#[async_trait]
impl TtsProvider for OpenAiCompatTtsProvider {
    fn name(&self) -> &'static str {
        "openai_compatible"
    }

    async fn synthesize(&self, req: &SpeechRequest) -> Result<SpeechAudio, ApiError> {
        let (resp, content_type) = self.send_request(req).await?;
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| ApiError::BadGateway(format!("failed reading TTS audio: {e}")))?
            .to_vec();

        Ok(SpeechAudio {
            bytes,
            content_type,
        })
    }

    async fn synthesize_stream(&self, req: &SpeechRequest) -> Result<SpeechAudioStream, ApiError> {
        let (resp, content_type) = self.send_request(req).await?;
        let stream = resp
            .bytes_stream()
            .map_err(|e| std::io::Error::other(format!("TTS stream error: {e}")));

        Ok(SpeechAudioStream {
            stream: Box::pin(stream),
            content_type,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::Router;
    use axum::body::Body;
    use axum::http::header;
    use axum::routing::post;
    use futures_util::StreamExt;
    use std::sync::Arc;
    use tokio::sync::{Mutex, oneshot};

    #[test]
    fn normalizes_speech_urls() {
        assert_eq!(
            speech_url("https://api.openai.com/v1"),
            "https://api.openai.com/v1/audio/speech"
        );
        assert_eq!(
            speech_url("http://localhost:8880/v1/"),
            "http://localhost:8880/v1/audio/speech"
        );
        assert_eq!(
            speech_url("http://localhost:8880"),
            "http://localhost:8880/v1/audio/speech"
        );
        assert_eq!(
            speech_url("http://localhost:8880/v1/audio/speech"),
            "http://localhost:8880/v1/audio/speech"
        );
    }

    #[tokio::test]
    async fn synthesize_stream_yields_first_chunk_before_upstream_finishes() {
        let (gate_tx, gate_rx) = oneshot::channel::<()>();
        let gate_rx = Arc::new(Mutex::new(Some(gate_rx)));

        let app = Router::new().route(
            "/v1/audio/speech",
            post({
                let gate_rx = Arc::clone(&gate_rx);
                move || {
                    let gate_rx = Arc::clone(&gate_rx);
                    async move {
                        let rx = gate_rx.lock().await.take();
                        let s = async_stream(rx);
                        ([(header::CONTENT_TYPE, "audio/mpeg")], Body::from_stream(s))
                    }
                }
            }),
        );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let provider = OpenAiCompatTtsProvider {
            url: format!("http://{addr}/v1/audio/speech"),
            api_key: None,
            extra_headers: BTreeMap::new(),
        };
        let req = SpeechRequest {
            text: "Hello streaming world".into(),
            model: "tts-1".into(),
            voice: "alloy".into(),
            speed: 1.0,
            format: AudioFormat::Mp3,
            language: None,
        };

        let mut audio = provider.synthesize_stream(&req).await.unwrap();
        assert_eq!(audio.content_type, "audio/mpeg");

        // First chunk must arrive while the upstream is still blocked on `gate_rx`.
        let first = tokio::time::timeout(Duration::from_secs(3), audio.stream.next())
            .await
            .expect("first chunk timed out (stream was buffered)")
            .unwrap()
            .unwrap();
        assert_eq!(first.as_ref(), b"chunk-1");

        // Release upstream to emit second chunk and finish.
        gate_tx.send(()).unwrap();
        let second = audio.stream.next().await.unwrap().unwrap();
        assert_eq!(second.as_ref(), b"chunk-2");
        assert!(audio.stream.next().await.is_none());

        server.abort();
    }

    fn async_stream(
        gate_rx: Option<oneshot::Receiver<()>>,
    ) -> impl Stream<Item = Result<Bytes, std::io::Error>> + Send + 'static {
        stream::unfold((0u8, gate_rx), |(step, rx)| async move {
            match step {
                0 => Some((Ok(Bytes::from_static(b"chunk-1")), (1, rx))),
                1 => {
                    if let Some(rx) = rx {
                        let _ = rx.await;
                    }
                    Some((Ok(Bytes::from_static(b"chunk-2")), (2, None)))
                }
                _ => None,
            }
        })
    }
}
