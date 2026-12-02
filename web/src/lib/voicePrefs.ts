import { useEffect, useSyncExternalStore } from "react";
import { fetchAudioSettings, saveAudioSettings } from "../api/audio";
import type { VoiceEngine, VoiceLanguage } from "./voiceUtils";

export {
  formatElapsed,
  insertTranscriptAtCursor,
  pickRecorderMimeType,
  resolveSpeechLang,
  resolveWhisperLang,
  type VoiceEngine,
  type VoiceLanguage,
} from "./voiceUtils";

export interface VoicePrefs {
  engine: VoiceEngine;
  language: VoiceLanguage;
  autoSend: boolean;
  /** Empty = auto-pick first enabled OpenAI/compatible provider; "__custom__" = custom URL. */
  whisperProviderId: string;
  whisperBaseUrl: string;
  whisperApiKey: string;
  whisperModel: string;
  fetchedModels: string[];
}

export const CUSTOM_WHISPER_PROVIDER = "__custom__";

const STORAGE_KEY = "oort.voice.prefs";

const DEFAULTS: VoicePrefs = {
  engine: "auto",
  language: "auto",
  autoSend: false,
  whisperProviderId: "",
  whisperBaseUrl: "",
  whisperApiKey: "",
  whisperModel: "whisper-1",
  fetchedModels: [],
};

const listeners = new Set<() => void>();
let snapshot: VoicePrefs | null = null;
let hydrated = false;
let saveTimer: number | null = null;

function normalizePrefs(parsed: Partial<VoicePrefs> | Record<string, unknown>): VoicePrefs {
  const p = parsed as Partial<VoicePrefs>;
  const engine: VoiceEngine =
    p.engine === "browser" || p.engine === "whisper" || p.engine === "auto" ? p.engine : DEFAULTS.engine;
  const language: VoiceLanguage =
    p.language === "en" || p.language === "ja" || p.language === "ko" || p.language === "zh" || p.language === "auto"
      ? p.language
      : DEFAULTS.language;
  const fetchedModels = Array.isArray(p.fetchedModels)
    ? p.fetchedModels.filter((m): m is string => typeof m === "string" && m.trim().length > 0)
    : [];
  return {
    engine,
    language,
    autoSend: Boolean(p.autoSend),
    whisperProviderId: typeof p.whisperProviderId === "string" ? p.whisperProviderId : "",
    whisperBaseUrl: typeof p.whisperBaseUrl === "string" ? p.whisperBaseUrl : "",
    whisperApiKey: typeof p.whisperApiKey === "string" ? p.whisperApiKey : "",
    whisperModel: typeof p.whisperModel === "string" && p.whisperModel.trim() ? p.whisperModel : DEFAULTS.whisperModel,
    fetchedModels,
  };
}

function readPrefs(): VoicePrefs {
  if (typeof localStorage === "undefined") return DEFAULTS;
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return DEFAULTS;
    return normalizePrefs(JSON.parse(raw) as Partial<VoicePrefs>);
  } catch {
    return DEFAULTS;
  }
}

function writeLocal(next: VoicePrefs): void {
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(next));
  } catch {
    // Storage may be unavailable in private browsing.
  }
}

function emit(): void {
  for (const fn of listeners) fn();
}

export function hydrateVoicePrefs(): void {
  if (hydrated || typeof window === "undefined" || typeof fetch !== "function") return;
  hydrated = true;
  void fetchAudioSettings()
    .then((res) => {
      if (res.voice && Object.keys(res.voice).length > 0) {
        snapshot = normalizePrefs(res.voice);
        writeLocal(snapshot);
        emit();
      } else if (typeof localStorage !== "undefined" && localStorage.getItem(STORAGE_KEY)) {
        // Migrate existing localStorage preferences to the backend database once.
        void saveAudioSettings({ voice: getVoicePrefs() }).catch(() => {});
      }
    })
    .catch(() => {
      // Offline or unauthenticated; keep local cache.
    });
}

export function getVoicePrefs(): VoicePrefs {
  if (!snapshot) snapshot = readPrefs();
  return snapshot;
}

export function setVoicePrefs(patch: Partial<VoicePrefs>): void {
  const next: VoicePrefs = { ...getVoicePrefs(), ...patch };
  snapshot = next;
  writeLocal(next);
  emit();
  if (typeof window !== "undefined" && typeof fetch === "function") {
    if (saveTimer !== null) window.clearTimeout(saveTimer);
    saveTimer = window.setTimeout(() => {
      saveTimer = null;
      void saveAudioSettings({ voice: next }).catch(() => {});
    }, 250);
  }
}

export function useVoicePrefs(): VoicePrefs {
  useEffect(() => {
    hydrateVoicePrefs();
  }, []);
  return useSyncExternalStore(
    (cb) => {
      listeners.add(cb);
      return () => listeners.delete(cb);
    },
    getVoicePrefs,
    () => DEFAULTS,
  );
}
