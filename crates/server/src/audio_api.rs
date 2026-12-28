//! Speech-to-text audio transcription proxy (`POST /api/audio/transcribe`).
//!
//! Forwards browser-recorded audio (`multipart/form-data`) to an OpenAI-compatible
//! `/v1/audio/transcriptions` endpoint — either reusing a configured OpenAI / OpenAI-compatible
//! provider (with resolved secrets and headers) or calling a user-specified Whisper endpoint
//! (e.g. Groq Whisper, OpenAI, or self-hosted `whisper.cpp` / `faster-whisper`).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::multipart::{Multipart, MultipartError};
use axum::extract::{DefaultBodyLimit, Json, State};
use axum::http::{HeaderMap, HeaderName, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use oort_agent::secret;
use oort_agent::{ProviderKind, ProviderRecord};
use oort_llm::WireProtocol;
use oort_storage::audio::{AudioSettingsRecord, AudioSettingsUpdate};
use reqwest::multipart::{Form, Part};
use serde::{Deserialize, Serialize};

use crate::api::ApiError;
use crate::manager::SessionManager;
use crate::tts::{
    AudioFormat, MAX_TTS_CHARS, OpenAiCompatTtsProvider, SpeechAudio, SpeechAudioStream,
    SpeechRequest, TtsBackend, TtsProvider, speech_url,
};

/// OpenAI Whisper's standard 25 MB audio upload cap.
pub const MAX_AUDIO_BYTES: usize = 25 * 1024 * 1024;
const MAX_REQUEST_BYTES: usize = MAX_AUDIO_BYTES + 256 * 1024;
const DEFAULT_OPENAI_BASE: &str = "https://api.openai.com/v1";
const DEFAULT_WHISPER_MODEL: &str = "whisper-1";
const TRANSCRIBE_TIMEOUT: Duration = Duration::from_secs(90);

#[derive(Debug, Serialize)]
pub struct TranscribeResponse {
    pub text: String,
}

pub(crate) fn routes() -> Router<Arc<SessionManager>> {
    Router::new()
        .route(
            "/audio/transcribe",
            post(transcribe).layer(DefaultBodyLimit::max(MAX_REQUEST_BYTES)),
        )
        .route("/audio/speech", post(synthesize_speech))
        .route("/audio/catalog", post(audio_catalog))
        .route(
            "/audio/settings",
            get(get_audio_settings).put(save_audio_settings),
        )
}

async fn get_audio_settings(
    State(manager): State<Arc<SessionManager>>,
) -> Result<Json<AudioSettingsRecord>, ApiError> {
    let settings = manager.registry().audio.get_audio_settings().await?;
    Ok(Json(settings))
}

async fn save_audio_settings(
    State(manager): State<Arc<SessionManager>>,
    Json(update): Json<AudioSettingsUpdate>,
) -> Result<Json<AudioSettingsRecord>, ApiError> {
    if let Some(ref v) = update.voice
        && !v.is_object()
    {
        return Err(ApiError::BadRequest("voice must be a JSON object".into()));
    }
    if let Some(ref t) = update.tts
        && !t.is_object()
    {
        return Err(ApiError::BadRequest("tts must be a JSON object".into()));
    }
    let saved = manager.registry().audio.save_audio_settings(update).await?;
    Ok(Json(saved))
}

fn bad_upload(e: MultipartError) -> ApiError {
    ApiError::BadRequest(format!("invalid audio upload: {}", e.body_text()))
}

/// Normalizes a provider or custom base URL into a `/audio/transcriptions` endpoint URL.
pub(crate) fn transcriptions_url(base: &str) -> String {
    let trimmed = base.trim().trim_end_matches('/');
    if trimmed.ends_with("/audio/transcriptions") {
        return trimmed.to_owned();
    }
    if trimmed.ends_with("/v1") {
        return format!("{trimmed}/audio/transcriptions");
    }
    format!("{trimmed}/v1/audio/transcriptions")
}

/// Infers a clean filename and MIME type for an uploaded audio blob.
fn normalize_audio_meta(
    filename: Option<String>,
    content_type: Option<String>,
) -> (String, String) {
    let mime = content_type
        .as_deref()
        .map(|ct| {
            ct.split(';')
                .next()
                .unwrap_or(ct)
                .trim()
                .to_ascii_lowercase()
        })
        .filter(|m| m.starts_with("audio/") || m == "video/webm" || m == "application/ogg")
        .unwrap_or_else(|| "audio/webm".to_owned());

    let ext = match mime.as_str() {
        "audio/mp4" | "audio/m4a" | "audio/x-m4a" => "m4a",
        "audio/mpeg" | "audio/mp3" => "mp3",
        "audio/wav" | "audio/x-wav" | "audio/wave" => "wav",
        "audio/ogg" | "application/ogg" => "ogg",
        "audio/flac" => "flac",
        _ => "webm",
    };

    let clean_name = filename
        .as_deref()
        .and_then(|n| n.rsplit(['/', '\\']).next())
        .map(|n| {
            n.chars()
                .filter(|c| !c.is_control())
                .take(120)
                .collect::<String>()
        })
        .map(|n| n.trim().to_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| format!("recording.{ext}"));

    (clean_name, mime)
}

struct TargetEndpoint {
    base_url: String,
    api_key: Option<String>,
    extra_headers: BTreeMap<String, String>,
}

fn provider_endpoint(rec: &ProviderRecord) -> Result<TargetEndpoint, ApiError> {
    let base = match rec.kind {
        ProviderKind::Openai => rec
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| rec.vendor.default_base_url(WireProtocol::OpenaiResponses))
            .unwrap_or(DEFAULT_OPENAI_BASE)
            .to_owned(),
        ProviderKind::OpenaiCompatible => rec
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| rec.vendor.default_base_url(WireProtocol::OpenaiChat))
            .ok_or_else(|| {
                ApiError::BadRequest(format!(
                    "provider `{}` has no base_url configured for Whisper transcription",
                    rec.name
                ))
            })?
            .to_owned(),
        _ => {
            return Err(ApiError::BadRequest(format!(
                "provider `{}` is not OpenAI-compatible; choose an OpenAI/compatible provider or custom Whisper URL",
                rec.name
            )));
        }
    };

    let api_key = rec
        .api_key
        .as_deref()
        .filter(|k| !k.is_empty())
        .map(secret::resolve)
        .transpose()
        .map_err(|e| ApiError::BadRequest(format!("provider `{}` secret error: {e}", rec.name)))?;

    let extra_headers = secret::resolve_map(&rec.extra_headers).map_err(|e| {
        ApiError::BadRequest(format!("provider `{}` header secret error: {e}", rec.name))
    })?;

    Ok(TargetEndpoint {
        base_url: base,
        api_key,
        extra_headers,
    })
}

