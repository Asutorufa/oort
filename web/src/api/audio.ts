import { ApiError } from "./client";

export interface TranscribeOptions {
  providerId?: string;
  baseUrl?: string;
  apiKey?: string;
  model?: string;
  language?: string;
}

export interface TranscribeResult {
  text: string;
}

function filenameForMime(mime: string): string {
  const base = mime.split(";")[0]?.trim().toLowerCase() ?? "";
  if (base === "audio/mp4" || base === "audio/m4a") return "recording.m4a";
  if (base === "audio/ogg") return "recording.ogg";
  if (base === "audio/wav") return "recording.wav";
  if (base === "audio/mpeg") return "recording.mp3";
  return "recording.webm";
}

/** Uploads a recorded audio blob to `POST /api/audio/transcribe`. */
export async function transcribeAudio(
  blob: Blob,
  opts: TranscribeOptions = {},
  signal?: AbortSignal,
): Promise<TranscribeResult> {
  const form = new FormData();
  form.append("file", blob, filenameForMime(blob.type));
  if (opts.providerId) form.append("provider_id", opts.providerId);
  if (opts.baseUrl) form.append("base_url", opts.baseUrl);
  if (opts.apiKey) form.append("api_key", opts.apiKey);
  if (opts.model) form.append("model", opts.model);
  if (opts.language) form.append("language", opts.language);

  const res = await fetch("/api/audio/transcribe", {
    method: "POST",
    body: form,
    signal,
  });
  const text = await res.text();
  if (!res.ok) {
    let msg = text || res.statusText;
    try {
      const parsed = JSON.parse(text) as { error?: string };
      if (parsed.error) msg = parsed.error;
    } catch {
      // keep raw text
    }
    throw new ApiError(msg, res.status);
  }
  return JSON.parse(text) as TranscribeResult;
}

export interface SynthesizeSpeechOptions {
  text: string;
  backend?: "openai_compatible";
  providerId?: string;
  baseUrl?: string;
  apiKey?: string;
  model?: string;
  voice?: string;
  speed?: number;
  format?: "mp3" | "opus" | "wav" | "flac" | "aac";
  language?: string;
}

/** Initiates a streaming speech synthesis request via `POST /api/audio/speech` and returns the raw Response. */
export async function synthesizeSpeechStream(opts: SynthesizeSpeechOptions, signal?: AbortSignal): Promise<Response> {
  const res = await fetch("/api/audio/speech", {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({
      text: opts.text,
      backend: opts.backend ?? "openai_compatible",
      provider_id: opts.providerId || undefined,
      base_url: opts.baseUrl || undefined,
      api_key: opts.apiKey || undefined,
      model: opts.model || undefined,
      voice: opts.voice || undefined,
      speed: opts.speed,
      format: opts.format ?? "mp3",
      language: opts.language || undefined,
    }),
    signal,
  });
  if (!res.ok) {
    const text = await res.text();
    let msg = text || res.statusText;
    try {
      const parsed = JSON.parse(text) as { error?: string };
      if (parsed.error) msg = parsed.error;
    } catch {
      // keep raw text
    }
    throw new ApiError(msg, res.status);
  }
  return res;
}

/** Synthesizes speech audio via `POST /api/audio/speech` and returns an audio Blob. */
export async function synthesizeSpeech(opts: SynthesizeSpeechOptions, signal?: AbortSignal): Promise<Blob> {
  const res = await synthesizeSpeechStream(opts, signal);
  return res.blob();
}

export interface AudioVoiceOption {
  id: string;
  label: string;
}

export interface AudioCatalogResult {
  models: string[];
  voices: AudioVoiceOption[];
}

export interface AudioCatalogOptions {
  kind: "tts" | "stt";
  providerId?: string;
  baseUrl?: string;
  apiKey?: string;
}

/** Fetches available models (and voices for TTS) from an OpenAI-compatible audio endpoint via `/api/audio/catalog`. */
export async function fetchAudioCatalog(opts: AudioCatalogOptions, signal?: AbortSignal): Promise<AudioCatalogResult> {
  const res = await fetch("/api/audio/catalog", {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({
      kind: opts.kind,
      provider_id: opts.providerId || undefined,
      base_url: opts.baseUrl || undefined,
      api_key: opts.apiKey || undefined,
    }),
    signal,
  });
  const text = await res.text();
  if (!res.ok) {
    let msg = text || res.statusText;
    try {
      const parsed = JSON.parse(text) as { error?: string };
      if (parsed.error) msg = parsed.error;
    } catch {
      // keep raw text
    }
    throw new ApiError(msg, res.status);
  }
  return JSON.parse(text) as AudioCatalogResult;
}

export interface AudioSettingsResponse {
  voice: Record<string, unknown>;
  tts: Record<string, unknown>;
}

/** Reads persisted voice input and TTS preferences from the backend database. */
export async function fetchAudioSettings(): Promise<AudioSettingsResponse> {
  const res = await fetch("/api/audio/settings");
  if (!res.ok) throw new ApiError(res.statusText, res.status);
  return (await res.json()) as AudioSettingsResponse;
}

/** Saves voice input and/or TTS preferences to the backend database. */
export async function saveAudioSettings(patch: { voice?: unknown; tts?: unknown }): Promise<AudioSettingsResponse> {
  const res = await fetch("/api/audio/settings", {
    method: "PUT",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(patch),
  });
  if (!res.ok) throw new ApiError(res.statusText, res.status);
  return (await res.json()) as AudioSettingsResponse;
}
