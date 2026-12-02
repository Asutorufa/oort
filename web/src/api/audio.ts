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
