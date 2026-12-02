import { useSyncExternalStore } from "react";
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
};

const listeners = new Set<() => void>();
let snapshot: VoicePrefs | null = null;

function readPrefs(): VoicePrefs {
  if (typeof localStorage === "undefined") return DEFAULTS;
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return DEFAULTS;
    const parsed = JSON.parse(raw) as Partial<VoicePrefs>;
    const engine: VoiceEngine =
      parsed.engine === "browser" || parsed.engine === "whisper" || parsed.engine === "auto" ? parsed.engine : DEFAULTS.engine;
    const language: VoiceLanguage =
      parsed.language === "en" || parsed.language === "ja" || parsed.language === "ko" || parsed.language === "zh" || parsed.language === "auto"
        ? parsed.language
        : DEFAULTS.language;
    return {
      engine,
      language,
      autoSend: Boolean(parsed.autoSend),
      whisperProviderId: typeof parsed.whisperProviderId === "string" ? parsed.whisperProviderId : "",
      whisperBaseUrl: typeof parsed.whisperBaseUrl === "string" ? parsed.whisperBaseUrl : "",
      whisperApiKey: typeof parsed.whisperApiKey === "string" ? parsed.whisperApiKey : "",
      whisperModel: typeof parsed.whisperModel === "string" && parsed.whisperModel.trim() ? parsed.whisperModel : DEFAULTS.whisperModel,
    };
  } catch {
    return DEFAULTS;
  }
}

export function getVoicePrefs(): VoicePrefs {
  if (!snapshot) snapshot = readPrefs();
  return snapshot;
}

export function setVoicePrefs(patch: Partial<VoicePrefs>): void {
  const next: VoicePrefs = { ...getVoicePrefs(), ...patch };
  snapshot = next;
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(next));
  } catch {
    // Storage may be unavailable in private browsing.
  }
  for (const fn of listeners) fn();
}

export function useVoicePrefs(): VoicePrefs {
  return useSyncExternalStore(
    (cb) => {
      listeners.add(cb);
      return () => listeners.delete(cb);
    },
    getVoicePrefs,
    () => DEFAULTS,
  );
}
