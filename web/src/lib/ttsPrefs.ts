import { useEffect, useSyncExternalStore } from "react";
import { fetchAudioSettings, saveAudioSettings, type AudioVoiceOption } from "../api/audio";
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
  fetchedModels: string[];
  fetchedVoices: AudioVoiceOption[];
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
  fetchedModels: [],
  fetchedVoices: [],
};

const listeners = new Set<() => void>();
let snapshot: TtsPrefs | null = null;
let hydrated = false;
let saveTimer: number | null = null;

function normalizePrefs(parsed: Partial<TtsPrefs> | Record<string, unknown>): TtsPrefs {
  const p = parsed as Partial<TtsPrefs>;
  const engine: TtsEngine = p.engine === "api" || p.engine === "browser" ? p.engine : DEFAULTS.engine;
  const speed = typeof p.speed === "number" && Number.isFinite(p.speed) ? Math.min(2.0, Math.max(0.5, p.speed)) : DEFAULTS.speed;
  const fetchedModels = Array.isArray(p.fetchedModels)
    ? p.fetchedModels.filter((m): m is string => typeof m === "string" && m.trim().length > 0)
    : [];
  const fetchedVoices = Array.isArray(p.fetchedVoices)
    ? p.fetchedVoices.filter(
        (v): v is AudioVoiceOption =>
          !!v && typeof v === "object" && typeof v.id === "string" && typeof v.label === "string",
      )
    : [];
  return {
    engine,
    speed,
    browserVoice: typeof p.browserVoice === "string" ? p.browserVoice : "",
    providerId: typeof p.providerId === "string" ? p.providerId : "",
    baseUrl: typeof p.baseUrl === "string" ? p.baseUrl : "",
    apiKey: typeof p.apiKey === "string" ? p.apiKey : "",
    model: typeof p.model === "string" && p.model.trim() ? p.model : DEFAULTS.model,
    voice: typeof p.voice === "string" && p.voice.trim() ? p.voice : DEFAULTS.voice,
    fetchedModels,
    fetchedVoices,
  };
}

function readPrefs(): TtsPrefs {
  if (typeof localStorage === "undefined") return DEFAULTS;
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return DEFAULTS;
    return normalizePrefs(JSON.parse(raw) as Partial<TtsPrefs>);
  } catch {
    return DEFAULTS;
  }
}

function writeLocal(next: TtsPrefs): void {
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(next));
  } catch {
    // Storage may be unavailable in private browsing.
  }
}

function emit(): void {
  for (const fn of listeners) fn();
}

export function hydrateTtsPrefs(): void {
  if (hydrated || typeof window === "undefined" || typeof fetch !== "function") return;
  hydrated = true;
  void fetchAudioSettings()
    .then((res) => {
      if (res.tts && Object.keys(res.tts).length > 0) {
        snapshot = normalizePrefs(res.tts);
        writeLocal(snapshot);
        emit();
      } else if (typeof localStorage !== "undefined" && localStorage.getItem(STORAGE_KEY)) {
        // Migrate existing localStorage preferences to the backend database once.
        void saveAudioSettings({ tts: getTtsPrefs() }).catch(() => {});
      }
    })
    .catch(() => {
      // Offline or unauthenticated; keep local cache.
    });
}

export function getTtsPrefs(): TtsPrefs {
  if (!snapshot) snapshot = readPrefs();
  return snapshot;
}

export function setTtsPrefs(patch: Partial<TtsPrefs>): void {
  const next: TtsPrefs = { ...getTtsPrefs(), ...patch };
  snapshot = next;
  writeLocal(next);
  emit();
  if (typeof window !== "undefined" && typeof fetch === "function") {
    if (saveTimer !== null) window.clearTimeout(saveTimer);
    saveTimer = window.setTimeout(() => {
      saveTimer = null;
      void saveAudioSettings({ tts: next }).catch(() => {});
    }, 250);
  }
}

export function useTtsPrefs(): TtsPrefs {
  useEffect(() => {
    hydrateTtsPrefs();
  }, []);
  return useSyncExternalStore(
    (cb) => {
      listeners.add(cb);
      return () => listeners.delete(cb);
    },
    getTtsPrefs,
    () => DEFAULTS,
  );
}