async fn resolve_endpoint(
    manager: &SessionManager,
    provider_id: Option<&str>,
    custom_base_url: Option<&str>,
    custom_api_key: Option<&str>,
) -> Result<TargetEndpoint, ApiError> {
    if let Some(pid) = provider_id.map(str::trim).filter(|s| !s.is_empty()) {
        let rec = manager.registry().config.get_provider(pid).await?;
        return provider_endpoint(&rec);
    }

    if let Some(base) = custom_base_url.map(str::trim).filter(|s| !s.is_empty()) {
        if !(base.starts_with("http://") || base.starts_with("https://")) {
            return Err(ApiError::BadRequest(
                "`base_url` must start with http:// or https://".into(),
            ));
        }
        let api_key = custom_api_key
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(secret::resolve)
            .transpose()
            .map_err(|e| ApiError::BadRequest(format!("api_key secret error: {e}")))?;
        return Ok(TargetEndpoint {
            base_url: base.to_owned(),
            api_key,
            extra_headers: BTreeMap::new(),
        });
    }

    // Auto-select the first enabled OpenAI provider, falling back to OpenAI-compatible with base_url.
    let providers = manager.registry().config.list_providers().await?;
    let candidate = providers
        .iter()
        .find(|p| p.is_enabled && p.kind == ProviderKind::Openai)
        .or_else(|| {
            providers.iter().find(|p| {
                p.is_enabled
                    && p.kind == ProviderKind::OpenaiCompatible
                    && p.base_url.as_deref().is_some_and(|b| !b.trim().is_empty())
            })
        });

    match candidate {
        Some(rec) => provider_endpoint(rec),
        None => Err(ApiError::BadRequest(
            "No Whisper-compatible provider or custom endpoint configured. Configure one in Settings → General → Voice Input."
                .into(),
        )),
    }
}

