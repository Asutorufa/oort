import { useSyncExternalStore } from "react";
import type { TtsEngine } from "./ttsUtils";

export type { TtsEngine } from "./ttsUtils";

export interface TtsPrefs {
  engine: TtsEngine;
  speed: number;
  /** Empty = auto-pick best voice for the detected language; otherwise SpeechSynthesisVoice.voiceURI. */
  browserVoice: string;
  /** Empty = auto-pick first enabled OpenAI/compatible provider; "__custom__" = custom URL. */
  providerId: string;
  baseUrl: string;
  apiKey: string;
  model: string;
  voice: string;
}

export const CUSTOM_TTS_PROVIDER = "__custom__";

const STORAGE_KEY = "oort.tts.prefs";

const DEFAULTS: TtsPrefs = {
  engine: "browser",
  speed: 1.0,
  browserVoice: "",
  providerId: "",
  baseUrl: "",
  apiKey: "",
  model: "tts-1",
  voice: "alloy",
};

const listeners = new Set<() => void>();
let snapshot: TtsPrefs | null = null;

function readPrefs(): TtsPrefs {
  if (typeof localStorage === "undefined") return DEFAULTS;
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return DEFAULTS;
    const parsed = JSON.parse(raw) as Partial<TtsPrefs>;
    const engine: TtsEngine = parsed.engine === "api" || parsed.engine === "browser" ? parsed.engine : DEFAULTS.engine;
    const speed = typeof parsed.speed === "number" && Number.isFinite(parsed.speed) ? Math.min(2.0, Math.max(0.5, parsed.speed)) : DEFAULTS.speed;
    return {
      engine,
      speed,
      browserVoice: typeof parsed.browserVoice === "string" ? parsed.browserVoice : "",
      providerId: typeof parsed.providerId === "string" ? parsed.providerId : "",
      baseUrl: typeof parsed.baseUrl === "string" ? parsed.baseUrl : "",
      apiKey: typeof parsed.apiKey === "string" ? parsed.apiKey : "",
      model: typeof parsed.model === "string" && parsed.model.trim() ? parsed.model : DEFAULTS.model,
      voice: typeof parsed.voice === "string" && parsed.voice.trim() ? parsed.voice : DEFAULTS.voice,
    };
  } catch {
    return DEFAULTS;
  }
}

export function getTtsPrefs(): TtsPrefs {
  if (!snapshot) snapshot = readPrefs();
  return snapshot;
}

export function setTtsPrefs(patch: Partial<TtsPrefs>): void {
  const next: TtsPrefs = { ...getTtsPrefs(), ...patch };
  snapshot = next;
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(next));
  } catch {
    // Storage may be unavailable in private browsing.
  }
  for (const fn of listeners) fn();
}

export function useTtsPrefs(): TtsPrefs {
  return useSyncExternalStore(
    (cb) => {
      listeners.add(cb);
      return () => listeners.delete(cb);
    },
    getTtsPrefs,
    () => DEFAULTS,
  );
}