async fn transcribe(
    State(manager): State<Arc<SessionManager>>,
    headers: HeaderMap,
    mut form: Multipart,
) -> Result<Json<TranscribeResponse>, ApiError> {
    if headers
        .get("sec-fetch-site")
        .is_some_and(|v| v == "cross-site")
    {
        return Err(ApiError::BadRequest("cross-site upload refused".into()));
    }

    let mut audio_bytes: Option<Vec<u8>> = None;
    let mut audio_filename: Option<String> = None;
    let mut audio_mime: Option<String> = None;
    let mut provider_id: Option<String> = None;
    let mut base_url: Option<String> = None;
    let mut api_key: Option<String> = None;
    let mut model: Option<String> = None;
    let mut language: Option<String> = None;

    while let Some(field) = form.next_field().await.map_err(bad_upload)? {
        match field.name() {
            Some("file") => {
                audio_filename = field.file_name().map(str::to_owned);
                audio_mime = field.content_type().map(str::to_owned);
                let bytes = field.bytes().await.map_err(bad_upload)?;
                if bytes.len() > MAX_AUDIO_BYTES {
                    return Err(ApiError::BadRequest(format!(
                        "audio file exceeds {} MB limit",
                        MAX_AUDIO_BYTES / 1024 / 1024
                    )));
                }
                audio_bytes = Some(bytes.to_vec());
            }
            Some("provider_id") => {
                provider_id = Some(field.text().await.map_err(bad_upload)?);
            }
            Some("base_url") => {
                base_url = Some(field.text().await.map_err(bad_upload)?);
            }
            Some("api_key") => {
                api_key = Some(field.text().await.map_err(bad_upload)?);
            }
            Some("model") => {
                model = Some(field.text().await.map_err(bad_upload)?);
            }
            Some("language") => {
                language = Some(field.text().await.map_err(bad_upload)?);
            }
            _ => {}
        }
    }

    let bytes =
        audio_bytes.ok_or_else(|| ApiError::BadRequest("`file` field is required".into()))?;
    let input = TranscribeInput {
        filename: audio_filename,
        mime: audio_mime,
        provider_id,
        base_url,
        api_key,
        model,
        language,
    };
    let text = transcribe_audio(&manager, bytes, input).await?;
    Ok(Json(TranscribeResponse { text }))
}

/// How a recording is transcribed; what is left out is chosen as for the web client.
#[derive(Debug, Default)]
struct TranscribeInput {
    filename: Option<String>,
    mime: Option<String>,
    provider_id: Option<String>,
    base_url: Option<String>,
    api_key: Option<String>,
    model: Option<String>,
    language: Option<String>,
}

async fn transcribe_audio(
    manager: &SessionManager,
    bytes: Vec<u8>,
    input: TranscribeInput,
) -> Result<String, ApiError> {
    if bytes.is_empty() {
        return Err(ApiError::BadRequest("audio file is empty".into()));
    }
    let endpoint = resolve_endpoint(
        manager,
        input.provider_id.as_deref(),
        input.base_url.as_deref(),
        input.api_key.as_deref(),
    )
    .await?;

    let (filename, mime) = normalize_audio_meta(input.filename, input.mime);
    let model_name = input
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_WHISPER_MODEL)
        .to_owned();

    let file_part = Part::bytes(bytes)
        .file_name(filename)
        .mime_str(&mime)
        .map_err(|e| ApiError::BadRequest(format!("invalid audio MIME type: {e}")))?;

    let mut upstream_form = Form::new()
        .part("file", file_part)
        .text("model", model_name);

    if let Some(lang) = input
        .language
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("auto"))
    {
        // Whisper expects ISO-639-1 two-letter language code (e.g. "ja", "en", "ko", "zh").
        let short = lang.split(['-', '_']).next().unwrap_or(lang);
        upstream_form = upstream_form.text("language", short.to_ascii_lowercase());
    }

    let client = reqwest::Client::builder()
        .timeout(TRANSCRIBE_TIMEOUT)
        .build()
        .map_err(|e| ApiError::Internal(format!("failed to build HTTP client: {e}")))?;

    let mut req = client
        .post(transcriptions_url(&endpoint.base_url))
        .multipart(upstream_form);
    if let Some(key) = endpoint.api_key.as_deref().filter(|k| !k.is_empty()) {
        req = req.bearer_auth(key);
    }
    for (k, v) in &endpoint.extra_headers {
        req = req.header(k.as_str(), v.as_str());
    }

    let resp = req
        .send()
        .await
        .map_err(|e| ApiError::BadGateway(format!("Whisper request failed: {e}")))?;

    let status = resp.status();
    let body = resp
        .text()
        .await
        .map_err(|e| ApiError::BadGateway(format!("failed reading Whisper response: {e}")))?;

    if !status.is_success() {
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
            "Whisper endpoint returned {status}: {detail}"
        )));
    }

    let text = serde_json::from_str::<serde_json::Value>(&body)
        .ok()
        .and_then(|v| v.get("text").and_then(|t| t.as_str()).map(str::to_owned))
        .unwrap_or(body);

    Ok(text.trim().to_owned())
}

/// A saved setting (`voice` or `tts`) that is not blank.
fn setting(settings: &serde_json::Value, key: &str) -> Option<String> {
    settings
        .get(key)?
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// The provider chosen in the settings, or else the custom endpoint, or else neither.
fn saved_endpoint(
    s: &serde_json::Value,
    keys: [&str; 3],
) -> (Option<String>, Option<String>, Option<String>) {
    let [provider, base_url, api_key] = keys.map(|k| setting(s, k));
    match provider.as_deref() {
        Some("__custom__") => (None, base_url, api_key),
        _ => (provider, None, None),
    }
}

/// Transcribes a recording with the endpoint saved in Settings → Voice Input (#282).
pub(crate) async fn transcribe_saved(
    manager: &SessionManager,
    bytes: Vec<u8>,
    filename: Option<String>,
    mime: String,
) -> Result<String, ApiError> {
    let s = manager.registry().audio.get_audio_settings().await?.voice;
    let (provider_id, base_url, api_key) =
        saved_endpoint(&s, ["whisperProviderId", "whisperBaseUrl", "whisperApiKey"]);
    let input = TranscribeInput {
        filename,
        mime: Some(mime),
        provider_id,
        base_url,
        api_key,
        model: setting(&s, "whisperModel"),
        language: setting(&s, "language"),
    };
    transcribe_audio(manager, bytes, input).await
}

/// Speaks `text` (MP3) with the endpoint saved in Settings → Read Aloud (#282).
pub(crate) async fn synthesize_saved(
    manager: &SessionManager,
    text: String,
) -> Result<Vec<u8>, ApiError> {
    let s = manager.registry().audio.get_audio_settings().await?.tts;
    let (provider_id, base_url, api_key) = saved_endpoint(&s, ["providerId", "baseUrl", "apiKey"]);
    let input = SynthesizeSpeechInput {
        text,
        backend: TtsBackend::default(),
        provider_id,
        base_url,
        api_key,
        model: setting(&s, "model"),
        voice: setting(&s, "voice"),
        speed: s
            .get("speed")
            .and_then(serde_json::Value::as_f64)
            .map(|v| v as f32),
        format: AudioFormat::Mp3,
        language: None,
    };
    Ok(synthesize(manager, input).await?.bytes.to_vec())
}

#[derive(Debug, Deserialize)]
pub struct SynthesizeSpeechInput {
    pub text: String,
    #[serde(default)]
    pub backend: TtsBackend,
    #[serde(default)]
    pub provider_id: Option<String>,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub voice: Option<String>,
    #[serde(default)]
    pub speed: Option<f32>,
    #[serde(default)]
    pub format: AudioFormat,
    #[serde(default)]
    pub language: Option<String>,
}

async fn synthesize_speech(
    State(manager): State<Arc<SessionManager>>,
    headers: HeaderMap,
    Json(input): Json<SynthesizeSpeechInput>,
) -> Result<Response, ApiError> {
    if headers
        .get("sec-fetch-site")
        .is_some_and(|v| v == "cross-site")
    {
        return Err(ApiError::BadRequest("cross-site request refused".into()));
    }
    let audio = synthesize_stream(&manager, input).await?;
    Ok((
        [
            (header::CONTENT_TYPE, audio.content_type),
            (header::CACHE_CONTROL, "no-store".to_owned()),
            (
                HeaderName::from_static("x-accel-buffering"),
                "no".to_owned(),
            ),
        ],
        Body::from_stream(audio.stream),
    )
        .into_response())
}

async fn resolve_tts_request(
    manager: &SessionManager,
    input: SynthesizeSpeechInput,
) -> Result<(Box<dyn TtsProvider>, SpeechRequest), ApiError> {
    let text = input.text.trim();
    if text.is_empty() {
        return Err(ApiError::BadRequest("`text` is required".into()));
    }
    if text.chars().count() > MAX_TTS_CHARS {
        return Err(ApiError::BadRequest(format!(
            "`text` exceeds {MAX_TTS_CHARS} character limit"
        )));
    }

    let endpoint = resolve_endpoint(
        manager,
        input.provider_id.as_deref(),
        input.base_url.as_deref(),
        input.api_key.as_deref(),
    )
    .await?;

    let req = SpeechRequest {
        text: text.to_owned(),
        model: input
            .model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("tts-1")
            .to_owned(),
        voice: input
            .voice
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("alloy")
            .to_owned(),
        speed: input.speed.unwrap_or(1.0).clamp(0.25, 4.0),
        format: input.format,
        language: input.language,
    };

    let provider: Box<dyn TtsProvider> = match input.backend {
        TtsBackend::OpenaiCompatible => Box::new(OpenAiCompatTtsProvider {
            url: speech_url(&endpoint.base_url),
            api_key: endpoint.api_key,
            extra_headers: endpoint.extra_headers,
        }),
    };

    Ok((provider, req))
}

async fn synthesize(
    manager: &SessionManager,
    input: SynthesizeSpeechInput,
) -> Result<SpeechAudio, ApiError> {
    let (provider, req) = resolve_tts_request(manager, input).await?;
    provider.synthesize(&req).await
}

async fn synthesize_stream(
    manager: &SessionManager,
    input: SynthesizeSpeechInput,
) -> Result<SpeechAudioStream, ApiError> {
    let (provider, req) = resolve_tts_request(manager, input).await?;
    provider.synthesize_stream(&req).await
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AudioCatalogKind {
    #[default]
    Tts,
    Stt,
}

#[derive(Debug, Deserialize)]
pub struct AudioCatalogInput {
    #[serde(default)]
    pub kind: AudioCatalogKind,
    #[serde(default)]
    pub provider_id: Option<String>,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub api_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VoiceOption {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Serialize)]
pub struct AudioCatalogResponse {
    pub models: Vec<String>,
    pub voices: Vec<VoiceOption>,
}

/// Strips `/audio/speech` or `/audio/transcriptions` and normalizes to a `.../v1` root URL.
pub(crate) fn v1_root_url(base: &str) -> String {
    let mut trimmed = base.trim().trim_end_matches('/');
    for suffix in [
        "/audio/speech",
        "/audio/transcriptions",
        "/models",
        "/voices/all",
        "/voices",
    ] {
        if let Some(s) = trimmed.strip_suffix(suffix) {
            trimmed = s.trim_end_matches('/');
        }
    }
    if trimmed.ends_with("/v1") {
        trimmed.to_owned()
    } else {
        format!("{trimmed}/v1")
    }
}

pub(crate) fn parse_models_json(val: &serde_json::Value) -> Vec<String> {
    let arr = val
        .get("data")
        .and_then(|v| v.as_array())
        .or_else(|| val.get("models").and_then(|v| v.as_array()))
        .or_else(|| val.as_array());
    let Some(items) = arr else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        let id = item
            .as_str()
            .or_else(|| item.get("id").and_then(|v| v.as_str()))
            .or_else(|| item.get("name").and_then(|v| v.as_str()))
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if let Some(id) = id
            && !out.iter().any(|x| x == id)
        {
            out.push(id.to_owned());
        }
    }
    out
}

pub(crate) fn parse_voices_json(val: &serde_json::Value) -> Vec<VoiceOption> {
    let arr = val
        .get("voices")
        .and_then(|v| v.as_array())
        .or_else(|| val.get("data").and_then(|v| v.as_array()))
        .or_else(|| val.as_array());
    let Some(items) = arr else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        if let Some(s) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            if !out.iter().any(|v: &VoiceOption| v.id == s) {
                out.push(VoiceOption {
                    id: s.to_owned(),
                    label: s.to_owned(),
                });
            }
            continue;
        }
        let id = item
            .get("name")
            .or_else(|| item.get("ShortName"))
            .or_else(|| item.get("id"))
            .or_else(|| item.get("voice_id"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let Some(id) = id else {
            continue;
        };
        if out.iter().any(|v: &VoiceOption| v.id == id) {
            continue;
        }
        let locale = item
            .get("locale")
            .or_else(|| item.get("Locale"))
            .or_else(|| item.get("language"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let gender = item
            .get("gender")
            .or_else(|| item.get("Gender"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let meta = match (locale, gender) {
            (Some(l), Some(g)) => format!(" ({l} · {g})"),
            (Some(l), None) => format!(" ({l})"),
            (None, Some(g)) => format!(" ({g})"),
            (None, None) => String::new(),
        };
        out.push(VoiceOption {
            id: id.to_owned(),
            label: format!("{id}{meta}"),
        });
    }
    out
}

async fn get_json_with_auth(
    client: &reqwest::Client,
    url: &str,
    endpoint: &TargetEndpoint,
) -> Result<serde_json::Value, ApiError> {
    let mut req = client.get(url);
    if let Some(key) = endpoint.api_key.as_deref().filter(|k| !k.is_empty()) {
        req = req.bearer_auth(key);
    }
    for (k, v) in &endpoint.extra_headers {
        req = req.header(k.as_str(), v.as_str());
    }
    let resp = req
        .send()
        .await
        .map_err(|e| ApiError::BadGateway(format!("request to {url} failed: {e}")))?;
    let status = resp.status();
    let body = resp
        .text()
        .await
        .map_err(|e| ApiError::BadGateway(format!("failed reading response from {url}: {e}")))?;
    if !status.is_success() {
        return Err(ApiError::BadGateway(format!("{url} returned {status}")));
    }
    serde_json::from_str(&body)
        .map_err(|e| ApiError::BadGateway(format!("invalid JSON from {url}: {e}")))
}

async fn audio_catalog(
    State(manager): State<Arc<SessionManager>>,
    Json(input): Json<AudioCatalogInput>,
) -> Result<Json<AudioCatalogResponse>, ApiError> {
    let endpoint = resolve_endpoint(
        &manager,
        input.provider_id.as_deref(),
        input.base_url.as_deref(),
        input.api_key.as_deref(),
    )
    .await?;

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| ApiError::Internal(format!("failed to build HTTP client: {e}")))?;

    let root = v1_root_url(&endpoint.base_url);
    let models_res = get_json_with_auth(&client, &format!("{root}/models"), &endpoint).await;
    let models = models_res
        .as_ref()
        .map(parse_models_json)
        .unwrap_or_default();

    let mut voices = Vec::new();
    let mut last_voice_err = None;
    if input.kind == AudioCatalogKind::Tts {
        for path in ["voices/all", "voices", "audio/voices"] {
            match get_json_with_auth(&client, &format!("{root}/{path}"), &endpoint).await {
                Ok(val) => {
                    let parsed = parse_voices_json(&val);
                    if !parsed.is_empty() {
                        voices = parsed;
                        break;
                    }
                }
                Err(e) => {
                    last_voice_err = Some(e);
                }
            }
        }
    }

    if models.is_empty() && voices.is_empty() {
        models_res?;
        if let Some(e) = last_voice_err {
            return Err(e);
        }
    }

    Ok(Json(AudioCatalogResponse { models, voices }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_transcription_urls() {
        assert_eq!(
            transcriptions_url("https://api.openai.com/v1"),
            "https://api.openai.com/v1/audio/transcriptions"
        );
        assert_eq!(
            transcriptions_url("https://api.groq.com/openai/v1/"),
            "https://api.groq.com/openai/v1/audio/transcriptions"
        );
        assert_eq!(
            transcriptions_url("http://localhost:8080"),
            "http://localhost:8080/v1/audio/transcriptions"
        );
        assert_eq!(
            transcriptions_url("http://localhost:8080/v1/audio/transcriptions"),
            "http://localhost:8080/v1/audio/transcriptions"
        );
    }

    #[test]
    fn normalizes_audio_filename_and_mime() {
        let (name, mime) = normalize_audio_meta(None, Some("audio/webm;codecs=opus".into()));
        assert_eq!(name, "recording.webm");
        assert_eq!(mime, "audio/webm");

        let (name, mime) = normalize_audio_meta(None, Some("audio/mp4".into()));
        assert_eq!(name, "recording.m4a");
        assert_eq!(mime, "audio/mp4");

        let (name, mime) = normalize_audio_meta(Some("voice.ogg".into()), Some("audio/ogg".into()));
        assert_eq!(name, "voice.ogg");
        assert_eq!(mime, "audio/ogg");
    }
}
